use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};
use tracing_subscriber::{Layer, filter::Targets, layer::SubscriberExt};

const LIMIT: u64 = 1024 * 1024;

struct LogFile {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
}

impl LogFile {
    fn open(path: PathBuf) -> io::Result<Self> {
        let file = File::options().create(true).append(true).open(&path)?;
        let bytes = file.metadata()?.len();
        Ok(Self {
            path,
            file: Some(file),
            bytes,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        // Close the active handle before renaming so Windows does not reject rotation.
        self.file = None;
        if fs::rename(&self.path, self.path.with_extension("previous.log")).is_ok() {
            *self = Self::open(self.path.clone())?;
            return Ok(());
        }
        // If another instance holds previous.log, truncate the active log instead of dropping all logs.
        let file = File::options()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.file = Some(file);
        self.bytes = 0;
        Ok(())
    }
}

impl Write for LogFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.bytes + line.len() as u64 > LIMIT {
            self.rotate()?;
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file closed"))?;
        let written = file.write(line)?;
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

pub fn start() -> anyhow::Result<WorkerGuard> {
    let dir = dirs::data_local_dir()
        .ok_or_else(|| anyhow::anyhow!("no local data directory"))?
        .join("deezer-gpui")
        .join("logs");
    fs::create_dir_all(&dir)?;
    let (writer, guard) = NonBlockingBuilder::default()
        .buffered_lines_limit(256)
        .finish(LogFile::open(dir.join("player.log"))?);
    tracing::subscriber::set_global_default(subscriber(writer))?;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "startup");
    Ok(guard)
}

fn subscriber(writer: NonBlocking) -> impl tracing::Subscriber + Send + Sync {
    // Never collect third-party HTTP/WebView events: they may contain credentials.
    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer)
        .with_filter(Targets::new().with_target("reezer", tracing::Level::INFO));
    tracing_subscriber::registry().with(layer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_only_application_events_and_flushes_on_exit() {
        let path = std::env::temp_dir().join(format!("deezer-events-{}.log", std::process::id()));
        let (writer, guard) = tracing_appender::non_blocking(LogFile::open(path.clone()).unwrap());
        tracing::subscriber::with_default(subscriber(writer), || {
            tracing::info!(play_id = 7, "decoder_ready");
            tracing::warn!(target: "ureq", "private_url");
        });
        drop(guard);
        let log = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert!(log.contains("decoder_ready") && log.contains("play_id=7"));
        assert!(!log.contains("private_url"));
    }

    #[test]
    fn rotation_keeps_only_the_previous_log() {
        let dir = std::env::temp_dir().join(format!("deezer-log-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("player.log");
        let mut log = LogFile::open(path.clone()).unwrap();
        for byte in [1, 2] {
            log.write_all(&vec![byte; LIMIT as usize]).unwrap();
        }
        log.write_all(b"new").unwrap();
        drop(log);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(
            fs::read(path.with_extension("previous.log")).unwrap(),
            vec![2; LIMIT as usize]
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
