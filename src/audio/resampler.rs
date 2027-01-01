use rubato::{FftFixedInOut, Resampler};

/// Bit-perfect pass-through when `src_rate == dst_rate`, or synchronous FFT resampling via `rubato`.
pub(super) enum ResamplerPipeline {
    Bypass,
    Fft {
        resampler: Box<FftFixedInOut<f32>>,
        channels: usize,
        src_rate: u32,
        dst_rate: u32,
        chunk_frames: usize,
        planar_in: Vec<Vec<f32>>,
        planar_out: Vec<Vec<f32>>,
        filled: usize,
        delay_remaining: usize,
        total_in_frames: u64,
        total_out_frames: u64,
    },
}

impl ResamplerPipeline {
    pub(super) fn new(src_rate: u32, dst_rate: u32, channels: usize) -> Result<Self, String> {
        let ch = channels.max(1);
        if src_rate == dst_rate || src_rate == 0 || dst_rate == 0 {
            return Ok(Self::Bypass);
        }
        // Let Rubato align the FFT block to the rate ratio, including blocks larger than 1024.
        let resampler = FftFixedInOut::<f32>::new(src_rate as usize, dst_rate as usize, 512, ch)
            .map_err(|e| format!("Failed to create resampler {src_rate}->{dst_rate} Hz: {e}"))?;
        let chunk_frames = resampler.input_frames_next();
        let delay_remaining = resampler.output_delay();
        let planar_in = resampler.input_buffer_allocate(true);
        let planar_out = resampler.output_buffer_allocate(true);
        Ok(Self::Fft {
            resampler: Box::new(resampler),
            channels: ch,
            src_rate,
            dst_rate,
            chunk_frames,
            planar_in,
            planar_out,
            filled: 0,
            delay_remaining,
            total_in_frames: 0,
            total_out_frames: 0,
        })
    }

    fn emit_planar_out(
        planar_out: &[Vec<f32>],
        out_frames: usize,
        ch: usize,
        delay_remaining: &mut usize,
        max_emit: usize,
        dst: &mut Vec<f32>,
        total_out_frames: &mut u64,
    ) {
        let skip = (*delay_remaining).min(out_frames);
        *delay_remaining -= skip;
        let emit = (out_frames - skip).min(max_emit);
        if emit == 0 {
            return;
        }
        dst.reserve(emit * ch);
        for f in skip..(skip + emit) {
            for channel_buf in planar_out.iter().take(ch) {
                dst.push(channel_buf[f]);
            }
        }
        *total_out_frames += emit as u64;
    }

    pub(super) fn process_interleaved(&mut self, src: &[f32], dst: &mut Vec<f32>) {
        match self {
            Self::Bypass => dst.extend_from_slice(src),
            Self::Fft {
                resampler,
                channels,
                chunk_frames,
                planar_in,
                planar_out,
                filled,
                delay_remaining,
                total_in_frames,
                total_out_frames,
                ..
            } => {
                let ch = *channels;
                let batch_frames = src.len() / ch;
                if *total_in_frames == 0 && batch_frames > 0 {
                    // Extend the edge into the filter history instead of starting from silence.
                    for (channel, &first) in planar_in.iter_mut().zip(src) {
                        channel.fill(first);
                    }
                    if let Err(error) = resampler.process_into_buffer(planar_in, planar_out, None) {
                        tracing::error!(%error, "resampler_prime_failed");
                        return;
                    }
                }
                *total_in_frames += batch_frames as u64;
                let mut offset = 0usize;

                while offset < batch_frames {
                    let take = (batch_frames - offset).min(*chunk_frames - *filled);
                    for f in 0..take {
                        let base = (offset + f) * ch;
                        for c in 0..ch {
                            planar_in[c][*filled + f] = src[base + c];
                        }
                    }
                    *filled += take;
                    offset += take;

                    if *filled == *chunk_frames {
                        if let Ok((_, out_frames)) =
                            resampler.process_into_buffer(planar_in, planar_out, None)
                        {
                            Self::emit_planar_out(
                                planar_out,
                                out_frames,
                                ch,
                                delay_remaining,
                                usize::MAX,
                                dst,
                                total_out_frames,
                            );
                        }
                        *filled = 0;
                    }
                }
            }
        }
    }

    pub(super) fn pending_frames(&self) -> u64 {
        let Self::Fft {
            src_rate,
            dst_rate,
            total_in_frames,
            total_out_frames,
            ..
        } = self
        else {
            return 0;
        };
        let target = (*total_in_frames as f64 * *dst_rate as f64 / *src_rate as f64).round() as u64;
        target.saturating_sub(*total_out_frames)
    }

    pub(super) fn flush_tail(&mut self, dst: &mut Vec<f32>) {
        let remaining = self.pending_frames();
        if let Self::Fft {
            resampler,
            channels,
            chunk_frames,
            planar_in,
            planar_out,
            filled,
            delay_remaining,
            total_out_frames,
            ..
        } = self
        {
            let ch = *channels;
            let target_out = *total_out_frames + remaining;

            // At most one partial FFT block plus one block for the filter delay.
            for _ in 0..2 {
                if *total_out_frames >= target_out {
                    break;
                }
                let last = if *filled == 0 { *chunk_frames } else { *filled } - 1;
                for channel in planar_in.iter_mut() {
                    let value = channel[last];
                    channel[*filled..].fill(value);
                }
                *filled = 0;
                let Ok((_, out_frames)) =
                    resampler.process_into_buffer(planar_in, planar_out, None)
                else {
                    break;
                };
                let want = target_out.saturating_sub(*total_out_frames) as usize;
                Self::emit_planar_out(
                    planar_out,
                    out_frames,
                    ch,
                    delay_remaining,
                    want,
                    dst,
                    total_out_frames,
                );
            }
        }
    }

    pub(super) fn reset(&mut self) {
        if let Self::Fft {
            resampler,
            filled,
            delay_remaining,
            total_in_frames,
            total_out_frames,
            ..
        } = self
        {
            resampler.reset();
            *filled = 0;
            *delay_remaining = resampler.output_delay();
            *total_in_frames = 0;
            *total_out_frames = 0;
        }
    }
}
