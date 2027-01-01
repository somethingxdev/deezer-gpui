use crate::audio::resampler::ResamplerPipeline;
use ringbuf::HeapProd;
use ringbuf::traits::{Observer, Producer};
use std::collections::VecDeque;

/// Rolling copy of output-rate PCM frames pushed into the lock-free ring buffer
/// that have not yet been consumed by the hardware audio callback.
#[derive(Default)]
pub(super) struct UnplayedHistory {
    samples: VecDeque<f32>,
    start_out_frame: u64,
}

impl UnplayedHistory {
    pub(super) fn reset(&mut self, start_out_frame: u64) {
        self.samples.clear();
        self.start_out_frame = start_out_frame;
    }

    pub(super) fn trim_to(&mut self, played_out_frames: u64, ch: usize) {
        let ch = ch.max(1);
        let drop_frames = played_out_frames.saturating_sub(self.start_out_frame) as usize;
        let drop_samples = (drop_frames * ch).min(self.samples.len());
        if drop_samples > 0 {
            self.samples.drain(..drop_samples);
            self.start_out_frame += (drop_samples / ch) as u64;
        }
    }

    pub(super) fn drain_all(&mut self) -> Vec<f32> {
        self.samples.drain(..).collect()
    }

    pub(super) fn push_pending(
        &mut self,
        pending: &mut Vec<f32>,
        pending_off: &mut usize,
        producer: &mut HeapProd<f32>,
        ch: usize,
        total_pushed_out_frames: &mut u64,
    ) {
        if *pending_off < pending.len() {
            let vacant = (producer.vacant_len() / ch) * ch;
            if vacant > 0 {
                let rem = pending.len() - *pending_off;
                let n = (rem.min(vacant) / ch) * ch;
                if n > 0 {
                    let slice = &pending[*pending_off..*pending_off + n];
                    let pushed = producer.push_slice(slice);
                    self.samples.extend(&slice[..pushed]);
                    *pending_off += pushed;
                    *total_pushed_out_frames += (pushed / ch) as u64;
                }
            }
            if *pending_off >= pending.len() {
                pending.clear();
                *pending_off = 0;
            }
        }
    }
}

pub(super) fn append_remixed(src: &[f32], src_ch: usize, dst_ch: usize, out: &mut Vec<f32>) {
    if src_ch == dst_ch {
        out.extend_from_slice(src);
        return;
    }
    out.reserve(src.len() / src_ch * dst_ch);
    for frame in src.chunks_exact(src_ch) {
        let left = frame[0];
        let right = frame.get(1).copied().unwrap_or(left);
        if dst_ch == 1 {
            out.push((left + right) * 0.5);
        } else {
            // Music goes to the front pair; never mirror it to the centre or LFE.
            out.extend_from_slice(&[left, right]);
            out.resize(out.len() + dst_ch - 2, 0.0);
        }
    }
}

pub(super) fn convert_unplayed_pcm(
    samples: Vec<f32>,
    src_rate: u32,
    src_ch: usize,
    dst_rate: u32,
    dst_ch: usize,
) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    let input = if src_ch != dst_ch {
        let mut remixed = Vec::new();
        append_remixed(&samples, src_ch, dst_ch, &mut remixed);
        remixed
    } else {
        samples
    };
    if src_rate == dst_rate {
        return input;
    }
    match ResamplerPipeline::new(src_rate, dst_rate, dst_ch) {
        Ok(mut r) => {
            let mut out = Vec::new();
            r.process_interleaved(&input, &mut out);
            r.flush_tail(&mut out);
            out
        }
        Err(_) => input,
    }
}
