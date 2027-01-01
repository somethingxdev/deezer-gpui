use super::equalizer::{Design, Equalizer, Profile};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use ringbuf::traits::{Consumer, Observer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
#[cfg(test)]
use std::thread::{self, JoinHandle};
#[cfg(test)]
use std::time::Duration;

/// Lock-free atomic state shared between the decoder thread and the real-time audio callback.
pub struct SharedAudioClock {
    pub played_out_frames: AtomicU64,
    pub paused: AtomicBool,
    pub volume_bits: AtomicU32,
    pub decoder_waiting_network: AtomicBool,
    pub is_buffering: AtomicBool,
    pub underruns: AtomicU64,
    pub flush_req_seq: AtomicU64,
    pub flush_ack_seq: AtomicU64,
    pub flush_target_frame: AtomicU64,
    pub has_stream_error: AtomicBool,
    pub stream_error: Mutex<Option<String>>,
}

impl SharedAudioClock {
    pub fn new(initial_volume: f32) -> Arc<Self> {
        Arc::new(Self {
            played_out_frames: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            volume_bits: AtomicU32::new(initial_volume.clamp(0.0, 1.0).to_bits()),
            decoder_waiting_network: AtomicBool::new(false),
            is_buffering: AtomicBool::new(false),
            underruns: AtomicU64::new(0),
            flush_req_seq: AtomicU64::new(0),
            flush_ack_seq: AtomicU64::new(0),
            flush_target_frame: AtomicU64::new(0),
            has_stream_error: AtomicBool::new(false),
            stream_error: Mutex::new(None),
        })
    }

    pub fn set_stream_error(&self, msg: String) {
        if let Ok(mut e) = self.stream_error.lock() {
            *e = Some(msg);
            self.has_stream_error.store(true, Ordering::Release);
        }
    }

    pub(super) fn take_stream_error(&self) -> Option<String> {
        if !self.has_stream_error.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.stream_error.lock().ok().and_then(|mut e| e.take())
    }

    pub fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    /// Requests the real-time consumer to clear the ring buffer and reset the frame clock.
    pub fn request_flush(&self, target_out_frame: u64) {
        self.flush_target_frame
            .store(target_out_frame, Ordering::Relaxed);
        self.flush_req_seq.fetch_add(1, Ordering::Release);
    }

    pub(super) fn flush_pending(&self) -> bool {
        self.flush_ack_seq.load(Ordering::Acquire) != self.flush_req_seq.load(Ordering::Relaxed)
    }

    pub(super) fn position(&self) -> u64 {
        if self.flush_pending() {
            self.flush_target_frame.load(Ordering::Relaxed)
        } else {
            self.played_out_frames.load(Ordering::Relaxed)
        }
    }
}

/// Always pops exact multiples of `channels`, freezes `played_out_frames` on network underrun,
/// and never allocates on the audio thread.
fn consume_interleaved_f32(
    cons: &mut HeapCons<f32>,
    clock: &SharedAudioClock,
    eq: &mut Equalizer,
    channels: usize,
    out: &mut [f32],
) {
    let ch = channels.max(1);
    let req = clock.flush_req_seq.load(Ordering::Acquire);
    if req != clock.flush_ack_seq.load(Ordering::Relaxed) {
        cons.clear();
        eq.reset();
        clock.played_out_frames.store(
            clock.flush_target_frame.load(Ordering::Relaxed),
            Ordering::Release,
        );
        clock.is_buffering.store(false, Ordering::Relaxed);
        clock.flush_ack_seq.store(req, Ordering::Release);
    }

    if clock.paused.load(Ordering::Relaxed) {
        out.fill(0.0);
        clock.is_buffering.store(false, Ordering::Relaxed);
        return;
    }

    let aligned_out_len = (out.len() / ch) * ch;
    let avail = (cons.occupied_len() / ch) * ch;
    let to_pop = avail.min(aligned_out_len);

    let popped = if to_pop > 0 {
        cons.pop_slice(&mut out[..to_pop])
    } else {
        0
    };

    eq.process(&mut out[..popped], clock.volume());

    let popped_frames = (popped / ch) as u64;
    if popped_frames > 0 {
        clock
            .played_out_frames
            .fetch_add(popped_frames, Ordering::Relaxed);
        clock.is_buffering.store(false, Ordering::Relaxed);
    }

    if popped < out.len() {
        out[popped..].fill(0.0);
        if popped == 0
            && clock.decoder_waiting_network.load(Ordering::Relaxed)
            && !clock.is_buffering.swap(true, Ordering::Relaxed)
        {
            clock.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(windows)]
pub(super) fn watch_default_output(
    tx: std::sync::mpsc::Sender<super::controller::AudioCmd>,
) -> anyhow::Result<wasapi::DeviceEventRegistration> {
    use wasapi::{DeviceEnumerator, DeviceEventCallbacks, Direction, Role};
    // Keep listening even when the previous CPAL stream has already disconnected.
    windows_core::init_mta()?;
    let mut callbacks = DeviceEventCallbacks::new();
    callbacks.set_default_device_callback(move |direction, role, _| {
        if direction == Direction::Render && role == Role::Console {
            let _ = tx.send(super::controller::AudioCmd::DefaultOutputChanged);
        }
    });
    Ok(DeviceEnumerator::new()?.register_notification_callback(callbacks)?)
}

enum BackendHandle {
    Cpal {
        _stream: Stream,
    },
    #[cfg(test)]
    Virtual {
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    },
}

pub struct ActiveOutputStream {
    pub sample_rate: u32,
    pub channels: usize,
    eq: triple_buffer::Input<Design>,
    _backend: BackendHandle,
}

impl ActiveOutputStream {
    pub(super) fn set_equalizer(&mut self, profile: Option<Profile>) {
        self.eq
            .write(profile.map_or_else(Design::bypass, |p| p.design(self.sample_rate)));
    }
}

#[cfg(test)]
impl Drop for BackendHandle {
    fn drop(&mut self) {
        if let Self::Virtual { stop, join } = self {
            stop.store(true, Ordering::SeqCst);
            if let Some(handle) = join.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn open_virtual_output_for_test(
    sample_rate: u32,
    channels: usize,
    mut cons: HeapCons<f32>,
    clock: Arc<SharedAudioClock>,
) -> ActiveOutputStream {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let ch = channels.max(1);
    let (eq, mut processor) = Equalizer::new(sample_rate, ch);
    let join = thread::Builder::new()
        .name("virtual-audio-test".into())
        .spawn(move || {
            let mut scratch = vec![0.0f32; 512 * ch];
            while !stop_bg.load(Ordering::Relaxed) {
                consume_interleaved_f32(&mut cons, &clock, &mut processor, ch, &mut scratch);
                thread::sleep(Duration::from_millis(2));
            }
        })
        .expect("spawn virtual test output");

    ActiveOutputStream {
        sample_rate,
        channels,
        eq,
        _backend: BackendHandle::Virtual {
            stop,
            join: Some(join),
        },
    }
}

pub fn open_output_stream(
    clock: Arc<SharedAudioClock>,
) -> Result<(ActiveOutputStream, HeapProd<f32>), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| "No audio output device found".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Failed to get audio device configuration: {e}"))?;

    let sample_format = supported.sample_format();
    let sample_rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    if sample_rate == 0 || channels == 0 {
        return Err("Invalid audio device parameters".to_string());
    }
    let config: StreamConfig = supported.into();
    // Keep 750 ms of PCM in the system mix format (at least 2048 frames for decoder chunks).
    let rb_frames = (sample_rate as usize * 3 / 4).max(2048);
    let (prod, cons) = HeapRb::<f32>::new(rb_frames * channels).split();

    let err_clock = clock.clone();
    let err_fn = move |err: cpal::Error| {
        if err.kind() == cpal::ErrorKind::Xrun {
            err_clock.underruns.fetch_add(1, Ordering::Relaxed);
            return;
        }
        err_clock.set_stream_error(format!("Audio device error: {err}"));
    };

    let (eq, processor) = Equalizer::new(sample_rate, channels);
    let stream = match sample_format {
        SampleFormat::F32 => {
            build_cpal_stream_f32(&device, &config, cons, clock, processor, err_fn)
        }
        SampleFormat::I16 => {
            build_cpal_stream_converted::<i16>(&device, &config, cons, clock, processor, err_fn)
        }
        SampleFormat::U16 => {
            build_cpal_stream_converted::<u16>(&device, &config, cons, clock, processor, err_fn)
        }
        SampleFormat::I32 => {
            build_cpal_stream_converted::<i32>(&device, &config, cons, clock, processor, err_fn)
        }
        other => Err(format!("Unsupported device sample format: {other:?}")),
    }?;

    stream
        .play()
        .map_err(|e| format!("Failed to start audio stream: {e}"))?;

    let output = ActiveOutputStream {
        sample_rate,
        channels,
        eq,
        _backend: BackendHandle::Cpal { _stream: stream },
    };
    Ok((output, prod))
}

fn build_cpal_stream_f32(
    device: &cpal::Device,
    config: &StreamConfig,
    mut cons: HeapCons<f32>,
    clock: Arc<SharedAudioClock>,
    mut eq: Equalizer,
    err_fn: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<Stream, String> {
    let channels = config.channels as usize;
    device
        .build_output_stream(
            *config,
            move |data: &mut [f32], _| {
                consume_interleaved_f32(&mut cons, &clock, &mut eq, channels, data);
            },
            err_fn,
            None,
        )
        .map_err(|e| format!("Failed to open CPAL stream: {e}"))
}

fn build_cpal_stream_converted<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut cons: HeapCons<f32>,
    clock: Arc<SharedAudioClock>,
    mut eq: Equalizer,
    err_fn: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<Stream, String>
where
    T: SizedSample + Sample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut scratch = vec![0.0f32; 2048 * channels];
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], _| {
                for chunk in data.chunks_mut(scratch.len()) {
                    let buf = &mut scratch[..chunk.len()];
                    consume_interleaved_f32(&mut cons, &clock, &mut eq, channels, buf);
                    for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                        *dst = T::from_sample(src.clamp(-1.0, 1.0));
                    }
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| format!("Failed to open CPAL stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::HeapRb;
    use ringbuf::traits::{Producer, Split};

    #[test]
    fn equalizer_does_not_ring_into_underruns_or_across_a_seek() {
        let clock = SharedAudioClock::new(1.);
        let (mut prod, mut cons) = HeapRb::<f32>::new(32).split();
        let (mut tx, mut eq) = Equalizer::new(48000, 2);
        let mut profile = Profile::default();
        profile.bands[5].db = 9.;
        prod.push_slice(&[0.5, 0., 0., 0.]);
        tx.write(profile.design(48000));
        let mut out = [0.; 16];
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert!(out[2].abs() > 0.001);
        assert_eq!(out[4..], [0.; 12]);
        assert_eq!(clock.position(), 2);
        clock.request_flush(25);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        prod.push_slice(&[0.; 16]);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(out, [0.; 16]);
        assert_eq!(clock.position(), 33);
    }

    #[test]
    fn late_flush_blocks_new_pcm_until_ack() {
        let (_, mut eq) = Equalizer::new(48000, 2);
        let clock = SharedAudioClock::new(1.0);
        let (mut prod, mut cons) = HeapRb::<f32>::new(16).split();
        prod.push_slice(&[0.1; 4]);
        clock.request_flush(100);
        assert!(clock.flush_pending());
        assert_eq!(clock.position(), 100);
        let mut out = [0.0; 4];
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(out, [0.0; 4]);
        assert!(!clock.flush_pending());
        prod.push_slice(&[0.7; 4]);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(out, [0.7; 4]);
        assert_eq!(clock.position(), 102);
    }

    #[test]
    fn test_ringbuf_underrun_freezes_clock_and_marks_buffering() {
        let (_, mut eq) = Equalizer::new(48000, 2);
        let rb = HeapRb::<f32>::new(64);
        let (mut prod, mut cons) = rb.split();
        let clock = SharedAudioClock::new(0.5);

        // Push 4 stereo frames (8 samples)
        let input = [1.0f32; 8];
        assert_eq!(prod.push_slice(&input), 8);

        let mut out = [99.0f32; 16]; // asks for 8 stereo frames
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(clock.played_out_frames.load(Ordering::Relaxed), 4);
        // Volume 0.5 applied to popped frames, remaining 8 samples zeroed
        assert_eq!(&out[..8], &[0.5f32; 8]);
        assert_eq!(&out[8..], &[0.0f32; 8]);
        assert!(!clock.is_buffering.load(Ordering::Relaxed));

        // Now ringbuf is empty while decoder is waiting on network -> clock freezes & buffering = true
        clock.decoder_waiting_network.store(true, Ordering::Relaxed);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(clock.played_out_frames.load(Ordering::Relaxed), 4);
        assert!(clock.is_buffering.load(Ordering::Relaxed));
        assert_eq!(out, [0.0f32; 16]);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out);
        assert_eq!(clock.underruns.load(Ordering::Relaxed), 1);

        // Network data arrives -> buffering clears & clock advances again
        prod.push_slice(&[0.8f32; 8]);
        consume_interleaved_f32(&mut cons, &clock, &mut eq, 2, &mut out[..8]);
        assert_eq!(clock.played_out_frames.load(Ordering::Relaxed), 8);
        assert!(!clock.is_buffering.load(Ordering::Relaxed));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Windows default audio output"]
    fn opens_default_output_in_system_mix_format() {
        let config = cpal::default_host()
            .default_output_device()
            .unwrap()
            .default_output_config()
            .unwrap();
        let clock = SharedAudioClock::new(0.0);
        clock.paused.store(true, Ordering::Relaxed);
        let (output, _producer) = open_output_stream(clock).unwrap();
        assert_eq!(output.sample_rate, config.sample_rate());
        assert_eq!(output.channels, config.channels() as usize);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows Audio service"]
    fn register_default_output_notifications() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let _registration = watch_default_output(tx).unwrap();
    }
}
