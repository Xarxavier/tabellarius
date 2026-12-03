//! Installing a verified build over the running app, the way `/install.ps1` does: the files of
//! the zip go into `%LOCALAPPDATA%\Programs\Tabellarius` (same folder, so the Start menu shortcut,
//! the Settings > Apps entry and the single-file Defender exclusion keep pointing at the same
//! `Tabellarius.exe`).
//!
//! Crash safety (see "Desktop updates" in docs/ARCHITECTURE.md):
//!
//! 1. **Stage**: every file of the zip is written next to its target as `<name>.<tag>.new`
//!    (same folder, so the later renames are metadata operations on one volume) and flushed to
//!    disk; nothing installed is touched yet. Free space is checked first.
//! 2. **Journal**: `update.pending` (flushed) lists every file, whether it replaces an existing
//!    one, and the versions, *before* the first rename.
//! 3. **Swap**: renames only, `Tabellarius.exe` last: `<name>` → `<name>.<tag>.old`, then
//!    `<name>.<tag>.new` → `<name>`. Windows allows renaming a running executable.
//! 4. **Commit or roll back**: once the new version confirmed it started, the journal is marked
//!    committed and removed; otherwise every file is put back from its `.old` copy.
//!
//! Any start that finds a journal (power loss, crash, killed process) finishes the job
//! deterministically: a committed journal, or one found by the new version itself (the swap
//! finished), rolls forward; any other rolls back. A journal naming anything outside the
//! install folder is dropped without touching a file. Only files named
//! `<name>.<32 hex>.old` / `.new` are ever removed, never other `*.old` files.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::error::{UpdateError, codes};

pub const APP_NAME: &str = "Tabellarius";
pub const EXE_NAME: &str = "Tabellarius.exe";
/// The swap journal, in the install folder.
pub const JOURNAL: &str = "update.pending";
const JOURNAL_TMP: &str = "update.pending.tmp";
/// Held (exclusive lock) by the process that is updating; start-up recovery skips while it is.
pub const UPDATE_LOCK: &str = "update.lock";
const OLD: &str = "old";
const NEW: &str = "new";
/// Unpacked size limit (the build is a few tens of MB).
pub const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
/// Free space kept on top of what the staged files need.
pub const FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// Waits between attempts of a rename that failed (sharing violations from a process that has
/// just exited or an antivirus scan): 5 attempts over about 1.5 s.
const RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
];
/// Folder depth searched for leftovers (the build has files at most one folder down).
const SWEEP_DEPTH: u8 = 3;

/// `%LOCALAPPDATA%\Programs\Tabellarius`, where `/install.ps1` installs.
pub fn install_dir(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join(APP_NAME)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => {
            if cfg!(windows) {
                a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
            } else {
                a == b
            }
        }
        _ => false,
    }
}

/// Whether `exe` is the copy `/install.ps1` installed (only that copy updates itself; a portable
/// copy elsewhere, a developer build or the Store package does not).
pub fn is_installed_copy(exe: &Path, install_dir: &Path) -> bool {
    exe.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(EXE_NAME))
        && exe.parent().is_some_and(|dir| same_path(dir, install_dir))
}

fn bad_package(message: &str) -> UpdateError {
    UpdateError::new(codes::BAD_PACKAGE, message)
}

// I/O errors are deliberately dropped from what is returned and logged: their text carries
// paths with the user's account name (privacy rule: logs hold codes only).
fn install_failed(_: io::Error) -> UpdateError {
    UpdateError::new(
        codes::INSTALL_FAILED,
        "The new version could not be put in place; the installed version was kept",
    )
}

fn rollback_failed() -> UpdateError {
    UpdateError::new(
        codes::ROLLBACK_FAILED,
        "The update was interrupted and could not be undone; run the installer again",
    )
}

/// File system operations the swap goes through, so tests can make them fail or "crash".
pub trait FsOps: Send + Sync {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    /// One attempt, no retry, back only once it is on disk: puts the new executable in place
    /// right after the installed one was set aside.
    fn rename_now(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.rename(from, to)
    }
    fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The real file system.
pub struct RealFs;
impl FsOps for RealFs {
    fn rename_now(&self, from: &Path, to: &Path) -> io::Result<()> {
        super::platform::rename_write_through(from, to)
    }
}

/// Retries `op` with backoff ([`RETRY_DELAYS`]); a missing file is not retried.
fn with_retry(fs: &dyn FsOps, mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut delays = RETRY_DELAYS.iter();
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(error),
            Err(error) => match delays.next() {
                Some(delay) => fs.pause(*delay),
                None => return Err(error),
            },
        }
    }
}

fn rename_retrying(fs: &dyn FsOps, from: &Path, to: &Path) -> io::Result<()> {
    with_retry(fs, || fs.rename(from, to))
}

/// Flushes a folder's entries (renames, new files) where the platform allows it; best effort.
fn sync_dir(dir: &Path) {
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
    };
    #[cfg(not(windows))]
    let opened = File::open(dir);
    if let Ok(handle) = opened {
        let _ = handle.sync_all();
    }
}

/// A fresh random tag (32 lowercase hex digits) naming one update's `.new`/`.old` files.
pub fn new_tag() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn is_tag(text: &str) -> bool {
    text.len() == 32 && text.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn tagged(target: &Path, tag: &str, kind: &str) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(format!(".{tag}.{kind}"));
    PathBuf::from(name)
}

/// Whether a file name is `<name>.<32 hex>.old` or `.new` (only these are ever cleaned up).
pub fn is_tagged_leftover(file_name: &str) -> bool {
    let Some((rest, kind)) = file_name.rsplit_once('.') else {
        return false;
    };
    let Some((name, tag)) = rest.rsplit_once('.') else {
        return false;
    };
    (kind == OLD || kind == NEW) && !name.is_empty() && is_tag(tag)
}

/// One update's plan, persisted before the first rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub tag: String,
    pub from: String,
    pub to: String,
    pub state: JournalState,
    /// In swap order (`Tabellarius.exe` last).
    pub files: Vec<JournalFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JournalState {
    /// Renames may be under way.
    Swapping,
    /// Every new file is in place; the new version has not confirmed it started.
    Swapped,
    /// The new version started: keep it.
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalFile {
    /// Relative path, `/`-separated (validated when the zip was unpacked).
    pub path: String,
    /// A file of that name existed (it is kept as `.old` until the commit).
    pub replaced: bool,
}

impl JournalFile {
    fn target(&self, install_dir: &Path) -> PathBuf {
        self.path
            .split('/')
            .fold(install_dir.to_path_buf(), |p, part| p.join(part))
    }
}

/// Writes the journal: temp file, flush, rename over, flush the folder.
pub fn write_journal(install_dir: &Path, journal: &Journal, fs: &dyn FsOps) -> io::Result<()> {
    let tmp = install_dir.join(JOURNAL_TMP);
    {
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(journal).map_err(io::Error::other)?)?;
        file.sync_all()?;
    }
    rename_retrying(fs, &tmp, &install_dir.join(JOURNAL))?;
    sync_dir(install_dir);
    Ok(())
}

/// The journal, if any. An unreadable journal reads as `Err` (recovery leaves it alone).
pub fn read_journal(install_dir: &Path) -> io::Result<Option<Journal>> {
    match fs::read(install_dir.join(JOURNAL)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether every path the journal names stays inside the install folder: the journal is
/// user-writable, so it is checked again before any rename (the tag is part of the names
/// too). A path's existing parent folder must resolve under the install folder as well
/// (no junction out of it).
fn journal_is_safe(journal: &Journal, install_dir: &Path) -> bool {
    if !is_tag(&journal.tag) {
        return false;
    }
    let Ok(root) = install_dir.canonicalize() else {
        return false;
    };
    journal.files.iter().all(|file| {
        safe_entry_name(&file.path).as_deref() == Some(file.path.as_str())
            && file
                .target(install_dir)
                .parent()
                .is_some_and(|parent| match parent.canonicalize() {
                    Ok(parent) => parent.starts_with(&root),
                    Err(error) => error.kind() == io::ErrorKind::NotFound,
                })
    })
}

fn remove_journal(install_dir: &Path) -> io::Result<()> {
    match fs::remove_file(install_dir.join(JOURNAL)) {
        Ok(()) => {
            sync_dir(install_dir);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Windows device names, refused as any path component (with or without an extension).
fn is_reserved_windows_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Validates one archive entry name: relative, plain components only, nothing Windows would
/// reinterpret (device names, trailing dots or spaces, reserved characters) and nothing that
/// collides with the updater's own files.
fn safe_entry_name(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.starts_with(['/', '\\']) || raw.contains(':') {
        return None;
    }
    let parts: Vec<&str> = raw.split(['/', '\\']).collect();
    for part in &parts {
        if part.is_empty()
            || *part == "."
            || *part == ".."
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || "<>\"|?*".contains(c))
            || is_reserved_windows_name(part)
        {
            return None;
        }
    }
    let name = parts.join("/");
    let lower = name.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or_default();
    if lower.ends_with(".old")
        || lower.ends_with(".new")
        || [JOURNAL, JOURNAL_TMP, UPDATE_LOCK].contains(&lower.as_str())
        || file.is_empty()
    {
        return None;
    }
    Some(name)
}

/// What [`stage`] put next to the installed files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub tag: String,
    /// `(relative path, size)`, `/`-separated.
    pub files: Vec<(String, u64)>,
}

impl Staged {
    fn new_path(&self, install_dir: &Path, rel: &str) -> PathBuf {
        tagged(&file_target(install_dir, rel), &self.tag, NEW)
    }

    /// Removes the staged files (a failed or abandoned update).
    pub fn discard(&self, install_dir: &Path) {
        for (rel, _) in &self.files {
            let _ = fs::remove_file(self.new_path(install_dir, rel));
        }
    }
}

fn file_target(install_dir: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(install_dir.to_path_buf(), |p, part| p.join(part))
}

/// Unpacks `zip` next to the installed files as `<name>.<tag>.new`, flushed to disk, and
/// verifies them. Only plain files with safe relative names; the archive must contain
/// `Tabellarius.exe` at its root; at most [`MAX_UNPACKED_BYTES`]; refused without room for the
/// unpacked files plus [`FREE_SPACE_MARGIN`] (`free_bytes` returns `None` when unknown).
pub fn stage(
    zip: &Path,
    install_dir: &Path,
    free_bytes: &dyn Fn(&Path) -> Option<u64>,
) -> Result<Staged, UpdateError> {
    let file = File::open(zip).map_err(install_failed)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| bad_package("The download is not a zip archive"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(bad_package("The archive has too many entries"));
    }
    // First pass: names and declared sizes, before anything is written.
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut declared = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|_| bad_package("The archive could not be read"))?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() || !entry.is_file() {
            return Err(bad_package("The archive contains a link"));
        }
        let raw = entry
            .name()
            .map_err(|_| bad_package("The archive contains an unreadable name"))?;
        let name = safe_entry_name(&raw)
            .ok_or_else(|| bad_package("The archive contains an unsafe path"))?;
        // Windows names are case-insensitive: two entries for one file are refused.
        if !seen.insert(name.to_lowercase()) {
            return Err(bad_package("The archive contains a file twice"));
        }
        declared = declared.saturating_add(entry.size());
        entries.push((index, name, entry.size()));
    }
    if !entries.iter().any(|(_, name, _)| name == EXE_NAME) {
        return Err(bad_package("The archive does not contain Tabellarius.exe"));
    }
    if declared > MAX_UNPACKED_BYTES {
        return Err(bad_package("The archive unpacks to more than allowed"));
    }
    if free_bytes(install_dir).is_some_and(|free| free < declared + FREE_SPACE_MARGIN) {
        return Err(UpdateError::new(
            codes::NO_SPACE,
            "There is not enough free disk space for the update",
        ));
    }
    let staged = Staged {
        tag: new_tag(),
        files: entries
            .iter()
            .map(|(_, name, size)| (name.clone(), *size))
            .collect(),
    };
    let result = (|| {
        for (index, name, size) in &entries {
            let mut entry = archive
                .by_index(*index)
                .map_err(|_| bad_package("The archive could not be read"))?;
            let target = staged.new_path(install_dir, name);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir).map_err(install_failed)?;
            }
            let mut writer = File::create(&target).map_err(install_failed)?;
            // The zip reader checks each entry's CRC-32 when it reaches the end.
            let written = io::copy(&mut io::Read::take(&mut entry, size + 1), &mut writer)
                .map_err(|_| bad_package("The archive could not be unpacked"))?;
            if written != *size {
                return Err(bad_package("The archive could not be unpacked"));
            }
            writer.sync_all().map_err(install_failed)?;
        }
        sync_dir(install_dir);
        // Verification: every staged file is still there, whole (an antivirus may remove one).
        for (rel, size) in &staged.files {
            let len = fs::metadata(staged.new_path(install_dir, rel))
                .map_err(install_failed)?
                .len();
            if len != *size {
                return Err(bad_package("A staged file changed before it was installed"));
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(staged),
        Err(error) => {
            staged.discard(install_dir);
            Err(error)
        }
    }
}

/// Swaps the staged files in (journal first, renames only, executable last). On failure every
/// file is put back (`tabUpdateInstallFailed`); if even that fails the journal is kept for the
/// next start and the error is `tabUpdateRollbackFailed`.
pub fn swap(
    install_dir: &Path,
    staged: &Staged,
    from: &str,
    to: &str,
    fs: &dyn FsOps,
) -> Result<Journal, UpdateError> {
    let mut files: Vec<JournalFile> = staged
        .files
        .iter()
        .map(|(rel, _)| JournalFile {
            path: rel.clone(),
            replaced: file_target(install_dir, rel).exists(),
        })
        .collect();
    // The executable last: until then the installed version is still launchable as it was.
    files.sort_by_key(|f| f.path == EXE_NAME);
    let mut journal = Journal {
        tag: staged.tag.clone(),
        from: from.to_owned(),
        to: to.to_owned(),
        state: JournalState::Swapping,
        files,
    };
    if let Err(error) = write_journal(install_dir, &journal, fs) {
        staged.discard(install_dir);
        let _ = fs::remove_file(install_dir.join(JOURNAL_TMP));
        return Err(install_failed(error));
    }
    let renamed = journal.files.iter().try_for_each(|file| {
        let target = file.target(install_dir);
        let new = tagged(&target, &journal.tag, NEW);
        if file.path == EXE_NAME && file.replaced {
            // No retries between the two renames: they would widen the moment without an
            // executable. Every retry happens on setting the installed one aside; the new one
            // follows at once in one write-through move (if that fails the old one is put
            // back). What remains is the time between two metadata operations: a power loss
            // exactly there leaves no `Tabellarius.exe` until the installer runs again.
            rename_retrying(fs, &target, &tagged(&target, &journal.tag, OLD))?;
            return fs.rename_now(&new, &target);
        }
        if file.replaced {
            rename_retrying(fs, &target, &tagged(&target, &journal.tag, OLD))?;
        }
        rename_retrying(fs, &new, &target)
    });
    let completed = renamed.and_then(|()| {
        journal.state = JournalState::Swapped;
        write_journal(install_dir, &journal, fs)
    });
    match completed {
        Ok(()) => Ok(journal),
        Err(error) => {
            roll_back(install_dir, fs)?;
            Err(install_failed(error))
        }
    }
}

/// The new version confirmed it started: mark the journal committed, remove it and the
/// replaced files that are no longer in use.
pub fn commit(install_dir: &Path, fs: &dyn FsOps) -> Result<(), UpdateError> {
    let Ok(Some(mut journal)) = read_journal(install_dir) else {
        return Ok(());
    };
    journal.state = JournalState::Committed;
    write_journal(install_dir, &journal, fs).map_err(install_failed)?;
    remove_journal(install_dir).map_err(install_failed)?;
    sweep(install_dir);
    Ok(())
}

/// Puts every file back as it was before the swap, from any point of it (also after a crash):
/// per file, `target`/`.new` are set aside and `.old` renamed back. Then the journal and the
/// leftovers are removed. Renames are retried with backoff; if one still fails the journal is
/// kept and the error is `tabUpdateRollbackFailed`.
pub fn roll_back(install_dir: &Path, fs: &dyn FsOps) -> Result<(), UpdateError> {
    let journal = match read_journal(install_dir) {
        Ok(Some(journal)) => journal,
        Ok(None) => return Ok(()),
        Err(_) => return Err(rollback_failed()),
    };
    if !journal_is_safe(&journal, install_dir) {
        // Not a journal this updater wrote (tampered or corrupt): rename nothing, drop it.
        let _ = remove_journal(install_dir);
        return Err(rollback_failed());
    }
    for file in journal.files.iter().rev() {
        let target = file.target(install_dir);
        let old = tagged(&target, &journal.tag, OLD);
        let new = tagged(&target, &journal.tag, NEW);
        let restored = (|| {
            if file.replaced {
                if !old.exists() {
                    // Not renamed yet: the installed file is still in place.
                    return Ok(());
                }
                if target.exists() {
                    // The new file is in place: set it aside (renaming works even while the
                    // new executable is still being released by a killed process).
                    rename_retrying(fs, &target, &new)?;
                }
                rename_retrying(fs, &old, &target)
            } else if target.exists() && !new.exists() {
                rename_retrying(fs, &target, &new)
            } else {
                Ok(())
            }
        })();
        if restored.is_err() {
            return Err(rollback_failed());
        }
    }
    remove_journal(install_dir).map_err(|_| rollback_failed())?;
    sweep(install_dir);
    Ok(())
}

/// What [`recover`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// No journal: only leftovers were cleaned up.
    Clean,
    /// Another process is updating, or this is the new version of the update in progress.
    Skipped,
    RolledBack,
    RolledForward,
    Failed(UpdateError),
}

/// The exclusive lock of the process that is updating (released when dropped or on exit).
pub struct UpdateLock(#[allow(dead_code)] File);

pub fn try_update_lock(install_dir: &Path) -> Option<UpdateLock> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(install_dir.join(UPDATE_LOCK))
        .ok()?;
    file.try_lock().ok().map(|()| UpdateLock(file))
}

/// On every start: finishes an interrupted update (a committed journal rolls forward, any other
/// rolls back), then removes leftovers. `own_tag` is the update this process was started by
/// (its previous version is waiting for its confirmation and owns the journal).
/// `running_version` is this process's version: when it is the journal's new version (and not
/// also the old one), the new executable is already running (it is swapped in last), so the
/// update rolls forward instead: undoing it would leave the old version with a store the new
/// one may already have upgraded. Called before the mail store is opened.
pub fn recover(
    install_dir: &Path,
    own_tag: Option<&str>,
    running_version: &str,
    fs: &dyn FsOps,
) -> Recovery {
    let Some(_lock) = try_update_lock(install_dir) else {
        return Recovery::Skipped;
    };
    let journal = match read_journal(install_dir) {
        Ok(journal) => journal,
        Err(_) => return Recovery::Failed(rollback_failed()),
    };
    let Some(journal) = journal else {
        sweep(install_dir);
        return Recovery::Clean;
    };
    if own_tag == Some(journal.tag.as_str()) {
        return Recovery::Skipped;
    }
    let new_is_running = running_version == journal.to && journal.to != journal.from;
    if journal.state == JournalState::Committed || new_is_running {
        return match remove_journal(install_dir) {
            Ok(()) => {
                sweep(install_dir);
                Recovery::RolledForward
            }
            Err(_) => Recovery::Failed(rollback_failed()),
        };
    }
    match roll_back(install_dir, fs) {
        Ok(()) => Recovery::RolledBack,
        Err(error) => Recovery::Failed(error),
    }
}

/// Removes `<name>.<tag>.old`/`.new` leftovers and a stray journal temp file, unless a journal
/// still needs them. Returns how many could not be removed yet (still in use).
pub fn sweep(install_dir: &Path) -> usize {
    fn walk(dir: &Path, depth: u8, left: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth > 0 {
                walk(&path, depth - 1, left);
            } else if kind.is_file()
                && entry.file_name().to_str().is_some_and(is_tagged_leftover)
                && fs::remove_file(&path).is_err()
            {
                *left += 1;
            }
        }
    }
    if install_dir.join(JOURNAL).exists() {
        return 0;
    }
    let _ = fs::remove_file(install_dir.join(JOURNAL_TMP));
    let mut left = 0;
    walk(install_dir, SWEEP_DEPTH, &mut left);
    left
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use zip::write::SimpleFileOptions;

    use super::*;

    pub fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap();
    }

    const UNKNOWN_SPACE: &dyn Fn(&Path) -> Option<u64> = &|_| None;

    /// Renames that "crash" (panic, so no in-process undo runs) after `crash_after` successful
    /// ones, or always fail for paths containing `locked`; pauses are only counted.
    #[derive(Default)]
    pub struct FaultyFs {
        crash_after: Option<usize>,
        locked: Mutex<Option<String>>,
        renames: AtomicUsize,
        pub attempts_on_locked: AtomicUsize,
        pub pauses: AtomicUsize,
    }

    impl FaultyFs {
        fn crashing_after(n: usize) -> Self {
            Self {
                crash_after: Some(n),
                ..Default::default()
            }
        }
        fn locking(part: &str) -> Self {
            let fs = Self::default();
            *fs.locked.lock().unwrap() = Some(part.to_owned());
            fs
        }
        fn unlock(&self) {
            *self.locked.lock().unwrap() = None;
        }
    }

    impl FsOps for FaultyFs {
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            if let Some(part) = self.locked.lock().unwrap().as_deref()
                && (from.to_string_lossy().contains(part) || to.to_string_lossy().contains(part))
            {
                self.attempts_on_locked.fetch_add(1, Ordering::SeqCst);
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"));
            }
            if self
                .crash_after
                .is_some_and(|n| self.renames.load(Ordering::SeqCst) >= n)
            {
                panic!("simulated crash");
            }
            fs::rename(from, to)?;
            self.renames.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn pause(&self, _: Duration) {
            self.pauses.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Install {
        _dir: tempfile::TempDir,
        root: PathBuf,
        install: PathBuf,
        zip: PathBuf,
    }

    const OLD_SET: [(&str, &[u8]); 2] = [(EXE_NAME, b"old exe"), ("LICENSE.txt", b"old license")];
    const NEW_SET: [(&str, &[u8]); 3] = [
        (EXE_NAME, b"new exe"),
        ("LICENSE.txt", b"new license"),
        ("README.txt", b"new readme"),
    ];

    /// An installed 0.3.0 (exe + license + an unrelated `notes.old` and `uninstall.ps1`) and
    /// the zip of 0.4.0 (exe + license + a new readme).
    fn installed() -> Install {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let install = root.join("Programs").join(APP_NAME);
        fs::create_dir_all(&install).unwrap();
        for (name, body) in OLD_SET {
            fs::write(install.join(name), body).unwrap();
        }
        fs::write(install.join("uninstall.ps1"), b"kept").unwrap();
        fs::write(install.join("notes.old"), b"the user's own file").unwrap();
        let zip = root.join("build.zip");
        make_zip(&zip, &NEW_SET);
        Install {
            _dir: dir,
            root,
            install,
            zip,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != UPDATE_LOCK)
            .collect();
        names.sort();
        names
    }

    fn assert_old_version(install: &Path) {
        for (name, body) in OLD_SET {
            assert_eq!(fs::read(install.join(name)).unwrap(), body, "{name}");
        }
        assert_eq!(
            names(install),
            ["LICENSE.txt", EXE_NAME, "notes.old", "uninstall.ps1"]
        );
    }

    fn assert_new_version(install: &Path) {
        for (name, body) in NEW_SET {
            assert_eq!(fs::read(install.join(name)).unwrap(), body, "{name}");
        }
        assert_eq!(
            names(install),
            [
                "LICENSE.txt",
                "README.txt",
                EXE_NAME,
                "notes.old",
                "uninstall.ps1"
            ]
        );
    }

    #[test]
    fn stages_next_to_the_installed_files_without_touching_them() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        assert!(is_tag(&staged.tag));
        let mut files: Vec<_> = staged.files.iter().map(|(n, _)| n.as_str()).collect();
        files.sort();
        assert_eq!(files, ["LICENSE.txt", "README.txt", EXE_NAME]);
        assert_eq!(
            fs::read(i.install.join(format!("{EXE_NAME}.{}.new", staged.tag))).unwrap(),
            b"new exe"
        );
        assert_eq!(fs::read(i.install.join(EXE_NAME)).unwrap(), b"old exe");
        staged.discard(&i.install);
        assert_old_version(&i.install);
    }

    #[test]
    fn refuses_archives_without_the_app_or_with_unsafe_names() {
        let i = installed();
        type Entries<'a> = &'a [(&'a str, &'a [u8])];
        let cases: Vec<(&str, Entries)> = vec![
            ("no exe", &[("README.txt", b"readme")]),
            ("traversal", &[(EXE_NAME, b"x"), ("../evil.dll", b"x")]),
            ("absolute", &[(EXE_NAME, b"x"), ("/evil.dll", b"x")]),
            ("drive", &[(EXE_NAME, b"x"), ("c:evil.dll", b"x")]),
            (
                "old file",
                &[(EXE_NAME, b"x"), ("Tabellarius.exe.old", b"x")],
            ),
            ("new file", &[(EXE_NAME, b"x"), ("x.NEW", b"x")]),
            ("journal", &[(EXE_NAME, b"x"), ("Update.Pending", b"x")]),
            ("lock", &[(EXE_NAME, b"x"), ("update.lock", b"x")]),
            ("device", &[(EXE_NAME, b"x"), ("con", b"x")]),
            (
                "device with extension",
                &[(EXE_NAME, b"x"), ("NUL.txt", b"x")],
            ),
            ("com port", &[(EXE_NAME, b"x"), ("sub/com1.dll", b"x")]),
            ("lpt port", &[(EXE_NAME, b"x"), ("LPT9", b"x")]),
            ("aux in folder", &[(EXE_NAME, b"x"), ("aux/x.dll", b"x")]),
            ("trailing dot", &[(EXE_NAME, b"x"), ("readme.", b"x")]),
            ("trailing space", &[(EXE_NAME, b"x"), ("readme.txt ", b"x")]),
            ("reserved char", &[(EXE_NAME, b"x"), ("a?b.txt", b"x")]),
            (
                "case duplicate",
                &[(EXE_NAME, b"x"), ("tabellarius.EXE", b"y")],
            ),
        ];
        for (name, entries) in cases {
            let zip = i.root.join(format!("{name}.zip"));
            make_zip(&zip, entries);
            let error = stage(&zip, &i.install, UNKNOWN_SPACE).unwrap_err();
            assert_eq!(error.code, codes::BAD_PACKAGE, "{name}");
            assert_old_version(&i.install);
            assert!(!i.root.join("Programs").join("evil.dll").exists(), "{name}");
        }
        let not_zip = i.root.join("not.zip");
        fs::write(&not_zip, b"definitely not a zip").unwrap();
        assert_eq!(
            stage(&not_zip, &i.install, UNKNOWN_SPACE).unwrap_err().code,
            codes::BAD_PACKAGE
        );
        // Ordinary names that merely look similar are fine.
        for ok in ["console.dll", "com10.txt", "lpt.txt", "sub/auxiliary.dll"] {
            assert!(safe_entry_name(ok).is_some(), "{ok}");
        }
    }

    #[test]
    fn refuses_to_stage_without_free_space() {
        let i = installed();
        let tight: &dyn Fn(&Path) -> Option<u64> = &|_| Some(FREE_SPACE_MARGIN);
        let error = stage(&i.zip, &i.install, tight).unwrap_err();
        assert_eq!(error.code, codes::NO_SPACE);
        assert_old_version(&i.install);
        let roomy: &dyn Fn(&Path) -> Option<u64> = &|_| Some(FREE_SPACE_MARGIN + 1024);
        assert!(stage(&i.zip, &i.install, roomy).is_ok());
    }

    #[test]
    fn swaps_commits_and_cleans_up_only_its_own_files() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        // The running executable stays open while it is renamed (as on Windows).
        let running = File::open(i.install.join(EXE_NAME)).unwrap();
        let journal = swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        assert_eq!(journal.state, JournalState::Swapped);
        assert_eq!(
            journal.files.last().unwrap().path,
            EXE_NAME,
            "executable last"
        );
        assert!(
            !journal
                .files
                .iter()
                .find(|f| f.path == "README.txt")
                .unwrap()
                .replaced
        );
        assert_eq!(read_journal(&i.install).unwrap(), Some(journal));
        assert_eq!(fs::read(i.install.join(EXE_NAME)).unwrap(), b"new exe");
        drop(running);
        commit(&i.install, &RealFs).unwrap();
        assert_new_version(&i.install);
    }

    #[test]
    fn a_failed_rename_puts_everything_back() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        // The executable is renamed last; make it fail after the others were swapped.
        let fs = FaultyFs::locking(&format!("{EXE_NAME}.{}.old", staged.tag));
        let error = swap(&i.install, &staged, "0.3.0", "0.4.0", &fs).unwrap_err();
        assert_eq!(error.code, codes::INSTALL_FAILED);
        assert_eq!(fs.attempts_on_locked.load(Ordering::SeqCst), 5, "retried");
        assert_old_version(&i.install);
    }

    #[test]
    fn a_rollback_blocked_by_a_locked_file_retries_then_reports_and_the_next_start_finishes_it() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        // The new executable stays locked: it cannot be set aside.
        let fs = FaultyFs::locking(EXE_NAME);
        let error = roll_back(&i.install, &fs).unwrap_err();
        assert_eq!(error.code, codes::ROLLBACK_FAILED);
        assert_eq!(fs.attempts_on_locked.load(Ordering::SeqCst), 5);
        assert_eq!(
            fs.pauses.load(Ordering::SeqCst),
            4,
            "backoff between attempts"
        );
        assert!(i.install.join(JOURNAL).exists(), "kept for the next start");
        fs.unlock();
        assert_eq!(
            recover(&i.install, None, "0.3.0", &fs),
            Recovery::RolledBack
        );
        assert_old_version(&i.install);
    }

    /// A crash (power loss, kill) after every possible number of renames, during the swap and
    /// the commit: the next start always leaves one complete, launchable version.
    #[test]
    fn a_crash_at_any_step_recovers_to_one_complete_version() {
        // Journal write, 2 renames per replaced file (exe, license), 1 for the new readme,
        // journal "swapped", then the commit's journal write.
        let steps = 1 + 2 + 2 + 1 + 1 + 1;
        for crash_after in 0..=steps {
            let i = installed();
            let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
            let fs = FaultyFs::crashing_after(crash_after);
            let crashed = catch_unwind(AssertUnwindSafe(|| {
                swap(&i.install, &staged, "0.3.0", "0.4.0", &fs).unwrap();
                commit(&i.install, &fs).unwrap();
            }))
            .is_err();
            let outcome = recover(&i.install, None, "0.3.0", &RealFs);
            if crashed {
                // Before the journal exists only staged files are left (cleaned up); after, the
                // swap (committed or not) is undone.
                let expected = if crash_after == 0 {
                    Recovery::Clean
                } else {
                    Recovery::RolledBack
                };
                assert_eq!(outcome, expected, "crash after {crash_after} renames");
                assert_old_version(&i.install);
            } else {
                assert_eq!(crash_after, steps, "only a run without a crash completes");
                assert_eq!(outcome, Recovery::Clean);
                assert_new_version(&i.install);
            }
            assert!(!i.install.join(JOURNAL).exists(), "{crash_after}");
        }
    }

    #[test]
    fn a_committed_journal_rolls_forward() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        let mut journal = swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        journal.state = JournalState::Committed;
        write_journal(&i.install, &journal, &RealFs).unwrap();
        assert_eq!(
            recover(&i.install, None, "0.3.0", &RealFs),
            Recovery::RolledForward
        );
        assert_new_version(&i.install);
    }

    /// The previous version died after the swap (or the power failed after the last rename):
    /// a start of the new executable without the update's tag keeps the new version, so the
    /// mail store it is about to open (and may upgrade) stays with a version that can read it.
    #[test]
    fn a_swapped_update_found_by_the_new_version_rolls_forward() {
        for state in [JournalState::Swapping, JournalState::Swapped] {
            let i = installed();
            let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
            let mut journal = swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
            journal.state = state;
            write_journal(&i.install, &journal, &RealFs).unwrap();
            assert_eq!(
                recover(&i.install, None, "0.4.0", &RealFs),
                Recovery::RolledForward,
                "{state:?}"
            );
            assert_new_version(&i.install);
            assert!(!i.install.join(JOURNAL).exists());
        }
    }

    #[test]
    fn a_swapped_update_found_by_the_old_version_rolls_back() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        assert_eq!(
            recover(&i.install, None, "0.3.0", &RealFs),
            Recovery::RolledBack
        );
        assert_old_version(&i.install);
    }

    /// Setting the installed executable aside may be retried; putting the new one in place
    /// right after is a single attempt (no pause without an executable), else everything
    /// goes back.
    #[test]
    fn the_new_executable_follows_the_old_one_without_retries() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        let fs = FaultyFs::locking(&format!("{EXE_NAME}.{}.{NEW}", staged.tag));
        let error = swap(&i.install, &staged, "0.3.0", "0.4.0", &fs).unwrap_err();
        assert_eq!(error.code, codes::INSTALL_FAILED);
        assert_eq!(fs.attempts_on_locked.load(Ordering::SeqCst), 1);
        assert_eq!(fs.pauses.load(Ordering::SeqCst), 0);
        assert_old_version(&i.install);
    }

    #[test]
    fn recovery_leaves_the_update_in_progress_alone() {
        let i = installed();
        let staged = stage(&i.zip, &i.install, UNKNOWN_SPACE).unwrap();
        let journal = swap(&i.install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        // The new version, started by the update, does not undo it.
        assert_eq!(
            recover(&i.install, Some(&journal.tag), "0.3.0", &RealFs),
            Recovery::Skipped
        );
        // Nor does any start while the updating process holds the lock.
        let lock = try_update_lock(&i.install).unwrap();
        assert_eq!(
            recover(&i.install, None, "0.3.0", &RealFs),
            Recovery::Skipped
        );
        drop(lock);
        assert!(i.install.join(JOURNAL).exists());
        assert_eq!(fs::read(i.install.join(EXE_NAME)).unwrap(), b"new exe");
    }

    /// A tampered journal (any user-writable process can write it) naming files outside the
    /// install folder: recovery renames nothing, removes only the journal and reports failure.
    #[test]
    fn a_journal_pointing_outside_the_install_folder_touches_nothing() {
        let tag = new_tag();
        let cases: [(&str, &str); 5] = [
            (&tag, "../outside.txt"),
            (&tag, "../../outside.txt"),
            (&tag, "/outside.txt"),
            (&tag, "C:/outside.txt"),
            ("x/../../../outside", EXE_NAME),
        ];
        for (tag, path) in cases {
            let i = installed();
            // Bait for every resolution of the cases above: an "old" copy to be renamed back
            // over an "installed" file, both outside the install folder.
            for dir in [&i.root, &i.root.join("Programs")] {
                fs::write(dir.join("outside.txt"), b"not ours").unwrap();
                fs::write(dir.join("outside.old"), b"not ours either").unwrap();
                if is_tag(tag) {
                    fs::write(tagged(&dir.join("outside.txt"), tag, OLD), b"planted").unwrap();
                }
            }
            let before = (
                names(&i.root),
                names(&i.root.join("Programs")),
                names(&i.install),
            );
            let journal = Journal {
                tag: tag.to_owned(),
                from: "0.3.0".into(),
                to: "0.4.0".into(),
                state: JournalState::Swapping,
                files: vec![JournalFile {
                    path: path.to_owned(),
                    replaced: true,
                }],
            };
            write_journal(&i.install, &journal, &RealFs).unwrap();

            assert_eq!(
                recover(&i.install, None, "0.3.0", &RealFs),
                Recovery::Failed(rollback_failed()),
                "{tag} {path}"
            );
            assert!(!i.install.join(JOURNAL).exists(), "{tag} {path}");
            assert_eq!(
                (
                    names(&i.root),
                    names(&i.root.join("Programs")),
                    names(&i.install)
                ),
                before,
                "{tag} {path}"
            );
            assert_eq!(fs::read(i.root.join("outside.txt")).unwrap(), b"not ours");
            assert_old_version(&i.install);
        }
    }

    #[test]
    fn leftovers_are_recognized_by_their_tag_only() {
        let tag = new_tag();
        assert!(is_tagged_leftover(&format!("Tabellarius.exe.{tag}.old")));
        assert!(is_tagged_leftover(&format!("LICENSE.txt.{tag}.new")));
        for kept in [
            "notes.old",
            "Tabellarius.exe.old",
            "a.0123456789abcdef.old",
            &format!("x.{}.old", tag.to_uppercase()),
            &format!(".{tag}.old"),
            &format!("x.{tag}.bak"),
        ] {
            assert!(!is_tagged_leftover(kept), "{kept}");
        }
    }

    #[test]
    fn only_the_installed_copy_updates_itself() {
        let dir = tempfile::tempdir().unwrap();
        let install = install_dir(dir.path());
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join(EXE_NAME), b"exe").unwrap();
        assert!(is_installed_copy(&install.join(EXE_NAME), &install));
        let elsewhere = dir.path().join("Downloads");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join(EXE_NAME), b"exe").unwrap();
        assert!(!is_installed_copy(&elsewhere.join(EXE_NAME), &install));
        assert!(!is_installed_copy(&install.join("other.exe"), &install));
        assert!(!is_installed_copy(
            &install.join(EXE_NAME),
            &dir.path().join("missing")
        ));
    }
}
