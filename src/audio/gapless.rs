use crate::audio::controller::PlaybackSnapshot;
use crate::audio::engine::ActiveDecoderState;
use crate::audio::output::ActiveOutputStream;
use crate::audio::resampler::ResamplerPipeline;
use crate::audio::worker::{DecoderWorker, PreparedPlayback};
use crate::crypto::ProgressiveInner;
use crate::deezer::Track;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GaplessAdvance {
    pub from_play_id: u64,
    pub to_play_id: u64,
    pub track: Arc<Track>,
}

pub(super) struct TrackBoundary {
    pub(super) at_out_frame: u64,
    pub(super) from_play_id: u64,
    pub(super) to_play_id: u64,
    pub(super) track: Arc<Track>,
    pub(super) format_badge: Arc<str>,
    pub(super) sample_rate_hz: u32,
    pub(super) duration_secs: f32,
    pub(super) prev_buf: Arc<ProgressiveInner>,
}

/// Unified gapless handoff used both on immediate `NaturalEof` and on late `Preloaded`
/// arrival while the previous track is still draining its ring buffer.
pub(super) fn try_gapless_handoff(
    act: &mut ActiveDecoderState,
    next: PreparedPlayback,
    boundaries: &mut VecDeque<TrackBoundary>,
    active_play_id: &mut u64,
    out: &ActiveOutputStream,
    total_pushed_out_frames: u64,
) {
    if next.for_play_id != Some(*active_play_id) {
        next.buf.cancel();
        return;
    }
    let ch = out.channels;
    let next_rate = next.decoder.sample_rate();
    let next_dur = next
        .decoder
        .total_duration()
        .map(|d| d.as_secs_f32())
        .unwrap_or(next.track.duration_secs as f32);
    // Keep the current EOF intact on failure so normal auto-next can retry the track.
    let worker = match DecoderWorker::spawn(next.buf.clone(), next.decoder, ch) {
        Ok(worker) => worker,
        Err(error) => {
            tracing::warn!(play_id = next.play_id, %error, "gapless_decoder_start_failed");
            return;
        }
    };
    if next_rate != act.worker.src_rate {
        match ResamplerPipeline::new(next_rate, out.sample_rate, ch) {
            Ok(resampler) => {
                act.resampler.flush_tail(&mut act.pending);
                act.resampler = resampler;
            }
            Err(error) => {
                tracing::warn!(play_id = next.play_id, %error, "gapless_resampler_failed");
                return;
            }
        }
    } else if act.resampler.pending_frames() == 0 {
        // A late preload arrives after the previous tail was already padded and emitted.
        act.resampler.reset();
    }

    let from_play_id = *active_play_id;
    let to_play_id = next.play_id;
    *active_play_id = to_play_id;

    let boundary_frame = total_pushed_out_frames
        + ((act.pending.len() - act.pending_off) / ch) as u64
        + act.resampler.pending_frames();
    boundaries.push_back(TrackBoundary {
        at_out_frame: boundary_frame,
        from_play_id,
        to_play_id,
        track: next.track,
        format_badge: next.format_badge,
        sample_rate_hz: out.sample_rate,
        duration_secs: next_dur,
        prev_buf: act.buf.clone(),
    });
    act.worker.finish_and_join();
    act.worker = worker;
    act.buf = next.buf;
    act.end_reason = None;
}

/// Emits `GaplessAdvance` updates and releases previous track temp buffers once the DAC
/// finishes playing past each queued `TrackBoundary`.
pub(super) fn advance_crossed_boundaries(
    boundaries: &mut VecDeque<TrackBoundary>,
    played_out_frames: u64,
    track_base_out_frame: &mut u64,
    snapshot: &Mutex<PlaybackSnapshot>,
) {
    while let Some(front) = boundaries.front() {
        if played_out_frames >= front.at_out_frame {
            let b = boundaries.pop_front().unwrap();
            drop(b.prev_buf); // Frees previous track's temp file immediately once DAC finishes it
            *track_base_out_frame = b.at_out_frame;
            if let Ok(mut snap) = snapshot.lock() {
                snap.play_id = b.to_play_id;
                snap.current_track = Some(b.track.clone());
                snap.format_badge = b.format_badge;
                snap.sample_rate_hz = b.sample_rate_hz;
                snap.duration_secs = b.duration_secs;
                snap.position_secs = 0.0;
                snap.gapless_advances.push_back(GaplessAdvance {
                    from_play_id: b.from_play_id,
                    to_play_id: b.to_play_id,
                    track: b.track,
                });
            }
        } else {
            break;
        }
    }
}
