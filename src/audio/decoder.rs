use crate::audio::buffer::append_remixed;
use crate::crypto::{ProgressiveInner, ProgressiveReader};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

const MAX_DECODE_RETRIES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackEndReason {
    NaturalEof,
    NetworkError(String),
    DecoderError(String),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Frames(usize),
    Ended(TrackEndReason),
}

struct SymphoniaSource {
    reader: ProgressiveReader,
    byte_len: Option<u64>,
    seekable: bool,
}

impl Read for SymphoniaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Seek for SymphoniaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.reader.seek(pos)
    }
}

impl MediaSource for SymphoniaSource {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

/// Direct Symphonia decoder outputting normalized `f32` samples with full 24-bit FLAC
/// precision, gapless frame trimming, and sample-accurate seeking.
pub struct SymphoniaTrackDecoder {
    buf: Arc<ProgressiveInner>,
    reopen_hint: Option<String>,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    src_channels: usize,
    total_frames: Option<u64>,
    sample_buf: Option<SampleBuffer<f32>>,
    last_spec: Option<SignalSpec>,
    frame_cursor: usize,
    pending_end: Option<TrackEndReason>,
}

impl SymphoniaTrackDecoder {
    pub fn open(buf: Arc<ProgressiveInner>, format_hint: &str) -> Result<Self, String> {
        let mut this = Self::probe(buf, format_hint)?;
        if !this.decode_next_packet()? {
            return Err("Audio stream contains no samples".to_string());
        }
        Ok(this)
    }

    fn probe(buf: Arc<ProgressiveInner>, format_hint: &str) -> Result<Self, String> {
        let reader = ProgressiveReader::new(buf.clone());
        let upper = format_hint.to_ascii_uppercase();
        let partial = !buf.is_done();
        let source = SymphoniaSource {
            reader,
            byte_len: buf.byte_len(),
            // FLAC's binary search can read the distant tail even for a seek near zero.
            seekable: !partial || !upper.contains("FLAC"),
        };
        let mss = MediaSourceStream::new(Box::new(source), Default::default());

        let mut hint = Hint::new();
        if upper.contains("FLAC") {
            hint.with_extension("flac");
        } else {
            hint.with_extension("mp3");
        }

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &MetadataOptions::default())
            .map_err(|e| format!("Failed to recognize audio format: {e}"))?;

        let track = probed
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "No audio track found in stream".to_string())?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let total_frames = codec_params.n_frames;
        let sample_rate = codec_params.sample_rate.unwrap_or(0);
        let src_channels = codec_params.channels.map(|c| c.count()).unwrap_or(0);

        let decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Failed to create decoder: {e}"))?;

        Ok(Self {
            buf,
            reopen_hint: partial.then_some(upper),
            format: probed.format,
            decoder,
            track_id,
            sample_rate,
            src_channels,
            total_frames,
            sample_buf: None,
            last_spec: None,
            frame_cursor: 0,
            pending_end: None,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn total_duration(&self) -> Option<Duration> {
        let frames = self.total_frames?;
        if self.sample_rate == 0 {
            return None;
        }
        Duration::try_from_secs_f64(frames as f64 / f64::from(self.sample_rate)).ok()
    }

    fn classify_end_reason(&self, decoder_err: Option<String>) -> TrackEndReason {
        if self.buf.is_cancelled() {
            TrackEndReason::Cancelled
        } else if let Some(net_err) = self.buf.error() {
            TrackEndReason::NetworkError(net_err)
        } else if let Some(dec_err) = decoder_err {
            TrackEndReason::DecoderError(dec_err)
        } else if self.buf.completed_cleanly() {
            TrackEndReason::NaturalEof
        } else {
            TrackEndReason::NetworkError("Playback interrupted due to network error".into())
        }
    }

    /// Decodes up to `max_frames` into `dst_interleaved` mapped to `out_channels`,
    /// distinguishing natural EOF, network errors, decoder errors, and cancellation.
    pub fn read_frames_status(
        &mut self,
        out_channels: usize,
        dst_interleaved: &mut Vec<f32>,
        max_frames: usize,
    ) -> ReadStatus {
        if self.buf.is_cancelled() {
            return ReadStatus::Ended(TrackEndReason::Cancelled);
        }
        if let Some(reason) = self.pending_end.take() {
            return ReadStatus::Ended(reason);
        }

        let mut produced_frames = 0usize;

        while produced_frames < max_frames {
            if self.buf.is_cancelled() {
                return ReadStatus::Ended(TrackEndReason::Cancelled);
            }

            let has_buffered = self.sample_buf.as_ref().is_some_and(|sb| {
                let total_frames = sb.len() / self.src_channels.max(1);
                self.frame_cursor < total_frames
            });

            if !has_buffered && let end @ (Ok(false) | Err(_)) = self.decode_next_packet() {
                let reason = self.classify_end_reason(end.err());
                if produced_frames > 0 && reason != TrackEndReason::Cancelled {
                    self.pending_end = Some(reason);
                    return ReadStatus::Frames(produced_frames);
                }
                return ReadStatus::Ended(reason);
            }

            let Some(ref sb) = self.sample_buf else {
                break;
            };
            let src_ch = self.src_channels.max(1);
            let samples = sb.samples();
            let buf_frames = samples.len() / src_ch;
            let avail_frames = buf_frames.saturating_sub(self.frame_cursor);
            let take_frames = avail_frames.min(max_frames - produced_frames);

            let start = self.frame_cursor * src_ch;
            append_remixed(
                &samples[start..start + take_frames * src_ch],
                src_ch,
                out_channels,
                dst_interleaved,
            );

            self.frame_cursor += take_frames;
            produced_frames += take_frames;
        }

        if produced_frames > 0 {
            ReadStatus::Frames(produced_frames)
        } else {
            ReadStatus::Ended(self.classify_end_reason(None))
        }
    }

    /// Decodes up to `max_frames` into `dst_interleaved` mapped to `out_channels`.
    /// Returns number of frames appended (`0` means EOF).
    #[cfg(test)]
    pub fn read_frames_into(
        &mut self,
        out_channels: usize,
        dst_interleaved: &mut Vec<f32>,
        max_frames: usize,
    ) -> Result<usize, String> {
        match self.read_frames_status(out_channels, dst_interleaved, max_frames) {
            ReadStatus::Frames(n) => Ok(n),
            ReadStatus::Ended(TrackEndReason::NaturalEof | TrackEndReason::Cancelled) => Ok(0),
            ReadStatus::Ended(
                TrackEndReason::NetworkError(e) | TrackEndReason::DecoderError(e),
            ) => Err(e),
        }
    }

    /// Performs sample-accurate seeking and returns the resulting source frame position.
    pub fn seek(&mut self, pos: Duration) -> Result<u64, String> {
        self.pending_end = None;
        let clamped = if let Some(dur) = self.total_duration() {
            let safe_end = dur.saturating_sub(Duration::from_millis(5));
            pos.min(safe_end)
        } else {
            pos
        };

        if let Some(hint) = &self.reopen_hint {
            *self = Self::probe(self.buf.clone(), hint)?;
        }
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: Time::from(clamped.as_secs_f64()),
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| format!("Seek unavailable: {e}"))?;

        self.decoder.reset();
        self.sample_buf = None;
        self.frame_cursor = 0;

        // Refine to the exact sample inside the seeked packet.
        let mut to_skip = seeked.required_ts.saturating_sub(seeked.actual_ts) as usize;
        while self.decode_next_packet()? {
            if let Some(ref sb) = self.sample_buf {
                let ch = self.src_channels.max(1);
                let frames = sb.len() / ch;
                if to_skip < frames {
                    self.frame_cursor = to_skip;
                    return Ok(seeked.required_ts);
                }
                to_skip -= frames;
                self.frame_cursor = frames;
            }
        }

        Err(self
            .buf
            .error()
            .unwrap_or_else(|| "No data available for seeking".into()))
    }

    fn decode_next_packet(&mut self) -> Result<bool, String> {
        let mut retries = 0usize;
        loop {
            if self.buf.is_cancelled() {
                return Ok(false);
            }
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => {
                    return Err(format!("Failed to read audio packet: {e}"));
                }
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let capacity = decoded.capacity() as u64;
                    let needs_realloc = self.sample_buf.as_ref().is_none_or(|sb| {
                        sb.capacity() < decoded.capacity() || self.last_spec != Some(spec)
                    });
                    if needs_realloc {
                        self.sample_buf = Some(SampleBuffer::<f32>::new(capacity, spec));
                    }
                    self.last_spec = Some(spec);
                    if let Some(ref mut sb) = self.sample_buf {
                        sb.copy_interleaved_ref(decoded);
                    }
                    self.src_channels = spec.channels.count().max(1);
                    self.sample_rate = spec.rate.max(1);
                    self.frame_cursor = 0;
                    return Ok(true);
                }
                Err(SymphoniaError::DecodeError(_)) if retries < MAX_DECODE_RETRIES => {
                    retries += 1;
                    continue;
                }
                Err(e) => {
                    return Err(format!("Failed to decode audio packet: {e}"));
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    fn flac_crc8(data: &[u8]) -> u8 {
        let mut crc = 0u8;
        for &b in data {
            crc ^= b;
            for _ in 0..8 {
                if (crc & 0x80) != 0 {
                    crc = (crc << 1) ^ 0x07;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    fn flac_crc16(data: &[u8]) -> u16 {
        let mut crc = 0u16;
        for &b in data {
            crc ^= (b as u16) << 8;
            for _ in 0..8 {
                if (crc & 0x8000) != 0 {
                    crc = (crc << 1) ^ 0x8005;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    /// Generates a valid `frame_count`-frame 44.1 kHz 16-bit mono FLAC stream (1024 samples/frame).
    pub(crate) fn make_valid_flac_bytes_with_frames(frame_count: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"fLaC");
        out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
        out.extend_from_slice(&1024u16.to_be_bytes());
        out.extend_from_slice(&1024u16.to_be_bytes());
        out.extend_from_slice(&[0u8; 6]);
        let total_samples = (frame_count as u64) * 1024;
        let packed: u64 = (44100u64 << 44) | (15u64 << 36) | total_samples;
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&[0u8; 16]);

        for frame_num in 0..frame_count {
            let frame_start = out.len();
            let mut header = vec![0xFF, 0xF8, 0xA9, 0x08];
            // UTF-8 coded frame number (FLAC spec: 1 byte for <128, 2 bytes for <2048)
            if frame_num < 0x80 {
                header.push(frame_num as u8);
            } else {
                header.push(0xC0 | ((frame_num >> 6) as u8 & 0x1F));
                header.push(0x80 | (frame_num as u8 & 0x3F));
            }
            let crc8 = flac_crc8(&header);
            out.extend_from_slice(&header);
            out.push(crc8);
            out.extend_from_slice(&[0x00, 0x00, 0x00]);
            let crc16 = flac_crc16(&out[frame_start..]);
            out.extend_from_slice(&crc16.to_be_bytes());
        }
        out
    }

    /// Generates a valid 4-frame 44.1 kHz 16-bit mono FLAC stream (4096 samples = ~93ms).
    pub(crate) fn make_valid_flac_bytes() -> Vec<u8> {
        make_valid_flac_bytes_with_frames(4)
    }

    /// Generates a FLAC stream whose first 2 frames are valid (so `open()` succeeds)
    /// and subsequent frames have valid CRC8/CRC16 framing but invalid subframe padding,
    /// forcing `FlacDecoder::decode` to return `DecodeError` past `MAX_DECODE_RETRIES`.
    pub(crate) fn make_decoder_error_flac_bytes() -> Vec<u8> {
        let mut out = make_valid_flac_bytes_with_frames(8);
        for frame_idx in 2..8 {
            let frame_start = 42 + frame_idx * 11;
            out[frame_start + 6] = 0x80; // subframe padding bit != 0
            let crc16 = flac_crc16(&out[frame_start..frame_start + 9]);
            let crc_bytes = crc16.to_be_bytes();
            out[frame_start + 9] = crc_bytes[0];
            out[frame_start + 10] = crc_bytes[1];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{make_valid_flac_bytes, make_valid_flac_bytes_with_frames};
    use super::*;
    use crate::crypto::pump_stream;
    use std::io::Cursor;

    #[test]
    fn test_flac_decode_and_sample_accurate_seek() {
        let flac_bytes = make_valid_flac_bytes();
        let buf = ProgressiveInner::new(Some(flac_bytes.len() as u64)).unwrap();
        pump_stream(Cursor::new(flac_bytes), None, buf.clone());
        assert!(buf.completed_cleanly());

        let mut dec = SymphoniaTrackDecoder::open(buf, "FLAC").expect("FLAC open should succeed");
        assert_eq!(dec.sample_rate(), 44100);

        // Decode 1024 stereo frames (mono->stereo upmix)
        let mut out = Vec::new();
        let n = dec.read_frames_into(2, &mut out, 1024).unwrap();
        assert_eq!(n, 1024);
        assert_eq!(out.len(), 2048);

        // Sample-accurate seek to 40ms (~1764 frames)
        let frame_pos = dec
            .seek(Duration::from_millis(40))
            .expect("FLAC seek must succeed with byte_len");
        assert!((1700..=1800).contains(&frame_pos));

        out.clear();
        let after = dec.read_frames_into(2, &mut out, 1024).unwrap();
        assert!(after > 0);
    }

    #[test]
    fn partial_flac_seeks_both_ways_without_waiting_for_the_tail() {
        check_partial_seeks("FLAC", make_valid_flac_bytes_with_frames(1900), 1);
    }

    #[test]
    fn partial_mp3_seeks_both_ways_without_waiting_for_the_tail() {
        // Silent MPEG-1 Layer III frames, 128 kbps at 44.1 kHz.
        let mut frame = [0; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        check_partial_seeks("MP3_128", frame.repeat(128), 12);
    }

    fn check_partial_seeks(format: &str, full: Vec<u8>, stripes: usize) {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::thread;
        use std::time::Instant;

        struct PartialReader {
            initial: Vec<u8>,
            pos: usize,
            release: Arc<AtomicBool>,
        }
        impl Read for PartialReader {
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

        let initial_len = stripes * crate::crypto::STRIPE_SIZE;
        assert!(full.len() > initial_len + 64);
        let buf = ProgressiveInner::new(Some(full.len() as u64)).unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let buf_bg = buf.clone();
        let rel_bg = release.clone();
        let initial = full[..initial_len].to_vec();
        let h = thread::spawn(move || {
            pump_stream(
                PartialReader {
                    initial,
                    pos: 0,
                    release: rel_bg,
                },
                None,
                buf_bg,
            );
        });

        buf.wait_for_initial_bytes(initial_len as u64).unwrap();
        assert!(!buf.is_done());

        let mut dec = SymphoniaTrackDecoder::open(buf.clone(), format).unwrap();
        let t0 = Instant::now();
        for ms in [1000, 10, 0] {
            let frame = dec.seek(Duration::from_millis(ms)).unwrap();
            assert!(frame.abs_diff(ms * 44_100 / 1000) <= 1);
            assert_eq!(dec.read_frames_into(2, &mut Vec::new(), 128).unwrap(), 128);
        }
        assert!(
            t0.elapsed() < Duration::from_millis(100),
            "partial {format} seek blocked: {:?}",
            t0.elapsed()
        );

        buf.cancel();
        release.store(true, Ordering::SeqCst);
        let _ = h.join();
    }
}
