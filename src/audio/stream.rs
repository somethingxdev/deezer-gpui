use crate::crypto::ProgressiveInner;
use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

const RETRIES: usize = 2;

// Keep retries below the decoder, so they cannot change the play ID, pause state or seek.
pub(super) struct StreamReader {
    request: ureq::Request,
    body: Box<dyn Read + Send + Sync>,
    pub buffer: Arc<ProgressiveInner>,
    length: Option<u64>,
    offset: u64,
    attempts: usize,
    etag: Option<String>,
}

impl StreamReader {
    pub fn open(
        agent: &ureq::Agent,
        url: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        let request = agent.get(url).set("Accept-Encoding", "identity");
        let mut attempts = 0;
        let response = loop {
            if cancelled() {
                return Err("Cancelled".into());
            }
            match request.clone().call() {
                Ok(response) if response.status() == 200 => break response,
                Ok(_) => return Err("Unexpected audio response.".into()),
                Err(error) => {
                    let code = error.into_response().map(|r| r.status());
                    if attempts == RETRIES || !matches!(code, None | Some(408 | 500 | 502..=504)) {
                        return Err(match code {
                            Some(code) => format!("Failed to open audio stream (HTTP {code})."),
                            None => "Network error opening audio stream.".into(),
                        });
                    }
                    attempts += 1;
                    backoff(attempts);
                }
            }
        };
        let length = response
            .header("Content-Length")
            .and_then(|v| v.parse().ok());
        Ok(Self {
            request,
            buffer: ProgressiveInner::new(length)
                .map_err(|e| format!("Failed to create temporary buffer: {e}"))?,
            length,
            etag: response
                .header("ETag")
                .filter(|v| v.starts_with('"'))
                .map(str::to_owned),
            body: response.into_reader(),
            offset: 0,
            attempts,
        })
    }

    fn resume(&mut self) -> io::Result<()> {
        let Some(total) = self.length else {
            return Err(io::Error::other("Unknown stream length"));
        };
        while self.attempts < RETRIES && !self.buffer.is_cancelled() {
            self.attempts += 1;
            backoff(self.attempts);
            if self.buffer.is_cancelled() {
                break;
            }
            let mut req = self
                .request
                .clone()
                .set("Range", &format!("bytes={}-", self.offset));
            if let Some(tag) = &self.etag {
                req = req.set("If-Range", tag);
            }
            let response = match req.call() {
                Ok(response) => response,
                Err(ureq::Error::Transport(_) | ureq::Error::Status(408 | 500 | 502..=504, _)) => {
                    continue;
                }
                Err(_) => break,
            };
            let range = format!("bytes {}-{}/{total}", self.offset, total - 1);
            if response.status() != 206
                || response.header("Content-Range") != Some(&range)
                || response
                    .header("Content-Length")
                    .is_some_and(|v| v.parse::<u64>() != Ok(total - self.offset))
                || matches!((&self.etag, response.header("ETag")), (Some(old), Some(new)) if old != new)
            {
                break;
            }
            self.body = response.into_reader();
            return Ok(());
        }
        Err(io::Error::other("Audio connection interrupted"))
    }
}

fn backoff(attempt: usize) {
    std::thread::sleep(Duration::from_millis(250 * attempt as u64));
}

impl Read for StreamReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let limit = self.length.map_or(bytes.len(), |total| {
            (total - self.offset).min(bytes.len() as u64) as usize
        });
        if limit == 0 || self.buffer.is_cancelled() {
            return Ok(0);
        }
        loop {
            match self.body.read(&mut bytes[..limit]) {
                Ok(0) if self.length.is_some() => {}
                Ok(n) => {
                    self.offset += n as u64;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {}
            }
            self.resume()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    #[allow(clippy::result_large_err)]
    fn retries_transient_startup_errors_but_never_access_denials() {
        for status in [503, 403] {
            let calls = AtomicUsize::new(0);
            let agent = ureq::AgentBuilder::new()
                .middleware(move |_: ureq::Request, _: ureq::MiddlewareNext| {
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(ureq::Error::Status(
                            status,
                            ureq::Response::new(status, "Error", "")?,
                        ));
                    }
                    assert_eq!(status, 503);
                    ureq::Response::new(200, "OK", "ok")
                })
                .build();
            let reader = StreamReader::open(&agent, "https://example.invalid/test", || false);
            assert_eq!(reader.is_ok(), status == 503);
        }
    }

    #[allow(clippy::result_large_err)] // ureq fixes the error type for middleware.
    fn interrupted(reply: &'static str) -> StreamReader {
        let calls = AtomicUsize::new(0);
        let agent = ureq::AgentBuilder::new()
            .middleware(move |req: ureq::Request, _: ureq::MiddlewareNext| {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                assert!(n <= RETRIES);
                if n == 0 {
                    return Ok(
                        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"v1\"\r\n\r\nabc"
                            .parse()
                            .unwrap(),
                    );
                }
                assert_eq!(req.header("Range"), Some("bytes=3-"));
                assert_eq!(req.header("If-Range"), Some("\"v1\""));
                Ok(reply.parse().unwrap())
            })
            .build();
        StreamReader::open(&agent, "https://example.invalid/test", || false).unwrap()
    }

    #[test]
    fn resumes_after_partial_read_without_repeating_bytes() {
        let mut reader = interrupted(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef",
        );
        let mut out = Vec::new();
        reader.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"abcdef");
        assert_eq!(reader.attempts, 1);
    }

    #[test]
    fn refuses_wrong_range_and_stops_on_skip_or_retry_limit() {
        let mut reader =
            interrupted("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-5/6\r\n\r\nabcdef");
        let mut out = Vec::new();
        assert!(reader.read_to_end(&mut out).is_err());
        assert_eq!(out, b"abc");
        let mut reader = interrupted(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\n",
        );
        assert!(reader.read_to_end(&mut out).is_err());
        assert_eq!(reader.attempts, RETRIES);
        let mut reader = interrupted("unexpected request");
        reader.buffer.cancel();
        assert_eq!(reader.read_to_end(&mut out).unwrap(), 0);
        assert_eq!(reader.attempts, 0);
    }
}
