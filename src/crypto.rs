use blowfish::Blowfish;
use cipher::{BlockDecrypt, KeyInit, generic_array::GenericArray};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

pub const STRIPE_SIZE: usize = 2048;
const STREAM_BATCH_BYTES: usize = 24 * STRIPE_SIZE;
const BLOWFISH_SECRET: &[u8; 16] = b"g4el58wc0zvf9na1";
const BLOWFISH_IV: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

/// Derives the 16-byte Blowfish decryption key for a Deezer track ID.
pub fn generate_blowfish_key(track_id: &str) -> [u8; 16] {
    let digest = md5::compute(track_id.as_bytes());
    let md5_hex = format!("{:x}", digest);
    let md5_bytes = md5_hex.as_bytes();

    let mut key = [0u8; 16];
    for i in 0..16 {
        key[i] = md5_bytes[i] ^ md5_bytes[i + 16] ^ BLOWFISH_SECRET[i];
    }
    key
}

/// Decrypts a single full 2048-byte Deezer stripe in place using Blowfish-CBC without cloning S-boxes.
fn decrypt_stripe(chunk: &mut [u8], cipher: &Blowfish) {
    debug_assert_eq!(chunk.len(), STRIPE_SIZE);
    let mut prev = BLOWFISH_IV;
    for block in chunk.as_chunks_mut::<8>().0 {
        let ct = *block;
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
        for (b, p) in block.iter_mut().zip(prev) {
            *b ^= p;
        }
        prev = ct;
    }
}

fn write_all_at(file: &File, mut offset: u64, mut buf: &[u8]) -> io::Result<()> {
    while !buf.is_empty() {
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::write_at(file, buf, offset)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_write(file, buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "failed to write progressive buffer",
            ));
        }
        offset += n as u64;
        buf = &buf[n..];
    }
    Ok(())
}

fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_at(file, buf, offset);
    #[cfg(windows)]
    return std::os::windows::fs::FileExt::seek_read(file, buf, offset);
}

struct BufferState {
    pending_seek: Option<u64>,
    written: u64,
    total_len: Option<u64>,
    done: bool,
    error: Option<String>,
}

pub struct ProgressiveInner {
    file: File,
    state: Mutex<BufferState>,
    cv: Condvar,
    cancelled: AtomicBool,
    written_atomic: AtomicU64,
    total_len_atomic: AtomicU64,
    done_clean: AtomicBool,
}

impl ProgressiveInner {
    pub fn new(total_len: Option<u64>) -> io::Result<Arc<Self>> {
        let file = tempfile::tempfile()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // tempfile's Linux O_TMPFILE path uses the process umask.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Arc::new(Self {
            file,
            state: Mutex::new(BufferState {
                pending_seek: None,
                written: 0,
                total_len,
                done: false,
                error: None,
            }),
            cv: Condvar::new(),
            cancelled: AtomicBool::new(false),
            written_atomic: AtomicU64::new(0),
            total_len_atomic: AtomicU64::new(total_len.unwrap_or(0)),
            done_clean: AtomicBool::new(false),
        }))
    }

    pub fn byte_len(&self) -> Option<u64> {
        let s = self.state.lock().ok()?;
        s.total_len
    }

    pub fn is_done(&self) -> bool {
        self.state.lock().map(|s| s.done).unwrap_or(true)
    }

    // Wake a blocked decoder without cancelling the download it will read from again.
    pub fn interrupt_read(&self, seq: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending_seek = Some(seq);
        self.cv.notify_all();
    }

    pub fn resume_read(&self, seq: u64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending_seek != Some(seq) {
            return false;
        }
        state.pending_seek = None;
        true
    }

    /// True only when the stream reached EOF cleanly without cancellation, I/O error, or truncation.
    pub fn completed_cleanly(&self) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let Ok(s) = self.state.lock() else {
            return false;
        };
        s.done && s.error.is_none() && s.total_len.is_none_or(|exp| s.written == exp)
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.error.clone())
    }

    pub fn cancel(&self) {
        // Serialize cancellation with the reader's check followed by Condvar::wait_timeout.
        let _state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.cancelled.store(true, Ordering::SeqCst);
        self.cv.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn set_error(&self, msg: String) {
        if let Ok(mut s) = self.state.lock() {
            s.error = Some(msg);
            s.done = true;
            self.cv.notify_all();
        }
    }

    pub fn wait_for_initial_bytes(&self, min_bytes: u64) -> Result<(), String> {
        let mut s = self
            .state
            .lock()
            .map_err(|_| "Buffer lock poisoned".to_string())?;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while s.written < min_bytes && !s.done && s.error.is_none() && !self.is_cancelled() {
            let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return Err("Timed out waiting for audio stream to start".to_string());
            };
            let (guard, timeout) = self
                .cv
                .wait_timeout(s, rem)
                .map_err(|_| "Buffer wait poisoned".to_string())?;
            s = guard;
            if timeout.timed_out() && s.written < min_bytes && !s.done {
                return Err("Timed out waiting for audio stream to start".to_string());
            }
        }
        if self.is_cancelled() {
            return Err("Cancelled".to_string());
        }
        if let Some(ref e) = s.error {
            return Err(e.clone());
        }
        Ok(())
    }

    pub fn buffered_ratio(&self) -> f32 {
        if self.done_clean.load(Ordering::Relaxed) {
            return 1.0;
        }
        let total = self.total_len_atomic.load(Ordering::Relaxed);
        if total > 0 {
            let written = self.written_atomic.load(Ordering::Relaxed);
            (written as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Streams bytes from `src`, decrypting every 3rd full 2048-byte stripe when `track_id` is `Some`.
pub fn pump_stream(mut src: impl Read, track_id: Option<&str>, buf: Arc<ProgressiveInner>) {
    let cipher = track_id.map(|id| {
        let key = generate_blowfish_key(id);
        Blowfish::new_from_slice(&key).expect("Blowfish key (16B) is always valid")
    });
    let mut batch = vec![0u8; STREAM_BATCH_BYTES];
    let mut carry = 0usize;
    let mut write_offset = 0u64;
    let mut chunk_idx: u64 = 0;

    loop {
        if buf.is_cancelled() {
            break;
        }
        let read_n = match src.read(&mut batch[carry..]) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                buf.set_error(format!("Audio stream read error: {e}"));
                break;
            }
        };

        if read_n == 0 {
            if carry > 0 {
                if write_all_at(&buf.file, write_offset, &batch[..carry]).is_err() {
                    buf.set_error("Failed to write temporary audio buffer".to_string());
                    break;
                }
                write_offset += carry as u64;
                buf.written_atomic.store(write_offset, Ordering::Relaxed);
                if let Ok(mut s) = buf.state.lock() {
                    s.written = write_offset;
                }
            }
            if let Ok(mut s) = buf.state.lock() {
                if let Some(exp) = s.total_len
                    && s.written < exp
                {
                    s.error = Some(format!(
                        "Audio stream download interrupted ({} of {} bytes)",
                        s.written, exp
                    ));
                } else {
                    s.total_len = Some(s.written);
                    buf.total_len_atomic.store(s.written, Ordering::Relaxed);
                    buf.done_clean.store(true, Ordering::Relaxed);
                }
                s.done = true;
                buf.cv.notify_all();
            }
            break;
        }

        let filled = carry + read_n;
        let full_stripes = filled / STRIPE_SIZE;
        let flush_bytes = full_stripes * STRIPE_SIZE;
        if flush_bytes > 0 {
            if let Some(ref c) = cipher {
                for stripe in batch[..flush_bytes].as_chunks_mut::<STRIPE_SIZE>().0 {
                    // Deezer BF_CBC_STRIPE encrypts only full 2048-byte chunks at indices 0, 3, 6, ...
                    if chunk_idx.is_multiple_of(3) {
                        decrypt_stripe(stripe, c);
                    }
                    chunk_idx += 1;
                }
            } else {
                chunk_idx += full_stripes as u64;
            }
            if write_all_at(&buf.file, write_offset, &batch[..flush_bytes]).is_err() {
                buf.set_error("Failed to write temporary audio buffer".to_string());
                break;
            }
            write_offset += flush_bytes as u64;
            buf.written_atomic.store(write_offset, Ordering::Relaxed);
            if let Ok(mut s) = buf.state.lock() {
                s.written = write_offset;
                buf.cv.notify_all();
            }
            let rem = filled - flush_bytes;
            if rem > 0 {
                batch.copy_within(flush_bytes..filled, 0);
            }
            carry = rem;
        } else {
            carry = filled;
        }
    }
}

pub struct ProgressiveReader {
    inner: Arc<ProgressiveInner>,
    pos: u64,
}

impl ProgressiveReader {
    pub fn new(inner: Arc<ProgressiveInner>) -> Self {
        Self { inner, pos: 0 }
    }
}

impl Read for ProgressiveReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }

        let to_read = {
            let mut s = self
                .inner
                .state
                .lock()
                .map_err(|_| io::Error::other("buffer lock poisoned"))?;

            loop {
                if self.inner.is_cancelled() {
                    return Ok(0);
                }
                if !s.done && s.pending_seek.is_some() {
                    return Err(io::Error::other("read superseded by seek"));
                }
                if self.pos < s.written {
                    let avail = (s.written - self.pos).min(out.len() as u64) as usize;
                    break avail;
                }
                if let Some(ref err) = s.error {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, err.clone()));
                }
                if s.done {
                    return Ok(0);
                }
                let prev_written = s.written;
                let (guard, timeout) = self
                    .inner
                    .cv
                    .wait_timeout(s, Duration::from_secs(15))
                    .map_err(|_| io::Error::other("buffer wait poisoned"))?;
                s = guard;
                if timeout.timed_out() && s.written == prev_written && !s.done {
                    let msg = "Audio stream download timed out".to_string();
                    s.error = Some(msg.clone());
                    s.done = true;
                    return Err(io::Error::new(io::ErrorKind::TimedOut, msg));
                }
            }
        };

        let n = read_at(&self.inner.file, self.pos, &mut out[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ProgressiveReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let mut s = self
            .inner
            .state
            .lock()
            .map_err(|_| io::Error::other("buffer lock poisoned"))?;

        let new_pos: i64 = match style {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let len = if let Some(total) = s.total_len {
                    total
                } else {
                    while !s.done && !self.inner.is_cancelled() && s.pending_seek.is_none() {
                        s = self
                            .inner
                            .cv
                            .wait(s)
                            .map_err(|_| io::Error::other("buffer wait poisoned"))?;
                    }
                    s.written
                };
                len as i64 + delta
            }
        };

        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative position",
            ));
        }

        self.pos = new_pos as u64;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::Encryptor;
    use cipher::{BlockEncryptMut, KeyIvInit, block_padding::NoPadding};
    use std::io::Cursor;

    type BlowfishCbcEnc = Encryptor<Blowfish>;

    #[test]
    fn test_generate_blowfish_key_deterministic() {
        let k1 = generate_blowfish_key("3135556");
        let k2 = generate_blowfish_key("3135556");
        assert_eq!(k1, k2);
        assert_ne!(k1, generate_blowfish_key("3135557"));
    }

    #[test]
    fn test_decrypt_stream_multi_stripe_and_partial_tail_and_cleanup() {
        let total = 4 * STRIPE_SIZE + 100;
        let original: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let track_id = "123456789";
        let key = generate_blowfish_key(track_id);

        let mut encrypted = original.clone();
        for stripe_idx in [0usize, 3] {
            let start = stripe_idx * STRIPE_SIZE;
            let enc = BlowfishCbcEnc::new_from_slices(&key, &BLOWFISH_IV).unwrap();
            enc.encrypt_padded_mut::<NoPadding>(
                &mut encrypted[start..start + STRIPE_SIZE],
                STRIPE_SIZE,
            )
            .unwrap();
            assert_ne!(
                &encrypted[start..start + STRIPE_SIZE],
                &original[start..start + STRIPE_SIZE]
            );
        }

        let weak;
        {
            let buf = ProgressiveInner::new(Some(total as u64)).unwrap();
            weak = Arc::downgrade(&buf);
            pump_stream(Cursor::new(encrypted), Some(track_id), buf.clone());
            assert!(buf.completed_cleanly());
            assert_eq!(buf.byte_len(), Some(total as u64));

            let mut reader = ProgressiveReader::new(buf);
            let mut recovered = Vec::new();
            reader.read_to_end(&mut recovered).unwrap();
            assert_eq!(recovered, original);
        }
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn test_progressive_reader_seek() {
        let payload: Vec<u8> = (0u8..=255).cycle().take(5000).collect();
        let buf = ProgressiveInner::new(Some(5000)).unwrap();
        pump_stream(Cursor::new(payload.clone()), None, buf.clone());

        let mut reader = ProgressiveReader::new(buf);
        assert_eq!(reader.seek(SeekFrom::Start(1000)).unwrap(), 1000);
        let mut slice = [0u8; 16];
        reader.read_exact(&mut slice).unwrap();
        assert_eq!(&slice, &payload[1000..1016]);

        assert_eq!(reader.seek(SeekFrom::Current(-16)).unwrap(), 1000);
        reader.read_exact(&mut slice).unwrap();
        assert_eq!(&slice, &payload[1000..1016]);

        assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), 4990);
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, &payload[4990..]);
    }

    #[test]
    fn test_truncated_stream_not_clean_eof() {
        let partial = vec![7u8; 1000];
        let buf = ProgressiveInner::new(Some(5000)).unwrap();
        pump_stream(Cursor::new(partial), None, buf.clone());

        assert!(buf.is_done());
        assert!(!buf.completed_cleanly());
        assert!(buf.error().is_some());

        let mut reader = ProgressiveReader::new(buf);
        let mut out = Vec::new();
        let err = reader.read_to_end(&mut out).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn private_buffer_readers_have_independent_positions() {
        let buf = ProgressiveInner::new(Some(3)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = buf.file.metadata().unwrap();
            assert_eq!(meta.nlink(), 0);
            assert_eq!(meta.mode() & 0o077, 0);
        }
        pump_stream(Cursor::new(b"abc"), None, buf.clone());
        let mut first = ProgressiveReader::new(buf.clone());
        first.seek(SeekFrom::Start(2)).unwrap();
        let mut byte = [0];
        let other = ProgressiveInner::new(Some(1)).unwrap();
        pump_stream(Cursor::new(b"x"), None, other.clone());
        ProgressiveReader::new(other).read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
        first.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"c");
        ProgressiveReader::new(buf).read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"a");
    }
}
