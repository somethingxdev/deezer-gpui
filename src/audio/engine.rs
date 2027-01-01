use crate::audio::buffer::{UnplayedHistory, append_remixed, convert_unplayed_pcm};
use crate::audio::controller::{AudioCmd, PlaybackSnapshot};
use crate::audio::decoder::{SymphoniaTrackDecoder, TrackEndReason};
use crate::audio::equalizer::Profile;
use crate::audio::gapless::{TrackBoundary, advance_crossed_boundaries, try_gapless_handoff};
use crate::audio::output::{ActiveOutputStream, SharedAudioClock, open_output_stream};
use crate::audio::resampler::ResamplerPipeline;
use crate::audio::worker::{
    CancelToken, DecodeEvent, DecoderWorker, PlayRequest, PreparedPlayback, prepare_stream_worker,
};
use crate::crypto::ProgressiveInner;
use crate::deezer::Track;
use ringbuf::HeapProd;
use ringbuf::traits::Observer;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, atomic::Ordering, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub(super) type OpenedOutput = (ActiveOutputStream, HeapProd<f32>, Arc<SharedAudioClock>);

pub(super) type OutputOpener = fn(f32, bool) -> Result<OpenedOutput, String>;

pub(super) fn create_output_and_ringbuf(volume: f32, paused: bool) -> Result<OpenedOutput, String> {
    let clock = SharedAudioClock::new(volume);
    clock.paused.store(paused, Ordering::Relaxed);
    let started = Instant::now();
    let (out, prod) = open_output_stream(clock.clone()).inspect_err(|_| {
        tracing::warn!(
            elapsed_ms = started.elapsed().as_millis(),
            "output_open_failed"
        )
    })?;
    tracing::info!(
        rate = out.sample_rate,
        channels = out.channels,
        elapsed_ms = started.elapsed().as_millis(),
        "output_ready"
    );
    Ok((out, prod, clock))
}

pub(super) struct ActiveDecoderState {
    pub(super) buf: Arc<ProgressiveInner>,
    pub(super) worker: DecoderWorker,
    pub(super) resampler: ResamplerPipeline,
    pub(super) pending: Vec<f32>,
    pub(super) pending_off: usize,
    pub(super) end_reason: Option<TrackEndReason>,
}

pub(super) struct AudioEngine {
    cmd_tx: mpsc::Sender<AudioCmd>,
    cmd_rx: mpsc::Receiver<AudioCmd>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    open_output: OutputOpener,

    volume: f32,
    equalizer: Option<Profile>,
    desired_paused: bool,

    output: Option<ActiveOutputStream>,
    // Keep the format of queued PCM while the device is disconnected.
    pcm_format: (u32, usize),
    prod: Option<HeapProd<f32>>,
    clock: Arc<SharedAudioClock>,

    active: Option<ActiveDecoderState>,
    finished: Option<Arc<ProgressiveInner>>,
    preloaded_next: Option<PreparedPlayback>,
    boundaries: VecDeque<TrackBoundary>,

    prep_cancel: Option<CancelToken>,
    preload_cancel: Option<CancelToken>,
    active_play_id: u64,
    waiting_for_audio: Option<Instant>,
    seek_seq: u64,
    pending_seek: Option<Duration>,

    track_base_out_frame: u64,
    total_pushed_out_frames: u64,
    unplayed_history: UnplayedHistory,
    idle_since: Option<Instant>,
    remix_scratch: Vec<f32>,
}

impl AudioEngine {
    pub(super) fn run(
        cmd_tx: mpsc::Sender<AudioCmd>,
        cmd_rx: mpsc::Receiver<AudioCmd>,
        snapshot: Arc<Mutex<PlaybackSnapshot>>,
        open_output: OutputOpener,
    ) {
        let mut engine = Self::new(cmd_tx, cmd_rx, snapshot, open_output);
        #[cfg(all(windows, not(test)))]
        let _notifications = super::output::watch_default_output(engine.cmd_tx.clone())
            .inspect_err(|_| tracing::warn!("device_notifications_unavailable"));
        engine.event_loop();
        engine.shutdown_cleanup();
    }

    fn new(
        cmd_tx: mpsc::Sender<AudioCmd>,
        cmd_rx: mpsc::Receiver<AudioCmd>,
        snapshot: Arc<Mutex<PlaybackSnapshot>>,
        open_output: OutputOpener,
    ) -> Self {
        let volume = 0.8f32;
        Self {
            cmd_tx,
            cmd_rx,
            snapshot,
            open_output,
            volume,
            equalizer: None,
            desired_paused: false,
            output: None,
            pcm_format: (44_100, 2),
            prod: None,
            clock: SharedAudioClock::new(volume),
            active: None,
            finished: None,
            preloaded_next: None,
            boundaries: VecDeque::new(),
            prep_cancel: None,
            preload_cancel: None,
            active_play_id: 0,
            waiting_for_audio: None,
            seek_seq: 0,
            pending_seek: None,
            track_base_out_frame: 0,
            total_pushed_out_frames: 0,
            unplayed_history: UnplayedHistory::default(),
            idle_since: None,
            remix_scratch: Vec::new(),
        }
    }

    fn event_loop(&mut self) {
        let mut last_report = Instant::now();
        let mut last_snap_sync = Instant::now();
        loop {
            // 1) Poll external commands and internal worker completions (sleeps completely when idle)
            let mut handled_cmd = false;
            match self.poll_cmd() {
                Ok(Some(cmd)) => {
                    handled_cmd = true;
                    if !self.handle_cmd(cmd) {
                        break;
                    }
                    while let Ok(queued) = self.cmd_rx.try_recv() {
                        if !self.handle_cmd(queued) {
                            return;
                        }
                    }
                }
                Ok(None) => {}
                Err(()) => break,
            }

            // 3) Pull decoded chunks non-blockingly from `DecoderWorker` and feed lock-free ring buffer
            if let Some(error) = self.clock.take_stream_error() {
                self.disconnect_output(error);
            }
            if last_report.elapsed() >= Duration::from_secs(1) {
                last_report = Instant::now();
                let count = self.clock.underruns.swap(0, Ordering::Relaxed);
                if count > 0 {
                    tracing::warn!(count, "audio_underruns");
                }
            }
            // A late callback still owns the old samples until it acknowledges the flush.
            let did_audio_work = !self.clock.flush_pending() && self.pump_decoded_audio();

            // 4) Trim already-played PCM history and check gapless track boundaries
            let played = self.clock.position();
            if played > 0
                && self.active.is_some()
                && !self.clock.flush_pending()
                && let Some(started) = self.waiting_for_audio.take()
            {
                tracing::info!(
                    play_id = self.active_play_id,
                    elapsed_ms = started.elapsed().as_millis(),
                    "first_pcm_consumed"
                );
            }
            if let Some(ref out) = self.output {
                self.unplayed_history.trim_to(played, out.channels);
            }
            advance_crossed_boundaries(
                &mut self.boundaries,
                played,
                &mut self.track_base_out_frame,
                &self.snapshot,
            );

            // 5) Check if draining track finished playing all samples through the DAC
            self.check_drained_track(played);

            // 6) Sync playback snapshot on state transitions or every ~45 ms (avoids 200 Hz mutex churn)
            if handled_cmd
                || self.pending_seek.is_some()
                || last_snap_sync.elapsed() >= Duration::from_millis(45)
            {
                self.sync_snapshot(played);
                last_snap_sync = Instant::now();
            }

            // 7) Release idle or long-paused hardware audio device so the OS/DAC can sleep
            self.release_idle_output_if_expired();

            if !did_audio_work
                && self.output.is_some()
                && self.active.as_ref().is_some_and(|a| a.end_reason.is_none())
                && !self.desired_paused
            {
                let sleep_ms = if self.pending_seek.is_some() { 5 } else { 15 };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        }
    }

    fn preparation_failed(&mut self, error: String) {
        self.prep_cancel = None;
        self.pending_seek = None;
        self.waiting_for_audio = None;
        self.idle_since = self.output.as_ref().map(|_| Instant::now());
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.is_loading = false;
            snap.is_playing = false;
            snap.is_buffering = false;
            snap.needs_reload = true;
            snap.error = Some(error);
        }
    }

    fn poll_cmd(&self) -> Result<Option<AudioCmd>, ()> {
        if self.output.is_none() {
            return match self.cmd_rx.recv() {
                Ok(c) => Ok(Some(c)),
                Err(mpsc::RecvError) => Err(()),
            };
        }
        if self.active.as_ref().is_some_and(|a| a.end_reason.is_none()) && !self.desired_paused {
            match self.cmd_rx.try_recv() {
                Ok(c) => Ok(Some(c)),
                Err(mpsc::TryRecvError::Empty) => Ok(None),
                Err(mpsc::TryRecvError::Disconnected) => Err(()),
            }
        } else {
            let wait = if self.desired_paused && self.pending_seek.is_none() {
                Duration::from_millis(250)
            } else if self.active.is_some() {
                Duration::from_millis(15)
            } else {
                Duration::from_millis(100)
            };
            match self.cmd_rx.recv_timeout(wait) {
                Ok(c) => Ok(Some(c)),
                Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(()),
            }
        }
    }

    fn handle_cmd(&mut self, cmd: AudioCmd) -> bool {
        match cmd {
            AudioCmd::Select(play_id, track) => self.handle_select(play_id, track),
            AudioCmd::Prepare(req) => self.handle_prepare(*req),
            AudioCmd::Prepared(prep) if prep.for_play_id.is_some() => self.accept_preloaded(*prep),
            AudioCmd::Prepared(prep) => {
                if prep.play_id == self.active_play_id {
                    self.prep_cancel = None;
                    self.activate_prepared(*prep);
                } else {
                    prep.buf.cancel();
                }
            }
            AudioCmd::PrepFailed { play_id, error } => {
                if play_id == self.active_play_id {
                    self.preparation_failed(error);
                }
            }
            AudioCmd::CancelPreload(id) => {
                let played = self.clock.position();
                if self
                    .boundaries
                    .front()
                    .is_some_and(|b| b.from_play_id == id && played < b.at_out_frame)
                {
                    // The successor already has PCM in the ring. Reopen the audible track locally.
                    let frame = played.saturating_sub(self.track_base_out_frame);
                    self.handle_seek(Duration::from_secs_f64(
                        frame as f64 / self.pcm_format.0 as f64,
                    ));
                } else if self.active_play_id == id {
                    self.cancel_preload();
                }
            }
            AudioCmd::Pause => {
                self.desired_paused = true;
                self.clock.paused.store(true, Ordering::Relaxed);
                if self.output.is_some() {
                    self.idle_since.get_or_insert_with(Instant::now);
                }
                if let Ok(mut snap) = self.snapshot.lock() {
                    snap.is_playing = false;
                    snap.finished_track = None;
                }
            }
            AudioCmd::Resume | AudioCmd::TogglePause if self.finished.is_some() => {
                self.desired_paused = false;
                self.idle_since = None;
                self.handle_seek(Duration::ZERO);
            }
            AudioCmd::Resume | AudioCmd::TogglePause => {
                self.desired_paused = matches!(cmd, AudioCmd::TogglePause)
                    && (self.output.is_some() || self.active.is_none())
                    && !self.desired_paused;
                if self.desired_paused {
                    if self.output.is_some() {
                        self.idle_since.get_or_insert_with(Instant::now);
                    }
                } else {
                    self.idle_since = None;
                    if self.output.is_none() && self.active.is_some() {
                        self.reopen_default_output();
                    }
                }
                self.clock
                    .paused
                    .store(self.desired_paused, Ordering::Relaxed);
            }
            AudioCmd::Seek(play_id, pos) => {
                let audible = self
                    .boundaries
                    .front()
                    .map_or(self.active_play_id, |b| b.from_play_id);
                if play_id == audible {
                    self.handle_seek(pos);
                }
            }
            AudioCmd::SetVolume(v) => {
                self.volume = v;
                self.clock.set_volume(self.volume);
            }
            AudioCmd::SetEqualizer(profile) => {
                self.equalizer = profile;
                if let Some(output) = &mut self.output {
                    output.set_equalizer(profile);
                }
            }
            #[cfg(test)]
            AudioCmd::InjectDefaultOutput(opener) => {
                self.open_output = opener;
                self.reopen_default_output();
            }
            #[cfg(windows)]
            AudioCmd::DefaultOutputChanged => {
                tracing::info!("default_output_changed");
                self.reopen_default_output();
            }
            AudioCmd::Stop => self.handle_stop(),
            AudioCmd::Shutdown => return false,
        }
        true
    }

    fn cancel_pending_prep_and_preload(&mut self) {
        if let Some(c) = self.prep_cancel.take() {
            c.cancel();
        }
        self.cancel_preload();
    }

    fn cancel_preload(&mut self) {
        if let Some(c) = self.preload_cancel.take() {
            c.cancel();
        }
        if let Some(p) = self.preloaded_next.take() {
            p.buf.cancel();
        }
    }

    fn cancel_active_playback(&mut self) {
        self.pending_seek = None;
        self.finished = None;
        self.waiting_for_audio = None;
        self.cancel_pending_prep_and_preload();
        if let Some(mut old) = self.active.take() {
            old.worker.cancel_and_join();
        }
        self.boundaries.clear();
        self.unplayed_history.reset(0);
    }

    fn accept_preloaded(&mut self, prep: PreparedPlayback) {
        if self.active.is_some()
            && prep.for_play_id == Some(self.active_play_id)
            && !prep.buf.is_cancelled()
        {
            self.preload_cancel = None;
            if let Some(old) = self.preloaded_next.replace(prep) {
                old.buf.cancel();
            }
        } else {
            prep.buf.cancel();
        }
    }

    fn handle_select(&mut self, play_id: u64, track: Arc<Track>) {
        tracing::info!(play_id, "play_requested");
        self.cancel_active_playback();
        self.waiting_for_audio = Some(Instant::now());
        self.clock.request_flush(0);
        self.track_base_out_frame = 0;
        self.total_pushed_out_frames = 0;
        self.idle_since = None;

        self.desired_paused = false;
        self.clock.paused.store(false, Ordering::Relaxed);
        self.active_play_id = play_id;

        if let Ok(mut snap) = self.snapshot.lock() {
            *snap = PlaybackSnapshot {
                play_id,
                duration_secs: track.duration_secs as f32,
                current_track: Some(track),
                is_loading: true,
                is_playing: true,
                ..Default::default()
            };
        }
    }

    fn handle_prepare(&mut self, req: PlayRequest) {
        let preload = req.for_play_id.is_some();
        let (name, slot) = match req.for_play_id {
            Some(id) if self.active.is_some() && id == self.active_play_id => {
                self.cancel_preload();
                ("deezer-preload", &mut self.preload_cancel)
            }
            None if req.play_id == self.active_play_id => ("deezer-prep", &mut self.prep_cancel),
            _ => return,
        };
        let cancel = CancelToken::new();
        *slot = Some(cancel.clone());
        let tx = self.cmd_tx.clone();
        if let Err(e) = thread::Builder::new()
            .name(name.into())
            .spawn(move || prepare_stream_worker(req, cancel, tx))
        {
            if preload {
                self.preload_cancel = None;
                tracing::warn!(%e, "preload_start_failed");
            } else {
                self.preparation_failed(format!("Failed to start track preparation: {e}"));
            }
        }
    }

    fn activate_prepared(&mut self, prep: PreparedPlayback) {
        if let Some(mut old) = self.active.take() {
            old.worker.cancel_and_join();
        }
        self.boundaries.clear();
        self.unplayed_history.reset(0);
        self.idle_since = None;

        let src_rate = prep.decoder.sample_rate();
        if self.output.is_none() {
            match (self.open_output)(self.volume, self.desired_paused) {
                Ok((mut out, p, clk)) => {
                    out.set_equalizer(self.equalizer);
                    self.output = Some(out);
                    self.prod = Some(p);
                    self.clock = clk;
                }
                Err(e) => {
                    prep.buf.cancel();
                    self.preparation_failed(e);
                    return;
                }
            }
        } else {
            self.clock.request_flush(0);
            self.clock
                .paused
                .store(self.desired_paused, Ordering::Relaxed);
        }

        let Some(ref out) = self.output else {
            prep.buf.cancel();
            return;
        };
        let resampler = match ResamplerPipeline::new(src_rate, out.sample_rate, out.channels) {
            Ok(r) => r,
            Err(e) => {
                prep.buf.cancel();
                self.preparation_failed(e);
                return;
            }
        };

        self.track_base_out_frame = 0;
        self.total_pushed_out_frames = 0;

        let dur_secs = prep
            .decoder
            .total_duration()
            .map(|d| d.as_secs_f32())
            .unwrap_or(prep.track.duration_secs as f32);
        let worker = match DecoderWorker::spawn(prep.buf.clone(), prep.decoder, out.channels) {
            Ok(worker) => worker,
            Err(error) => {
                self.preparation_failed(error);
                return;
            }
        };

        if let Ok(mut snap) = self.snapshot.lock() {
            snap.play_id = prep.play_id;
            snap.current_track = Some(prep.track);
            snap.is_loading = false;
            snap.is_playing = !self.desired_paused;
            snap.is_buffering = false;
            snap.position_secs = 0.0;
            snap.duration_secs = dur_secs;
            snap.format_badge = prep.format_badge;
            snap.sample_rate_hz = out.sample_rate;
            snap.error = None;
            snap.needs_reload = false;
            snap.finished_track = None;
            snap.last_end_reason = None;
        }

        self.pcm_format = (out.sample_rate, out.channels);
        self.active = Some(ActiveDecoderState {
            buf: prep.buf,
            worker,
            resampler,
            pending: Vec::with_capacity(8192),
            pending_off: 0,
            end_reason: None,
        });
        if let Some(pos) = self.pending_seek.take() {
            self.seek_active(pos);
        }
    }

    fn handle_seek(&mut self, pos: Duration) {
        self.waiting_for_audio = None;
        // While gapless playback is queued the first boundary still owns the audible track.
        let replay = self
            .boundaries
            .front()
            .map(|b| &b.prev_buf)
            .or(self.finished.as_ref());
        let Some(buf) = replay.cloned() else {
            self.seek_active(pos);
            return;
        };
        let (play_id, track, format_badge) = {
            let Ok(snap) = self.snapshot.lock() else {
                return;
            };
            let Some(track) = snap.current_track.clone() else {
                return;
            };
            (snap.play_id, track, snap.format_badge.clone())
        };
        let decoder = match SymphoniaTrackDecoder::open(buf.clone(), &format_badge) {
            Ok(decoder) => decoder,
            Err(error) => {
                if let Ok(mut snap) = self.snapshot.lock() {
                    snap.error = Some(error);
                }
                return;
            }
        };
        if self.finished.take().is_none() {
            self.cancel_pending_prep_and_preload();
            if let Ok(mut snap) = self.snapshot.lock() {
                snap.boundary_cancels += 1;
            }
        }
        self.active_play_id = play_id;
        self.pending_seek = Some(pos);
        self.activate_prepared(PreparedPlayback {
            for_play_id: None,
            play_id,
            track,
            format_badge,
            buf,
            decoder,
        });
    }

    fn seek_active(&mut self, pos: Duration) {
        if self.output.is_none() && self.active.is_some() {
            self.reopen_default_output();
        }
        let Some(act) = self.active.as_mut() else {
            if let Ok(mut snap) = self.snapshot.lock()
                && (snap.is_loading || snap.needs_reload)
            {
                self.pending_seek = snap.is_loading.then_some(pos);
                snap.position_secs = pos.as_secs_f32();
            }
            return;
        };
        let Some(ref out) = self.output else {
            return;
        };
        self.seek_seq += 1;
        if let Err(e) = act.worker.request_seek(self.seek_seq, pos) {
            self.pending_seek = None;
            act.resampler.flush_tail(&mut act.pending);
            act.end_reason = Some(TrackEndReason::DecoderError(e));
            return;
        }
        self.pending_seek = Some(pos);
        act.resampler.reset();
        act.pending.clear();
        act.pending_off = 0;
        act.end_reason = None;
        let dst_frame = (pos.as_secs_f64() * out.sample_rate as f64).round() as u64;
        self.unplayed_history.reset(dst_frame);
        self.track_base_out_frame = 0;
        self.total_pushed_out_frames = dst_frame;
        self.clock
            .decoder_waiting_network
            .store(false, Ordering::Relaxed);
        self.clock.request_flush(dst_frame);
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.position_secs = pos.as_secs_f32();
            snap.error = None;
        }
    }

    fn disconnect_output(&mut self, error: String) {
        // Require explicit resume after an output failure so a later device arrival stays silent.
        self.desired_paused = true;
        self.clock.paused.store(true, Ordering::Relaxed);
        self.output = None;
        self.prod = None;
        tracing::warn!(play_id = self.active_play_id, "audio_output_unavailable");
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.is_playing = false;
            snap.is_buffering = false;
            snap.sample_rate_hz = 0;
            snap.error = Some(error);
        }
    }

    fn reopen_default_output(&mut self) {
        let (old_rate, old_ch) = self.pcm_format;

        // Stop the old callback before taking its final frame position.
        self.output = None;
        self.prod = None;
        let Some(act) = self.active.as_mut() else {
            return;
        };
        let final_played = self.clock.position();
        self.unplayed_history.trim_to(final_played, old_ch);
        let resume_secs =
            final_played.saturating_sub(self.track_base_out_frame) as f64 / old_rate.max(1) as f64;

        let (mut new_out, new_prod, new_clock) =
            match (self.open_output)(self.volume, self.desired_paused) {
                Ok(opened) => opened,
                Err(error) => {
                    self.disconnect_output(error);
                    return;
                }
            };

        new_out.set_equalizer(self.equalizer);
        let dst_rate = new_out.sample_rate;
        let dst_ch = new_out.channels;
        let format_changed = self.pcm_format != (dst_rate, dst_ch);
        let preserve_pcm = !format_changed
            || !act.buf.completed_cleanly()
            || act.end_reason.is_some()
            || !self.boundaries.is_empty()
            || self.pending_seek.is_some();
        if format_changed {
            match ResamplerPipeline::new(act.worker.src_rate, dst_rate, dst_ch) {
                Ok(r) => {
                    if preserve_pcm {
                        act.resampler.flush_tail(&mut act.pending);
                    }
                    act.resampler = r;
                }
                Err(error) => {
                    self.disconnect_output(error);
                    return;
                }
            }
            act.worker.target_channels.store(dst_ch, Ordering::Relaxed);
        }
        if preserve_pcm {
            let mut saved_pcm = self.unplayed_history.drain_all();
            saved_pcm.extend_from_slice(&act.pending[act.pending_off..]);
            // Preserve every decoded-but-unplayed PCM frame (and any pending
            // gapless TrackBoundary markers scaled to the new sample rate).
            let base = self.track_base_out_frame;
            let scale = |old_frame: u64| -> u64 {
                let rel = old_frame.saturating_sub(base);
                ((rel as f64 * dst_rate as f64) / old_rate.max(1) as f64).round() as u64
            };
            let new_played = scale(final_played);
            for b in &mut self.boundaries {
                b.at_out_frame = scale(b.at_out_frame);
                b.sample_rate_hz = dst_rate;
            }
            act.pending = convert_unplayed_pcm(saved_pcm, old_rate, old_ch, dst_rate, dst_ch);
            act.pending_off = 0;
            self.track_base_out_frame = 0;
            self.total_pushed_out_frames = new_played;
            self.unplayed_history.reset(new_played);
            new_clock
                .played_out_frames
                .store(new_played, Ordering::Release);
        }

        self.pcm_format = (dst_rate, dst_ch);
        self.output = Some(new_out);
        self.prod = Some(new_prod);
        self.clock = new_clock;
        if let Ok(mut snap) = self.snapshot.lock() {
            snap.sample_rate_hz = dst_rate;
            snap.error = None;
        }
        if !preserve_pcm {
            self.handle_seek(Duration::from_secs_f64(resume_secs));
        }
    }

    fn handle_stop(&mut self) {
        self.active_play_id = 0;
        self.desired_paused = false;
        self.cancel_active_playback();
        self.clock.paused.store(true, Ordering::Relaxed);
        self.clock.request_flush(0);
        self.track_base_out_frame = 0;
        self.total_pushed_out_frames = 0;
        self.idle_since = Some(Instant::now());
        if let Ok(mut snap) = self.snapshot.lock() {
            *snap = PlaybackSnapshot {
                last_end_reason: Some(TrackEndReason::Cancelled),
                ..Default::default()
            };
        }
    }

    fn pump_decoded_audio(&mut self) -> bool {
        let (Some(out), Some(producer), Some(act)) = (
            self.output.as_ref(),
            self.prod.as_mut(),
            self.active.as_mut(),
        ) else {
            return false;
        };

        let mut did_audio_work = false;
        let ch = out.channels;
        if self.pending_seek.is_some() {
            let Some(result) = act.worker.poll_seek(self.seek_seq) else {
                return false;
            };
            self.pending_seek = None;
            match result {
                Ok(frame) => {
                    let dst = (frame as f64 * out.sample_rate as f64 / act.worker.src_rate as f64)
                        .round() as u64;
                    if dst != self.total_pushed_out_frames {
                        self.unplayed_history.reset(dst);
                        self.total_pushed_out_frames = dst;
                        self.clock.request_flush(dst);
                    }
                }
                Err(e) => {
                    act.end_reason = Some(match act.buf.error() {
                        Some(error) => TrackEndReason::NetworkError(error),
                        None => TrackEndReason::DecoderError(e),
                    });
                }
            }
            return true;
        }
        self.clock.decoder_waiting_network.store(
            act.worker.waiting_network.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );

        self.unplayed_history.push_pending(
            &mut act.pending,
            &mut act.pending_off,
            producer,
            ch,
            &mut self.total_pushed_out_frames,
        );

        if act.pending.is_empty()
            && act.end_reason.is_none()
            && (producer.vacant_len() / ch) >= 1024
        {
            let event = match act.worker.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    DecodeEvent::Ended(TrackEndReason::DecoderError("Decoder thread exited".into()))
                }
            };
            did_audio_work = true;
            match event {
                DecodeEvent::Chunk { channels, samples } => {
                    if channels == ch {
                        act.resampler
                            .process_interleaved(&samples, &mut act.pending);
                    } else {
                        self.remix_scratch.clear();
                        append_remixed(&samples, channels, ch, &mut self.remix_scratch);
                        act.resampler
                            .process_interleaved(&self.remix_scratch, &mut act.pending);
                    }
                }
                DecodeEvent::Ended(reason) => act.end_reason = Some(reason),
                DecodeEvent::Seeked { .. } => {}
            }
        }

        // A ready successor can keep the filter history before the final block is padded.
        if matches!(act.end_reason, Some(TrackEndReason::NaturalEof))
            && let Some(next) = self.preloaded_next.take()
        {
            try_gapless_handoff(
                act,
                next,
                &mut self.boundaries,
                &mut self.active_play_id,
                out,
                self.total_pushed_out_frames,
            );
        }
        if did_audio_work {
            if act.end_reason.is_some() && act.end_reason != Some(TrackEndReason::Cancelled) {
                act.resampler.flush_tail(&mut act.pending);
            }
            self.unplayed_history.push_pending(
                &mut act.pending,
                &mut act.pending_off,
                producer,
                ch,
                &mut self.total_pushed_out_frames,
            );
        }

        did_audio_work
    }

    fn check_drained_track(&mut self, played: u64) {
        let cancelled_now = self
            .active
            .as_ref()
            .is_some_and(|a| matches!(a.end_reason, Some(TrackEndReason::Cancelled)));
        let drained_end = cancelled_now
            || self.active.as_ref().is_some_and(|a| {
                a.end_reason.is_some()
                    && a.pending.is_empty()
                    && played >= self.total_pushed_out_frames
            });
        if drained_end && let Some(mut finished) = self.active.take() {
            self.idle_since = Some(Instant::now());
            let end_reason = finished
                .end_reason
                .take()
                .unwrap_or(TrackEndReason::NaturalEof);
            let play_id = self.active_play_id;
            let reason = match &end_reason {
                TrackEndReason::NaturalEof => "eof",
                TrackEndReason::NetworkError(_) => "network",
                TrackEndReason::DecoderError(_) => "decoder",
                TrackEndReason::Cancelled => "cancelled",
            };
            tracing::info!(play_id, reason, "playback_ended");

            match &end_reason {
                TrackEndReason::NaturalEof => {
                    finished.worker.finish_and_join();
                    self.finished = Some(finished.buf);
                }
                _ => {
                    finished.worker.cancel_and_join();
                }
            }
            self.cancel_pending_prep_and_preload();

            if let Ok(mut snap) = self.snapshot.lock() {
                snap.is_playing = false;
                snap.is_buffering = false;
                snap.last_end_reason = Some(end_reason.clone());
                snap.position_secs = played.saturating_sub(self.track_base_out_frame) as f32
                    / self.pcm_format.0 as f32;
                match end_reason {
                    TrackEndReason::NaturalEof => {
                        snap.finished_track = (!self.desired_paused).then_some(play_id);
                    }
                    TrackEndReason::NetworkError(e) | TrackEndReason::DecoderError(e) => {
                        snap.needs_reload = true;
                        snap.error = Some(e);
                    }
                    TrackEndReason::Cancelled => {}
                }
            }
        }
    }

    fn sync_snapshot(&self, played: u64) {
        if let Ok(mut snap) = self.snapshot.lock() {
            #[cfg(test)]
            {
                snap.pending_boundaries = self.boundaries.len();
            }
            if snap.is_loading {
                snap.is_playing = !self.desired_paused;
            } else if let Some(ref act) = self.active {
                snap.buffered_ratio = self
                    .boundaries
                    .front()
                    .map_or(&act.buf, |b| &b.prev_buf)
                    .buffered_ratio();
                snap.is_buffering = self.output.is_some()
                    && !self.desired_paused
                    && (self.pending_seek.is_some()
                        || self.clock.is_buffering.load(Ordering::Relaxed));
                snap.is_playing = self.output.is_some() && !self.desired_paused;
                if let Some(ref out) = self.output {
                    let track_frames = played.saturating_sub(self.track_base_out_frame);
                    snap.position_secs = track_frames as f32 / out.sample_rate as f32;
                }
            }
        }
    }

    fn release_idle_output_if_expired(&mut self) {
        let Some(t0) = self.idle_since else {
            return;
        };
        if self.active.is_none() {
            if t0.elapsed() > Duration::from_secs(15) {
                self.output = None;
                self.prod = None;
                self.idle_since = None;
            }
        } else if self.desired_paused
            && self.pending_seek.is_none()
            && self.output.is_some()
            && t0.elapsed() > Duration::from_secs(30)
        {
            // Release the hardware stream on long pause; Resume reopens via reopen_default_output().
            self.output = None;
            self.prod = None;
            self.idle_since = None;
        }
    }

    fn shutdown_cleanup(&mut self) {
        // Clean shutdown: cancel all workers and release audio output + temp files promptly.
        self.cancel_active_playback();
        self.output = None;
        self.prod = None;
    }
}

#[cfg(all(test, windows))]
#[test]
fn default_change_releases_idle_output_until_next_play() {
    let (tx, rx) = mpsc::channel();
    let mut engine = AudioEngine::new(
        tx,
        rx,
        Default::default(),
        super::tests::open_virtual_ringbuf,
    );
    let (out, prod, clock) = (engine.open_output)(1.0, false).unwrap();
    engine.output = Some(out);
    engine.prod = Some(prod);
    engine.clock = clock;
    engine.handle_cmd(AudioCmd::DefaultOutputChanged);
    assert!(engine.output.is_none() && engine.prod.is_none());
}
