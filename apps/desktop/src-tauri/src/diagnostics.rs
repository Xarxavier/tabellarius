//! Diagnostic log: `logs/tabellarius.log` in the app's local data folder
//! (`%LOCALAPPDATA%\org.tabellarius.desktop\logs`), size-capped (1 MiB, then moved to
//! `tabellarius.log.1`, so at most about 2 MiB). It stays on this PC and is never sent anywhere.
//!
//! Only `info` events of the desktop app and of the mail engine's coordinator
//! (`tabellarius_mail::engine`) are written: status and error codes, never tokens, passwords,
//! addresses, account ids, server names or mail content. Lower-level modules whose messages can
//! carry server answers or file paths are left out.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use tracing::Level;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

pub const LOG_DIR: &str = "logs";
pub const LOG_FILE: &str = "tabellarius.log";
/// Size at which the log moves to `tabellarius.log.1` (replacing the previous one).
pub const MAX_BYTES: u64 = 1024 * 1024;

/// An append-only file that rolls over to `<name>.1` once it would exceed `max_bytes`.
pub struct SizeCappedFile {
    path: PathBuf,
    file: File,
    len: u64,
    max_bytes: u64,
}

impl SizeCappedFile {
    pub fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            len,
            max_bytes,
        })
    }

    fn roll(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let mut previous = self.path.clone().into_os_string();
        previous.push(".1");
        let _ = fs::remove_file(&previous);
        fs::rename(&self.path, &previous)?;
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.len = 0;
        Ok(())
    }
}

impl Write for SizeCappedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.len > 0 && self.len + buf.len() as u64 > self.max_bytes {
            self.roll()?;
        }
        let written = self.file.write(buf)?;
        self.len += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// Marks the start of the process for the start-up timings (`since_start_ms`); first call wins.
pub fn mark_process_start() {
    PROCESS_START.get_or_init(Instant::now);
}

/// Milliseconds since [`mark_process_start`] (start-up timings in the log: durations only).
pub fn since_start_ms() -> u64 {
    PROCESS_START
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// What the diagnostic log records (see the module comment).
pub fn filter() -> Targets {
    Targets::new()
        .with_target("tabellarius_desktop", Level::INFO)
        .with_target("tabellarius_mail::engine", Level::INFO)
}

/// Starts the diagnostic log in `data_dir/logs`. A log that cannot be opened (read-only
/// profile, full disk) is skipped: the app runs without it.
pub fn init(data_dir: &Path) {
    let Ok(file) = SizeCappedFile::open(data_dir.join(LOG_DIR).join(LOG_FILE), MAX_BYTES) else {
        return;
    };
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_target(true);
    let _ = tracing_subscriber::registry()
        .with(layer)
        .with(filter())
        .try_init();
    install_panic_hook();
}

/// Logs every panic (thread and source location only) before the previous hook runs. The
/// payload is never written: it can quote the data that triggered the fault, such as mail text.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::info!("{}", panic_line(info));
        previous(info);
    }));
}

fn panic_line(info: &std::panic::PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("unnamed");
    match info.location() {
        Some(at) => format!("panic in thread {thread} at {}:{}", at.file(), at.line()),
        None => format!("panic in thread {thread} at an unknown location"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rolls_over_to_one_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_DIR).join(LOG_FILE);
        let mut log = SizeCappedFile::open(path.clone(), 16).unwrap();
        log.write_all(b"first line\n").unwrap();
        log.write_all(b"second line\n").unwrap();
        log.write_all(b"third line\n").unwrap();
        log.flush().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "third line\n");
        let previous = dir.path().join(LOG_DIR).join("tabellarius.log.1");
        assert_eq!(fs::read_to_string(previous).unwrap(), "second line\n");

        // Reopening appends and keeps counting the existing size.
        drop(log);
        let mut log = SizeCappedFile::open(path.clone(), 16).unwrap();
        log.write_all(b"fourth\n").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "fourth\n",
            "11 + 7 bytes exceed 16: rolled over"
        );
    }

    #[test]
    fn a_panic_is_logged_with_its_location_but_not_its_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_DIR).join(LOG_FILE);
        let file = SizeCappedFile::open(path.clone(), MAX_BYTES).unwrap();
        let subscriber = tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(Mutex::new(file))
                    .with_ansi(false),
            )
            .with(filter());
        install_panic_hook();
        std::thread::Builder::new()
            .name("scan".into())
            .spawn(move || {
                tracing::subscriber::with_default(subscriber, || {
                    let _ = std::panic::catch_unwind(|| panic!("private mail text"));
                });
            })
            .unwrap()
            .join()
            .unwrap();
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("panic in thread scan at "), "{log}");
        assert!(log.contains("diagnostics.rs:"), "{log}");
        assert!(!log.contains("private mail text"), "{log}");
    }

    #[test]
    fn only_the_app_and_the_engine_coordinator_are_logged() {
        let targets = filter();
        let enabled = |target: &str, level: Level| targets.would_enable(target, &level);
        assert!(enabled("tabellarius_desktop::wam", Level::INFO));
        assert!(enabled("tabellarius_mail::engine", Level::INFO));
        assert!(!enabled("tabellarius_desktop::wam", Level::DEBUG));
        assert!(!enabled("tabellarius_mail::error", Level::WARN));
        assert!(!enabled("tabellarius_mail::oauth", Level::INFO));
        assert!(!enabled("reqwest", Level::ERROR));
    }
}
