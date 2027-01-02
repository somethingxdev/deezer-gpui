use crate::audio::engine::{AudioEngine, OutputOpener, create_output_and_ringbuf};
use crate::audio::equalizer::Profile;
use crate::audio::worker::{PlayRequest, PreparedPlayback};
use crate::audio::{GaplessAdvance, TrackEndReason};
use crate::deezer::{DeezerClient, StreamInfo, Track};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct PlaybackSnapshot {
    pub play_id: u64,
    pub current_track: Option<Arc<Track>>,
    /// Includes loading and buffering while playback is requested.
    pub is_playing: bool,
    pub is_loading: bool,
    pub is_buffering: bool,
    pub position_secs: f32,
    pub duration_secs: f32,
    pub buffered_ratio: f32,
    pub format_badge: Arc<str>,
    pub sample_rate_hz: u32,
    pub error: Option<String>,
    pub needs_reload: bool,
    pub finished_track: Option<u64>,
    pub gapless_advances: VecDeque<GaplessAdvance>,
    pub boundary_cancels: u64,
    pub last_end_reason: Option<TrackEndReason>,
    #[cfg(test)]
    pub pending_boundaries: usize,
}

pub(super) enum AudioCmd {
    Select(u64, Arc<Track>),
    Prepare(Box<PlayRequest>),
    Prepared(Box<PreparedPlayback>),
    PrepFailed {
        play_id: u64,
        error: String,
    },
    CancelPreload(u64),
    Pause,
    Resume,
    TogglePause,
    Seek(u64, Duration),
    SetVolume(f32),
    SetEqualizer(Option<Profile>),
    #[cfg(test)]
    InjectDefaultOutput(OutputOpener),
    #[cfg(windows)]
    DefaultOutputChanged,
    Stop,
    Shutdown,
}

pub struct AudioController {
    tx: mpsc::Sender<AudioCmd>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    join: Option<JoinHandle<()>>,
}

impl AudioController {
    pub fn new() -> Self {
        Self::with_output_opener(create_output_and_ringbuf)
    }

    pub(super) fn with_output_opener(opener: OutputOpener) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let snap_bg = snapshot.clone();
        let tx_bg = tx.clone();

        let join = thread::Builder::new()
            .name("audio-engine".into())
            .spawn(move || AudioEngine::run(tx_bg, rx, snap_bg, opener))
            .expect("Failed to spawn audio thread");

        Self {
            tx,
            snapshot,
            join: Some(join),
        }
    }

    pub(super) fn send_cmd(&self, cmd: AudioCmd) {
        if self.tx.send(cmd).is_err()
            && let Ok(mut snap) = self.snapshot.lock()
        {
            snap.is_playing = false;
            snap.is_loading = false;
            snap.is_buffering = false;
            snap.error = Some("Audio engine stopped. Please restart the app.".into());
        }
    }

    pub fn select(&self, play_id: u64, track: Arc<Track>) {
        self.send_cmd(AudioCmd::Select(play_id, track));
    }

    pub fn preparation_failed(&self, play_id: u64, error: String) {
        self.send_cmd(AudioCmd::PrepFailed { play_id, error });
    }

    pub fn prepare(
        &self,
        for_play_id: Option<u64>,
        play_id: u64,
        track: Arc<Track>,
        stream: StreamInfo,
        client: Arc<DeezerClient>,
        prefer_flac: bool,
    ) {
        self.send_cmd(AudioCmd::Prepare(Box::new(PlayRequest {
            for_play_id,
            play_id,
            track,
            stream,
            client,
            prefer_flac,
        })));
    }

    pub fn cancel_preload(&self, play_id: u64) {
        self.send_cmd(AudioCmd::CancelPreload(play_id));
    }

    pub fn pause(&self) {
        self.send_cmd(AudioCmd::Pause);
    }

    pub fn resume(&self) {
        self.send_cmd(AudioCmd::Resume);
    }

    pub fn toggle_pause(&self) {
        self.send_cmd(AudioCmd::TogglePause);
    }

    pub fn seek(&self, play_id: u64, pos: Duration) {
        self.send_cmd(AudioCmd::Seek(play_id, pos));
    }

    pub fn set_volume(&self, vol: f32) {
        self.send_cmd(AudioCmd::SetVolume(vol.clamp(0.0, 1.0)));
    }

    pub fn set_equalizer(&self, profile: Option<Profile>) {
        self.send_cmd(AudioCmd::SetEqualizer(profile));
    }

    pub fn stop(&self) {
        self.send_cmd(AudioCmd::Stop);
    }

    pub fn shutdown(&mut self) {
        let Some(handle) = self.join.take() else {
            return;
        };
        let _ = self.tx.send(AudioCmd::Shutdown);
        if handle.join().is_err() {
            tracing::error!("audio_engine_panicked");
        }
    }

    /// Drain advances and EOF atomically so a short gapless track cannot finish between reads.
    pub fn take_snapshot(&self) -> PlaybackSnapshot {
        let Ok(mut state) = self.snapshot.lock() else {
            return PlaybackSnapshot::default();
        };
        let gapless_advances = std::mem::take(&mut state.gapless_advances);
        let finished_track = state.finished_track.take();
        PlaybackSnapshot {
            gapless_advances,
            finished_track,
            ..state.clone()
        }
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for AudioController {
    fn drop(&mut self) {
        self.shutdown();
    }
}
