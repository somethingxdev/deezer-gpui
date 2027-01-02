use crate::audio::buffer::{append_remixed, convert_unplayed_pcm};
use crate::audio::controller::{AudioCmd, AudioController, PlaybackSnapshot};
use crate::audio::decoder::test_util::{
    make_decoder_error_flac_bytes, make_valid_flac_bytes, make_valid_flac_bytes_with_frames,
};
use crate::audio::decoder::{ReadStatus, SymphoniaTrackDecoder, TrackEndReason};
use crate::audio::engine::OpenedOutput;
use crate::audio::output::{SharedAudioClock, open_virtual_output_for_test};
use crate::audio::resampler::ResamplerPipeline;
use crate::audio::worker::{CancelToken, PreparedPlayback};
use crate::crypto::{ProgressiveInner, pump_stream};
use crate::deezer::Track;
use crate::queue::PlaybackQueue;
use ringbuf::{HeapRb, traits::Split};
use std::io::{self, Cursor, Read};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

fn test_track(id: &str) -> Track {
    Track {
        id: id.into(),
        title: format!("Track {id}").into(),
        artist: "Artist".into(),
        album: "Album".into(),
        duration_secs: 1,
        ..Default::default()
    }
}

pub(super) fn open_virtual_ringbuf(volume: f32, paused: bool) -> Result<OpenedOutput, String> {
    virtual_output::<44_100>(volume, paused)
}

fn virtual_output<const RATE: u32>(volume: f32, paused: bool) -> Result<OpenedOutput, String> {
    let clock = SharedAudioClock::new(volume);
    clock.paused.store(paused, Ordering::Relaxed);
    let rb = HeapRb::<f32>::new(RATE as usize * 2);
    let (prod, cons) = rb.split();
    let out = open_virtual_output_for_test(RATE, 2, cons, clock.clone());
    Ok((out, prod, clock))
}

/// Blocking reader that delivers `initial` bytes and then blocks until `release` is set.
struct StallingReader {
    initial: Vec<u8>,
    pos: usize,
    release: Arc<AtomicBool>,
}

impl Read for StallingReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.initial.len() {
            let n = (self.initial.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.initial[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        while !self.release.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(5));
        }
        Ok(0)
    }
}

fn wait_for(ctrl: &AudioController, ready: impl Fn(&PlaybackSnapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let snap = ctrl.snapshot();
        assert!(snap.error.is_none(), "{:?}", snap.error);
        if ready(&snap) {
            return;
        }
        assert!(Instant::now() < deadline, "playback timeout: {snap:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn flac_buffer(bytes: Vec<u8>) -> Arc<ProgressiveInner> {
    let buf = ProgressiveInner::new(Some(bytes.len() as u64)).unwrap();
    pump_stream(Cursor::new(bytes), None, buf.clone());
    buf
}

fn prepared(play_id: u64, track: Track, buf: Arc<ProgressiveInner>) -> PreparedPlayback {
    PreparedPlayback {
        for_play_id: None,
        play_id,
        track: Arc::new(track),
        format_badge: "FLAC".into(),
        decoder: SymphoniaTrackDecoder::open(buf.clone(), "FLAC").unwrap(),
        buf,
    }
}

fn short_track(play_id: u64, track: Track) -> PreparedPlayback {
    prepared(
        play_id,
        track,
        flac_buffer(make_valid_flac_bytes_with_frames(16)),
    )
}

fn preload(for_play_id: u64, play_id: u64, track: Track) -> PreparedPlayback {
    PreparedPlayback {
        for_play_id: Some(for_play_id),
        ..short_track(play_id, track)
    }
}

fn start_prepared(ctrl: &AudioController, prep: PreparedPlayback) {
    ctrl.select(prep.play_id, prep.track.clone());
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(prep)));
}

#[test]
fn remix_preserves_both_front_channels_and_leaves_surround_silent() {
    let mut mono = vec![0.25];
    append_remixed(&[0., 1., 1., 0., 1., 1., -1., 1.], 2, 1, &mut mono);
    assert_eq!(mono, [0.25, 0.5, 0.5, 1., 0.]);
    let surround = convert_unplayed_pcm(vec![0.25, 0.75], 48_000, 2, 48_000, 6);
    assert_eq!(surround, [0.25, 0.75, 0., 0., 0., 0.]);
    assert_eq!(convert_unplayed_pcm(surround, 48_000, 6, 48_000, 1), [0.5]);
    assert_eq!(
        convert_unplayed_pcm(vec![1.], 48_000, 1, 48_000, 2),
        [1., 1.]
    );
}

#[test]
fn preparation_failure_retries_the_selected_occurrence_and_ignores_stale_errors() {
    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    let mut queue = PlaybackQueue::new();
    let tracks = Arc::new(vec![test_track("A"), test_track("A")]);
    let (id, track) = queue.select_from(&tracks, 1).unwrap();
    ctrl.select(id, Arc::new(track));
    ctrl.seek(id, Duration::from_millis(500));
    ctrl.preparation_failed(id, "offline".into());
    ctrl.seek(id, Duration::ZERO);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ctrl.snapshot().needs_reload || ctrl.snapshot().position_secs != 0.0 {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let snap = ctrl.snapshot();
    assert!(!snap.is_loading && !snap.is_playing);
    assert_eq!(snap.error.as_deref(), Some("offline"));
    let (retry, track) = queue.retry_current(snap.play_id).unwrap();
    assert_eq!(queue.current_source_index(), Some(1));
    assert!(queue.retry_current(id).is_none());
    let prep = prepared(retry, track, flac_buffer(make_valid_flac_bytes()));
    ctrl.select(retry, prep.track.clone());
    ctrl.preparation_failed(id, "stale".into());
    while ctrl.snapshot().play_id == id {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    wait_for(&ctrl, |s| {
        s.play_id == retry && s.is_loading && !s.needs_reload
    });
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(prep)));
    wait_for(&ctrl, |s| s.finished_track.is_some());
}

#[test]
fn late_preparation_cannot_replace_the_selection_or_release_pause() {
    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    let stale = short_track(1, test_track("A"));
    let old = stale.buf.clone();
    let current = short_track(2, test_track("B"));
    let track = current.track.clone();
    ctrl.select(1, stale.track.clone());
    ctrl.select(2, track.clone());
    ctrl.pause();
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(stale)));
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(current)));
    wait_for(&ctrl, |s| s.play_id == 2 && !s.is_loading);
    assert!(old.is_cancelled());
    let snap = ctrl.take_snapshot();
    assert!(!snap.is_playing && snap.finished_track.is_none());
    assert!(Arc::ptr_eq(&track, snap.current_track.as_ref().unwrap()));
    assert!(Arc::ptr_eq(
        &snap.format_badge,
        &ctrl.take_snapshot().format_badge
    ));
    ctrl.select(3, track);
    wait_for(&ctrl, |s| s.play_id == 3 && s.is_loading);
    assert_eq!(ctrl.snapshot().sample_rate_hz, 0);
}

#[test]
fn test_resampler_44100_to_48000_and_bypass() {
    // Bit-perfect bypass
    let mut bypass = ResamplerPipeline::new(44_100, 44_100, 2).unwrap();
    let src = vec![0.25f32; 2048];
    let mut dst = Vec::new();
    bypass.process_interleaved(&src, &mut dst);
    assert_eq!(dst, src);

    // 44.1 kHz -> 48 kHz FFT resampling
    let mut fft = ResamplerPipeline::new(44_100, 48_000, 2).unwrap();
    let input_frames = 4410usize; // 100ms @ 44.1kHz
    let src_stereo = vec![0.1f32; input_frames * 2];
    let mut out = Vec::new();
    fft.process_interleaved(&src_stereo, &mut out);
    fft.flush_tail(&mut out);

    assert_eq!(out.len(), 4800 * 2);
}

#[test]
fn resampler_drains_large_fft_blocks_exactly_once() {
    let mut fft = ResamplerPipeline::new(384_000, 44_100, 1).unwrap();
    let mut out = Vec::new();
    fft.process_interleaved(&[0.25; 5120], &mut out);
    fft.flush_tail(&mut out);
    assert_eq!(out.len(), 588);
    fft.flush_tail(&mut out);
    assert_eq!(out.len(), 588);
}

#[test]
fn device_change_preserves_nonzero_pcm_at_the_join() {
    let input = [0.5, -0.25].repeat(5120);
    let mut old = ResamplerPipeline::new(44_100, 48_000, 2).unwrap();
    let mut pcm = Vec::new();
    old.process_interleaved(&input, &mut pcm);
    old.flush_tail(&mut pcm);
    let mut pcm = convert_unplayed_pcm(pcm, 48_000, 2, 96_000, 2);
    let join = pcm.len();
    let mut new = ResamplerPipeline::new(44_100, 96_000, 2).unwrap();
    new.process_interleaved(&input, &mut pcm);
    new.flush_tail(&mut pcm);
    assert_eq!(join, 5573 * 2 * 2);
    assert_eq!(pcm.len() - join, 11146 * 2);
    for frame in pcm[join - 64..join + 64].as_chunks::<2>().0 {
        assert!(
            (frame[0] - 0.5).abs() < 1e-4 && (frame[1] + 0.25).abs() < 1e-4,
            "{frame:?}"
        );
    }
}

#[test]
fn test_audio_controller_stop() {
    let ctrl = AudioController::new();
    ctrl.set_volume(0.6);
    ctrl.select(1, Arc::new(test_track("pause")));
    wait_for(&ctrl, |s| s.is_loading && s.is_playing);
    ctrl.pause();
    wait_for(&ctrl, |s| s.is_loading && !s.is_playing);
    assert_eq!(
        ctrl.snapshot().media_playback(false),
        crate::media::PlaybackStatus::Paused
    );
    ctrl.resume();
    wait_for(&ctrl, |s| s.is_loading && s.is_playing);
    ctrl.stop();
    wait_for(&ctrl, |s| s.current_track.is_none());
    let snap = ctrl.snapshot();
    assert_eq!(
        snap.media_playback(false),
        crate::media::PlaybackStatus::Stopped
    );
    assert!(!snap.is_playing);
    assert!(!snap.is_loading);
    assert!(!snap.is_buffering);
    assert!(snap.current_track.is_none());
}

#[test]
fn test_partial_flac_controls_seek_hotswap_and_shutdown_non_blocking() {
    let full = make_valid_flac_bytes_with_frames(256);
    // Deliver one full 2048-byte stripe so pump_stream flushes header + initial frames, then stall.
    let partial_len = crate::crypto::STRIPE_SIZE;
    assert!(full.len() > partial_len + 64);
    let release = Arc::new(AtomicBool::new(false));
    let buf = ProgressiveInner::new(Some(full.len() as u64)).unwrap();

    let buf_dl = buf.clone();
    let rel_dl = release.clone();
    let initial = full[..partial_len].to_vec();
    let dl_thread = thread::spawn(move || {
        let reader = StallingReader {
            initial,
            pos: 0,
            release: rel_dl,
        };
        pump_stream(reader, None, buf_dl);
    });

    buf.wait_for_initial_bytes(partial_len as u64).unwrap();
    assert!(!buf.is_done());

    let mut ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    start_prepared(&ctrl, prepared(1, test_track("partial"), buf.clone()));

    // A seek into the missing tail must be interruptible by a seek back into the buffer.
    ctrl.seek(1, Duration::from_secs(5));
    wait_for(&ctrl, |s| s.position_secs == 5.0 && s.is_buffering);
    ctrl.seek(1, Duration::from_millis(50));
    wait_for(&ctrl, |s| {
        (0.06..4.5).contains(&s.position_secs) && !s.is_buffering
    });
    assert!(!buf.is_done());
    ctrl.seek(1, Duration::from_secs(5));
    wait_for(&ctrl, |s| s.position_secs == 5.0 && s.is_buffering);

    // 2) Pause and device hot-swap must remain responsive while decoder is stalled on network.
    ctrl.pause();
    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(virtual_output::<48_000>));
    let t1 = Instant::now();
    let mut responsive = false;
    while t1.elapsed() < Duration::from_millis(300) {
        let snap = ctrl.snapshot();
        if !snap.is_playing && snap.sample_rate_hz == 48_000 {
            responsive = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        responsive,
        "pause and device hot-swap must not block on stalled network read"
    );

    // 3) Shutdown with join must finish promptly without hanging UI.
    let t2 = Instant::now();
    ctrl.shutdown();
    assert!(
        t2.elapsed() < Duration::from_millis(500),
        "shutdown+join hung: {:?}",
        t2.elapsed()
    );

    release.store(true, Ordering::SeqCst);
    let _ = dl_thread.join();
}

#[test]
fn seek_before_preparation_waits_for_data_then_replays_after_eof() {
    let mut bytes = make_valid_flac_bytes_with_frames(256);
    let buf = ProgressiveInner::new(Some(bytes.len() as u64)).unwrap();
    let buffer = Arc::downgrade(&buf);
    let tail = bytes.split_off(crate::crypto::STRIPE_SIZE);
    let release = Arc::new(AtomicBool::new(false));
    let reader = StallingReader {
        initial: bytes,
        pos: 0,
        release: release.clone(),
    };
    let writer = buf.clone();
    let download =
        thread::spawn(move || pump_stream(reader.chain(Cursor::new(tail)), None, writer));
    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    ctrl.select(7, Arc::new(test_track("A")));
    ctrl.seek(7, Duration::from_secs(1));
    ctrl.seek(7, Duration::from_secs(5));
    wait_for(&ctrl, |s| s.is_loading && s.position_secs == 5.0);
    buf.wait_for_initial_bytes(crate::crypto::STRIPE_SIZE as u64)
        .unwrap();
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(prepared(
        7,
        test_track("A"),
        buf,
    ))));
    wait_for(&ctrl, |s| s.is_buffering && s.position_secs == 5.0);
    release.store(true, Ordering::SeqCst);
    download.join().unwrap();
    wait_for(&ctrl, |s| s.finished_track.is_some());
    assert_eq!(ctrl.take_snapshot().finished_track, Some(7));
    assert!(buffer.upgrade().is_some());

    ctrl.pause();
    ctrl.seek(7, Duration::from_secs(2));
    wait_for(&ctrl, |s| {
        s.last_end_reason.is_none() && s.position_secs == 2.
    });
    assert!(!ctrl.snapshot().is_playing);
    ctrl.resume();
    wait_for(&ctrl, |s| {
        s.is_playing && (2.01..5.0).contains(&s.position_secs)
    });
    assert!(ctrl.snapshot().last_end_reason.is_none());
    wait_for(&ctrl, |s| s.finished_track.is_some());
    ctrl.toggle_pause();
    wait_for(&ctrl, |s| {
        s.is_playing && (0.01..2.0).contains(&s.position_secs)
    });
    assert!(ctrl.take_snapshot().finished_track.is_none());
    ctrl.stop();
    wait_for(&ctrl, |s| s.current_track.is_none());
    assert!(buffer.upgrade().is_none());
}

#[test]
fn test_multiple_consecutive_gapless_transitions_and_play_id_sync() {
    let mut queue = PlaybackQueue::new();
    let list = Arc::new(vec![test_track("T1"), test_track("T2"), test_track("T3")]);
    let (play_id_1, t1) = queue.select_from(&list, 0).unwrap();

    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    // Pause while wiring Track 1 + Track 2 preload so Track 1 doesn't finish before preload arrives.
    start_prepared(&ctrl, short_track(play_id_1, t1));
    ctrl.pause();

    // Stale preload with wrong for_play_id must be rejected.
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(
        999,
        888,
        test_track("STALE"),
    ))));

    // Valid preload for Track 2
    let (for_1, play_id_2, t2) = queue.prepare_preload_next().unwrap();
    assert_eq!(for_1, play_id_1);
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(for_1, play_id_2, t2))));
    // A cancelled worker for the same parent may complete after the replacement.
    let stale = preload(for_1, 999, test_track("STALE"));
    stale.buf.cancel();
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(stale)));
    ctrl.resume();

    // Wait for gapless transition T1 -> T2 and synchronize PlaybackQueue
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut advanced_to_t2 = false;
    while Instant::now() < deadline {
        for adv in ctrl.take_snapshot().gapless_advances {
            if adv.track.id == "T2" {
                assert!(queue.commit_gapless_advance(adv.from_play_id, adv.to_play_id, &adv.track));
                assert!(queue.is_current_play(play_id_2));
                assert_eq!(ctrl.snapshot().play_id, play_id_2);
                advanced_to_t2 = true;
            }
        }
        if advanced_to_t2 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(advanced_to_t2, "expected gapless advance T1 -> T2");

    // Immediately preload Track 3 using the synchronized play_id_2!
    let (for_2, play_id_3, t3) = queue.prepare_preload_next().unwrap();
    assert_eq!(for_2, play_id_2);
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(for_2, play_id_3, t3))));

    // Both the transition and EOF can occur before a single UI tick.
    wait_for(&ctrl, |s| s.finished_track.is_some());
    let snap = ctrl.take_snapshot();
    assert_eq!(snap.gapless_advances.len(), 1);
    let adv = &snap.gapless_advances[0];
    assert_eq!(adv.track.id, "T3");
    assert!(queue.commit_gapless_advance(adv.from_play_id, adv.to_play_id, &adv.track));
    assert!(queue.is_current_play(play_id_3));
    assert_eq!(snap.play_id, play_id_3);
    assert_eq!(snap.finished_track, Some(play_id_3));
    let drained = ctrl.take_snapshot();
    assert!(drained.gapless_advances.is_empty() && drained.finished_track.is_none());
    assert_eq!(
        ctrl.snapshot().last_end_reason,
        Some(TrackEndReason::NaturalEof)
    );
}

#[test]
fn test_finished_track_play_id_rejects_stale_auto_next() {
    let mut queue = PlaybackQueue::new();
    let list = Arc::new(vec![test_track("A"), test_track("B"), test_track("C")]);
    let (play_a, track_a) = queue.select_from(&list, 0).unwrap();

    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    start_prepared(
        &ctrl,
        prepared(play_a, track_a, flac_buffer(make_valid_flac_bytes())),
    );

    // Wait for Track A to finish naturally
    wait_for(&ctrl, |s| s.finished_track.is_some());
    let done_play_id = ctrl.take_snapshot().finished_track.unwrap();
    assert_eq!(done_play_id, play_a);
    assert_eq!(ctrl.snapshot().current_track.unwrap().id, "A");

    // User already clicked Track C before tick processed Track A's finish
    let (play_c, _) = queue.select_from(&list, 2).unwrap();
    assert_ne!(play_c, done_play_id);
    assert!(!queue.is_current_play(done_play_id));
}

#[test]
fn partial_read_reports_the_decoder_error_after_the_valid_frames() {
    let buf = flac_buffer(make_decoder_error_flac_bytes());
    let mut decoder = SymphoniaTrackDecoder::open(buf, "FLAC").unwrap();
    let mut out = Vec::new();
    assert_eq!(
        decoder.read_frames_status(1, &mut out, 3072),
        ReadStatus::Frames(2048)
    );
    assert!(matches!(
        decoder.read_frames_status(1, &mut out, 1024),
        ReadStatus::Ended(TrackEndReason::DecoderError(_))
    ));
    assert_eq!(out.len(), 2048);
}

#[test]
fn test_end_reasons_network_error_decoder_error_and_cancelled() {
    // 1) Network error (truncated multi-frame FLAC stream) must NOT emit finished_track
    let full = make_valid_flac_bytes_with_frames(256);
    let truncated = full[..crate::crypto::STRIPE_SIZE].to_vec();
    let buf_net = ProgressiveInner::new(Some(full.len() as u64)).unwrap();
    pump_stream(Cursor::new(truncated), None, buf_net.clone());
    assert!(!buf_net.completed_cleanly());
    let mut ctrl = AudioController::with_output_opener(virtual_output::<48_000>);
    start_prepared(&ctrl, prepared(10, test_track("net-err"), buf_net));

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut got_net_err = false;
    while Instant::now() < deadline {
        let snap = ctrl.snapshot();
        if matches!(snap.last_end_reason, Some(TrackEndReason::NetworkError(_))) {
            assert!(snap.needs_reload);
            assert!(snap.finished_track.is_none());
            assert!(snap.error.is_some());
            got_net_err = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(got_net_err, "expected TrackEndReason::NetworkError");

    // 2) Decoder error: valid FLAC framing (CRC8+CRC16) with invalid subframe padding
    // across 6 frames (> MAX_DECODE_RETRIES) on a cleanly completed buffer.
    let buf_dec = flac_buffer(make_decoder_error_flac_bytes());
    assert!(buf_dec.completed_cleanly());
    start_prepared(&ctrl, prepared(11, test_track("dec-err"), buf_dec));

    let deadline2 = Instant::now() + Duration::from_secs(15);
    let mut got_dec_err = false;
    while Instant::now() < deadline2 {
        let snap = ctrl.snapshot();
        if matches!(snap.last_end_reason, Some(TrackEndReason::DecoderError(_))) {
            assert_eq!((snap.position_secs * 48_000.).round(), 2229.);
            assert!(snap.needs_reload);
            assert!(snap.finished_track.is_none());
            assert!(snap.error.is_some());
            got_dec_err = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(got_dec_err, "expected TrackEndReason::DecoderError");

    // 3) Cancellation via Stop must set TrackEndReason::Cancelled with no error and no finished_track
    start_prepared(&ctrl, prepared(12, test_track("cancel"), flac_buffer(full)));
    ctrl.pause();
    ctrl.stop();
    ctrl.shutdown();
    let snap = ctrl.snapshot();
    assert_eq!(snap.last_end_reason, Some(TrackEndReason::Cancelled));
    assert!(snap.finished_track.is_none());
    assert!(snap.error.is_none());
}

#[test]
fn test_cancel_token_wakes_buffer_immediately_without_watcher_thread() {
    let token = CancelToken::new();
    let buf = ProgressiveInner::new(Some(1024 * 1024)).unwrap();
    token.attach(buf.clone());

    let buf_wait = buf.clone();
    let waiter = thread::spawn(move || buf_wait.wait_for_initial_bytes(64 * 1024));
    thread::sleep(Duration::from_millis(15));

    let t0 = Instant::now();
    token.cancel();
    let res = waiter.join().unwrap();
    assert_eq!(res.as_ref().map_err(String::as_str), Err("Cancelled"));
    assert!(
        t0.elapsed() < Duration::from_millis(100),
        "CancelToken wake took too long: {:?}",
        t0.elapsed()
    );
}

#[test]
fn test_partial_device_swap_preserves_unplayed_pcm_and_recovers_on_open_error() {
    let full = make_valid_flac_bytes_with_frames(256);
    let partial_len = crate::crypto::STRIPE_SIZE;
    let release = Arc::new(AtomicBool::new(false));
    let buf = ProgressiveInner::new(Some(full.len() as u64)).unwrap();

    let buf_dl = buf.clone();
    let rel_dl = release.clone();
    let initial = full[..partial_len].to_vec();
    let tail = full[partial_len..].to_vec();
    let dl_thread = thread::spawn(move || {
        let reader = StallingReader {
            initial,
            pos: 0,
            release: rel_dl,
        };
        pump_stream(reader.chain(Cursor::new(tail)), None, buf_dl);
    });

    buf.wait_for_initial_bytes(partial_len as u64).unwrap();
    assert!(!buf.is_done());

    let ctrl = AudioController::with_output_opener(virtual_output::<48_000>);
    start_prepared(&ctrl, prepared(1, test_track("partial-pcm"), buf.clone()));
    // Pause immediately so decoded frames accumulate in ringbuf/unplayed_history without being played.
    ctrl.pause();
    thread::sleep(Duration::from_millis(60));
    let pos_before = ctrl.snapshot().position_secs;

    // Losing the default device must not send sound back to the previous speakers.
    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(|_, _| Err("offline".into())));
    let deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.snapshot().error.as_deref() != Some("offline") {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(ctrl.snapshot().sample_rate_hz, 0);

    // A new system default must preserve the pause and all unplayed PCM.
    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(virtual_output::<96_000>));
    let deadline_ok = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline_ok {
        let snap = ctrl.snapshot();
        if snap.sample_rate_hz == 96_000 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!ctrl.snapshot().is_playing);
    assert!(ctrl.snapshot().error.is_none());
    assert_eq!(ctrl.snapshot().sample_rate_hz, 96_000);

    // Resume and release the rest of the download -> full 256-frame (~5.94s) duration must play out.
    ctrl.resume();
    release.store(true, Ordering::SeqCst);

    let deadline_end = Instant::now() + Duration::from_secs(20);
    let mut finished = false;
    while Instant::now() < deadline_end {
        let snap = ctrl.take_snapshot();
        if let Some(pid) = snap.finished_track {
            assert_eq!(pid, 1);
            assert_eq!(snap.current_track.unwrap().id, "partial-pcm");
            finished = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        finished,
        "partial track should complete cleanly after the new default becomes available"
    );
    // At 44.1 -> 48 -> 96 kHz only rounding at the two rate conversions is allowed.
    let final_pos = ctrl.snapshot().position_secs;
    assert!(
        (final_pos - 256. * 1024. / 44_100.).abs() <= 3. / 96_000. && final_pos > pos_before,
        "unexpected duration after output change: {final_pos}s"
    );

    let _ = dl_thread.join();
}

#[test]
fn stale_seek_cannot_move_a_new_selection_of_the_same_track() {
    let mut ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    let track = Arc::new(test_track("A"));
    ctrl.select(1, track.clone());
    ctrl.select(2, track);
    ctrl.seek(2, Duration::from_secs(3));
    ctrl.seek(1, Duration::from_secs(12));
    ctrl.shutdown();
    assert_eq!(ctrl.snapshot().position_secs, 3.);
}

#[test]
fn test_seek_on_gapless_boundary_seeks_audible_prev_track_and_keeps_play_id() {
    let mut queue = PlaybackQueue::new();
    let list = Arc::new(vec![test_track("T1"), test_track("T2")]);
    let (play_id_1, t1) = queue.select_from(&list, 0).unwrap();

    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    start_prepared(&ctrl, short_track(play_id_1, t1));
    ctrl.pause();

    let (for_1, play_id_2, t2) = queue.prepare_preload_next().unwrap();
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(for_1, play_id_2, t2))));

    // Wait until T1 has decoded completely into ringbuf and handed off to T2 behind
    // TrackBoundary while paused (so T1 is still audible/displayed and boundaries == 1).
    wait_for(&ctrl, |s| s.pending_boundaries == 1);
    assert_eq!(
        ctrl.snapshot()
            .current_track
            .as_ref()
            .map(|t| t.id.as_str()),
        Some("T1")
    );
    assert!(ctrl.take_snapshot().gapless_advances.is_empty());

    // Seek right on the gapless boundary -> must seek audible T1 (NOT T2), restore play_id_1,
    // and bump boundary_cancels so the UI knows it may preload T2 again without redundant downloads on normal seeks.
    assert_eq!(ctrl.snapshot().boundary_cancels, 0);
    ctrl.seek(play_id_1, Duration::from_millis(100));
    wait_for(&ctrl, |s| {
        s.boundary_cancels == 1 && s.position_secs >= 0.05
    });
    let snap_after_seek = ctrl.snapshot();
    assert_eq!(snap_after_seek.boundary_cancels, 1);
    assert_eq!(
        snap_after_seek
            .current_track
            .as_ref()
            .map(|t| t.id.as_str()),
        Some("T1")
    );
    assert!(
        (0.05..=0.20).contains(&snap_after_seek.position_secs),
        "expected T1 seek near 0.10s, got {:.3}s",
        snap_after_seek.position_secs
    );
    assert!(snap_after_seek.error.is_none());

    // Normal seek while boundaries == 0 must NOT bump boundary_cancels (keeps any active preload intact).
    ctrl.seek(play_id_1, Duration::from_millis(120));
    wait_for(&ctrl, |s| (s.position_secs - 0.12).abs() < 0.001);
    assert_eq!(ctrl.snapshot().boundary_cancels, 1);

    // Removing the next entry must also cancel a new, already buffered handoff.
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(
        play_id_1,
        play_id_2,
        test_track("T2"),
    ))));
    wait_for(&ctrl, |s| s.pending_boundaries == 1);
    ctrl.cancel_preload(play_id_1);
    wait_for(&ctrl, |s| {
        s.pending_boundaries == 0 && s.boundary_cancels == 2
    });
    assert!(!ctrl.snapshot().is_playing);

    ctrl.resume();
    wait_for(&ctrl, |s| s.finished_track.is_some());
    let done = ctrl.take_snapshot();
    assert!(done.gapless_advances.is_empty());
    assert_eq!(done.finished_track, Some(play_id_1));
    assert_eq!(done.current_track.unwrap().id, "T1");
    assert!(queue.is_current_play(play_id_1));
}

#[test]
fn test_device_swap_on_gapless_boundary_preserves_tail_and_advances_cleanly() {
    let mut queue = PlaybackQueue::new();
    let list = Arc::new(vec![test_track("T1"), test_track("T2")]);
    let (play_id_1, t1) = queue.select_from(&list, 0).unwrap();

    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    start_prepared(&ctrl, short_track(play_id_1, t1));
    ctrl.pause();

    let (for_1, play_id_2, t2) = queue.prepare_preload_next().unwrap();
    ctrl.send_cmd(AudioCmd::Prepared(Box::new(preload(for_1, play_id_2, t2))));

    // Wait until T1 is decoded and handed off to T2 behind TrackBoundary while paused.
    wait_for(&ctrl, |s| s.pending_boundaries == 1);
    assert_eq!(
        ctrl.snapshot()
            .current_track
            .as_ref()
            .map(|t| t.id.as_str()),
        Some("T1")
    );

    // Hot-swap to a 48kHz DAC right on the gapless boundary!
    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(virtual_output::<48_000>));
    wait_for(&ctrl, |s| s.sample_rate_hz == 48_000);
    // Audible track must still be T1 until T1's preserved tail finishes playing!
    assert_eq!(
        ctrl.snapshot()
            .current_track
            .as_ref()
            .map(|t| t.id.as_str()),
        Some("T1")
    );

    ctrl.resume();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut advanced_to_t2 = false;
    let mut finished_t2 = false;
    while Instant::now() < deadline {
        let snap = ctrl.take_snapshot();
        for adv in snap.gapless_advances {
            assert_eq!(adv.from_play_id, play_id_1);
            assert_eq!(adv.to_play_id, play_id_2);
            assert_eq!(adv.track.id, "T2");
            assert!(queue.commit_gapless_advance(adv.from_play_id, adv.to_play_id, &adv.track));
            advanced_to_t2 = true;
        }
        if let Some(pid) = snap.finished_track {
            assert_eq!(pid, play_id_2);
            assert_eq!(snap.current_track.unwrap().id, "T2");
            finished_t2 = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(
        advanced_to_t2,
        "gapless boundary must survive 44.1->48k device hot-swap"
    );
    assert!(
        finished_t2,
        "T2 must finish cleanly with play_id_2 after boundary swap"
    );
    assert!(queue.is_current_play(play_id_2));
}

#[test]
fn failed_default_output_change_stops_until_resume() {
    fn fail_once(volume: f32, paused: bool) -> Result<OpenedOutput, String> {
        static FAILED: AtomicBool = AtomicBool::new(false);
        if !FAILED.swap(true, Ordering::Relaxed) {
            return Err("Audio device disconnected".into());
        }
        open_virtual_ringbuf(volume, paused)
    }

    let ctrl = AudioController::with_output_opener(open_virtual_ringbuf);
    let buf = flac_buffer(make_valid_flac_bytes_with_frames(64));
    start_prepared(&ctrl, prepared(1, test_track("unplugged"), buf));
    let deadline = Instant::now() + Duration::from_secs(15);
    while ctrl.snapshot().position_secs == 0.0 {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }

    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(fail_once));
    while ctrl.snapshot().error.is_none() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let snap = ctrl.snapshot();
    assert!(
        !snap.is_playing,
        "is_playing must stay false when output is None"
    );
    assert!(!snap.is_buffering);
    assert!(!snap.needs_reload);
    assert!(
        snap.error
            .as_deref()
            .is_some_and(|e| e.contains("disconnected"))
    );
    // A later device arrival must stay paused until the user explicitly resumes.
    ctrl.send_cmd(AudioCmd::InjectDefaultOutput(open_virtual_ringbuf));
    while ctrl.snapshot().sample_rate_hz == 0 {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(!ctrl.snapshot().is_playing);
    ctrl.resume();
    while ctrl.take_snapshot().finished_track.is_none() {
        assert!(Instant::now() < deadline, "output did not recover");
        thread::sleep(Duration::from_millis(5));
    }
    let snap = ctrl.snapshot();
    assert!(
        (snap.duration_secs - snap.position_secs).abs() < 0.001,
        "{snap:?}"
    );
}

#[test]
fn running_output_error_stops_playback() {
    fn fail_after_open(volume: f32, paused: bool) -> Result<OpenedOutput, String> {
        let opened = open_virtual_ringbuf(volume, paused)?;
        opened.2.set_stream_error("device lost".into());
        Ok(opened)
    }
    let ctrl = AudioController::with_output_opener(fail_after_open);
    let buf = flac_buffer(make_valid_flac_bytes_with_frames(64));
    start_prepared(&ctrl, prepared(1, test_track("lost"), buf));
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let snap = ctrl.snapshot();
        if snap.error.as_deref() == Some("device lost") {
            assert!(!snap.is_playing && snap.sample_rate_hz == 0);
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}
