use crate::audio::controller::AudioCmd;
use crate::audio::decoder::{ReadStatus, SymphoniaTrackDecoder, TrackEndReason};
use crate::crypto::{ProgressiveInner, pump_stream};
use crate::deezer::{StreamInfo, Track};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Cooperative cancellation token that directly notifies an attached `ProgressiveInner`
/// without spawning a polling watcher thread.
#[derive(Clone, Default)]
pub(super) struct CancelToken {
    cancelled: Arc<AtomicBool>,
    buf: Arc<Mutex<Option<Arc<ProgressiveInner>>>>,
}

impl CancelToken {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(super) fn attach(&self, buf: Arc<ProgressiveInner>) {
        if let Ok(mut guard) = self.buf.lock() {
            *guard = Some(buf.clone());
        }
        if self.is_cancelled() {
            buf.cancel();
        }
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.buf.lock()
            && let Some(ref b) = *guard
        {
            b.cancel();
        }
    }
}

pub(super) struct PlayRequest {
    pub(super) for_play_id: Option<u64>,
    pub(super) play_id: u64,
    pub(super) track: Arc<Track>,
    pub(super) stream: StreamInfo,
    pub(super) agent: ureq::Agent,
}

pub(super) struct PreparedPlayback {
    pub(super) for_play_id: Option<u64>,
    pub(super) play_id: u64,
    pub(super) track: Arc<Track>,
    pub(super) format_badge: Arc<str>,
    pub(super) buf: Arc<ProgressiveInner>,
    pub(super) decoder: SymphoniaTrackDecoder,
}

enum DecodeCmd {
    Seek { seq: u64, pos: Duration },
    Stop,
}

pub(super) enum DecodeEvent {
    Chunk {
        channels: usize,
        samples: Vec<f32>,
    },
    Ended(TrackEndReason),
    Seeked {
        seq: u64,
        result: Result<u64, String>,
    },
}

/// Dedicated background decoder thread so `ProgressiveReader::read` waiting on network bytes
/// never stalls the `audio-engine` command loop.
pub(super) struct DecoderWorker {
    buf: Arc<ProgressiveInner>,
    pub(super) src_rate: u32,
    pub(super) target_channels: Arc<AtomicUsize>,
    cmd_tx: mpsc::Sender<DecodeCmd>,
    out_rx: Option<mpsc::Receiver<DecodeEvent>>,
    pub(super) waiting_network: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DecoderWorker {
    pub(super) fn spawn(
        buf: Arc<ProgressiveInner>,
        mut decoder: SymphoniaTrackDecoder,
        channels: usize,
    ) -> Result<Self, String> {
        let src_rate = decoder.sample_rate();
        let target_channels = Arc::new(AtomicUsize::new(channels.max(1)));
        let (cmd_tx, cmd_rx) = mpsc::channel::<DecodeCmd>();
        let (out_tx, out_rx) = mpsc::sync_channel::<DecodeEvent>(2);
        let waiting_network = Arc::new(AtomicBool::new(false));

        let buf_bg = buf.clone();
        let ch_bg = target_channels.clone();
        let wait_bg = waiting_network.clone();

        let join = thread::Builder::new()
            .name("audio-decoder".into())
            .spawn(move || {
                let mut ended = false;

                loop {
                    let cmd = if ended {
                        Some(cmd_rx.recv().unwrap_or(DecodeCmd::Stop))
                    } else {
                        cmd_rx.try_recv().ok()
                    };
                    let event = match cmd {
                        Some(DecodeCmd::Stop) => break,
                        Some(DecodeCmd::Seek { seq, pos }) => {
                            if !buf_bg.resume_read(seq) {
                                continue;
                            }
                            let result = decoder.seek(pos);
                            ended = result.is_err();
                            DecodeEvent::Seeked { seq, result }
                        }
                        None => {
                            let channels = ch_bg.load(Ordering::Relaxed).max(1);
                            let mut samples = Vec::with_capacity(4096 * channels);
                            if !buf_bg.is_done() {
                                wait_bg.store(true, Ordering::Relaxed);
                            }
                            let status = decoder.read_frames_status(channels, &mut samples, 4096);
                            wait_bg.store(false, Ordering::Relaxed);
                            match status {
                                ReadStatus::Frames(_) => DecodeEvent::Chunk { channels, samples },
                                ReadStatus::Ended(reason) => {
                                    ended = true;
                                    DecodeEvent::Ended(reason)
                                }
                            }
                        }
                    };
                    if out_tx.send(event).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| {
                buf.cancel();
                format!("Failed to start decoder: {e}")
            })?;

        Ok(Self {
            buf,
            src_rate,
            target_channels,
            cmd_tx,
            out_rx: Some(out_rx),
            waiting_network,
            join: Some(join),
        })
    }

    pub(super) fn try_recv(&self) -> Result<DecodeEvent, mpsc::TryRecvError> {
        self.out_rx
            .as_ref()
            .ok_or(mpsc::TryRecvError::Disconnected)?
            .try_recv()
    }

    pub(super) fn request_seek(&self, seq: u64, pos: Duration) -> Result<(), String> {
        self.buf.interrupt_read(seq);
        self.cmd_tx
            .send(DecodeCmd::Seek { seq, pos })
            .map_err(|_| "Decoder thread exited".into())
    }

    pub(super) fn poll_seek(&self, seq: u64) -> Option<Result<u64, String>> {
        // Discard pre-seek audio and EOF events until the latest command is acknowledged.
        loop {
            match self.try_recv() {
                Ok(DecodeEvent::Seeked { seq: ack, result }) if ack == seq => return Some(result),
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Some(Err("Decoder thread exited".into()));
                }
            }
        }
    }

    /// Stops the worker cleanly without cancelling `buf` (used after `NaturalEof`).
    pub(super) fn finish_and_join(&mut self) {
        // Disconnect a full PCM queue and wake a decoder waiting for a seek after EOF.
        self.out_rx.take();
        let _ = self.cmd_tx.send(DecodeCmd::Stop);
        if let Some(h) = self.join.take()
            && h.join().is_err()
        {
            tracing::error!("decoder_panicked");
        }
    }

    /// Cancels `buf` immediately so any network wait unblocks in < 1ms, then joins.
    pub(super) fn cancel_and_join(&mut self) {
        self.buf.cancel();
        self.finish_and_join();
    }
}

impl Drop for DecoderWorker {
    fn drop(&mut self) {
        if self.join.is_some() {
            self.cancel_and_join();
        }
    }
}

pub(super) fn prepare_stream_worker(
    req: PlayRequest,
    cancel: CancelToken,
    tx: mpsc::Sender<AudioCmd>,
) {
    let play_id = req.play_id;
    let is_preload = req.for_play_id.is_some();
    let started = Instant::now();
    let fail = |msg: String| {
        if !is_preload && !cancel.is_cancelled() {
            let _ = tx.send(AudioCmd::PrepFailed {
                play_id,
                error: msg,
            });
        }
    };

    let resp = match req
        .agent
        .get(&req.stream.url)
        .set("Accept-Encoding", "identity")
        .call()
    {
        Ok(r) => r,
        Err(e) => {
            let status = e.into_response().map(|response| response.status());
            tracing::warn!(play_id, ?status, "stream_open_failed");
            fail("Failed to open audio stream".into());
            return;
        }
    };
    if cancel.is_cancelled() {
        return;
    }

    let headers_ms = started.elapsed().as_millis();
    let content_len = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok());
    let buf = match ProgressiveInner::new(content_len) {
        Ok(b) => b,
        Err(e) => {
            fail(format!("Failed to create temporary buffer: {e}"));
            return;
        }
    };
    cancel.attach(buf.clone());
    if cancel.is_cancelled() {
        return;
    }

    let enc_track_id = req.stream.encrypted.then(|| req.track.id.clone());
    let buf_producer = buf.clone();
    if let Err(e) = thread::Builder::new()
        .name("deezer-stream-dl".into())
        .spawn(move || {
            pump_stream(resp.into_reader(), enc_track_id.as_deref(), buf_producer);
        })
    {
        buf.cancel();
        fail(format!("Failed to start download thread: {e}"));
        return;
    }

    let wait_res = buf.wait_for_initial_bytes(64 * 1024);

    if cancel.is_cancelled() {
        buf.cancel();
        return;
    }
    if let Err(e) = wait_res {
        tracing::warn!(play_id, "initial_buffer_failed");
        buf.cancel();
        if e != "Cancelled" {
            fail(e);
        }
        return;
    }

    let buffered_ms = started.elapsed().as_millis();
    match SymphoniaTrackDecoder::open(buf.clone(), &req.stream.format) {
        Ok(decoder) => {
            if cancel.is_cancelled() {
                buf.cancel();
                return;
            }
            tracing::info!(
                play_id,
                is_preload,
                headers_ms,
                buffered_ms,
                ready_ms = started.elapsed().as_millis(),
                rate = decoder.sample_rate(),
                "decoder_ready"
            );
            let prepared = Box::new(PreparedPlayback {
                for_play_id: req.for_play_id,
                play_id,
                track: req.track,
                format_badge: req.stream.format.into(),
                buf,
                decoder,
            });
            let _ = tx.send(AudioCmd::Prepared(prepared));
        }
        Err(e) => {
            tracing::warn!(play_id, "decoder_open_failed");
            buf.cancel();
            fail(e);
        }
    }
}
