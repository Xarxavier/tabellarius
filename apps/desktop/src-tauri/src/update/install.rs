//! Installing a verified build over the running app, the way `/install.ps1` does: the files of
//! the zip go into `%LOCALAPPDATA%\Programs\Tabellarius` (same folder, so the Start menu shortcut,
//! the Settings > Apps entry and the single-file Defender exclusion keep pointing at the same
//! `Tabellarius.exe`).
//!
//! Windows cannot overwrite or delete a running executable, but it can rename it (its image
//! section is opened with delete sharing). So each file being replaced is first renamed to
//! `<name>.<random>.old` in the same folder, then the new file is copied into place; if anything
//! fails, every step is undone in reverse order and the installed app is left as it was. The
//! next start removes the `.old` files (once the previous process has exited). No script, no
//! helper process and no elevation are involved, and nothing downloaded is ever executed before
//! its SHA-256 matched the manifest.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::error::{UpdateError, codes};

pub const APP_NAME: &str = "Tabellarius";
pub const EXE_NAME: &str = "Tabellarius.exe";
const OLD_SUFFIX: &str = ".old";
/// Unpacked size limit (the build is a few tens of MB).
pub const MAX_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;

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

fn install_failed(_: io::Error) -> UpdateError {
    UpdateError::new(
        codes::INSTALL_FAILED,
        "The new version could not be put in place; the installed version was kept",
    )
}

/// Unpacks `zip` into the empty folder `out` and returns the files it holds (relative paths).
/// Only plain files with safe relative names; the archive must contain `Tabellarius.exe` at
/// its root; at most [`MAX_UNPACKED_BYTES`] in total.
pub fn extract(zip: &Path, out: &Path) -> Result<Vec<PathBuf>, UpdateError> {
    let file = File::open(zip).map_err(install_failed)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| bad_package("The download is not a zip archive"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(bad_package("The archive has too many entries"));
    }
    fs::create_dir_all(out).map_err(install_failed)?;
    let mut files = Vec::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|_| bad_package("The archive could not be read"))?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() || !entry.is_file() {
            return Err(bad_package("The archive contains a link"));
        }
        // Relative names only: no drive, root or parent references, even ones the zip library
        // would quietly normalize.
        let raw = entry
            .name()
            .map_err(|_| bad_package("The archive contains an unreadable name"))?;
        if raw.starts_with(['/', '\\']) || raw.contains(':') || raw.contains("..") {
            return Err(bad_package("The archive contains an unsafe path"));
        }
        let name = entry
            .enclosed_name()
            .filter(|n| {
                n.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                    && !n.to_string_lossy().to_lowercase().ends_with(OLD_SUFFIX)
            })
            .ok_or_else(|| bad_package("The archive contains an unsafe path"))?;
        let remaining = MAX_UNPACKED_BYTES - total;
        let target = out.join(&name);
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(install_failed)?;
        }
        let mut writer = File::create(&target).map_err(install_failed)?;
        let written = io::copy(&mut io::Read::take(&mut entry, remaining + 1), &mut writer)
            .map_err(|_| bad_package("The archive could not be unpacked"))?;
        if written > remaining {
            return Err(bad_package("The archive unpacks to more than allowed"));
        }
        total += written;
        files.push(name);
    }
    if !files.iter().any(|f| f.as_os_str() == EXE_NAME) {
        return Err(bad_package("The archive does not contain Tabellarius.exe"));
    }
    Ok(files)
}

/// One replaced file, for undoing.
struct Step {
    target: PathBuf,
    old: Option<PathBuf>,
}

fn undo(steps: Vec<Step>) {
    for step in steps.into_iter().rev() {
        let _ = fs::remove_file(&step.target);
        if let Some(old) = step.old {
            let _ = fs::rename(&old, &step.target);
        }
    }
}

fn old_name(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(format!(".{}{OLD_SUFFIX}", uuid::Uuid::new_v4().simple()));
    PathBuf::from(name)
}

/// Moves the `files` unpacked in `staged` into `install_dir`. All or nothing: on failure every
/// file already replaced is put back.
pub fn swap_in(install_dir: &Path, staged: &Path, files: &[PathBuf]) -> Result<(), UpdateError> {
    swap_in_with(install_dir, staged, files, &mut |from, to| {
        fs::copy(from, to).map(drop)
    })
}

/// [`swap_in`] with the copy step injectable (tests make it fail).
pub(crate) fn swap_in_with(
    install_dir: &Path,
    staged: &Path,
    files: &[PathBuf],
    copy: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<(), UpdateError> {
    let mut steps = Vec::new();
    for rel in files {
        let target = install_dir.join(rel);
        let result = (|| {
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir)?;
            }
            let old = if target.exists() {
                let old = old_name(&target);
                // Allowed on Windows even for the running executable.
                fs::rename(&target, &old)?;
                Some(old)
            } else {
                None
            };
            steps.push(Step {
                target: target.clone(),
                old,
            });
            copy(&staged.join(rel), &target)
        })();
        if let Err(error) = result {
            undo(steps);
            return Err(install_failed(error));
        }
    }
    Ok(())
}

/// Removes the `.old` files left by an earlier update (top level and one folder down). Returns
/// how many could not be removed yet (still in use by the previous process).
pub fn remove_old_files(install_dir: &Path) -> usize {
    fn sweep(dir: &Path, depth: u8, left: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth > 0 {
                sweep(&path, depth - 1, left);
            } else if kind.is_file()
                && path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(OLD_SUFFIX))
                && fs::remove_file(&path).is_err()
            {
                *left += 1;
            }
        }
    }
    let mut left = 0;
    sweep(install_dir, 1, &mut left);
    left
}

/// After an update restart: waits (at most `limit`) until the previous process has exited,
/// which is when its renamed executable can be deleted, so two copies never use the mail store
/// at the same time.
pub fn wait_for_previous_process(install_dir: &Path, limit: Duration) {
    let started = Instant::now();
    while remove_old_files(install_dir) > 0 && started.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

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

    #[test]
    fn unpacks_the_portable_build() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("build.zip");
        make_zip(
            &zip,
            &[
                ("Tabellarius.exe", b"new exe"),
                ("LICENSE.txt", b"MIT"),
                ("README.txt", b"readme"),
            ],
        );
        let out = dir.path().join("staged");
        let mut files = extract(&zip, &out).unwrap();
        files.sort();
        assert_eq!(
            files,
            [
                PathBuf::from("LICENSE.txt"),
                PathBuf::from("README.txt"),
                PathBuf::from("Tabellarius.exe")
            ]
        );
        assert_eq!(fs::read(out.join("Tabellarius.exe")).unwrap(), b"new exe");
    }

    #[test]
    fn refuses_archives_without_the_app_or_with_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        type Entries<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(&str, Entries); 4] = [
            ("no exe", &[("README.txt", b"readme")]),
            (
                "traversal",
                &[("Tabellarius.exe", b"x"), ("../evil.dll", b"x")],
            ),
            (
                "absolute",
                &[("Tabellarius.exe", b"x"), ("/evil.dll", b"x")],
            ),
            (
                "old file",
                &[("Tabellarius.exe", b"x"), ("Tabellarius.exe.old", b"x")],
            ),
        ];
        for (name, entries) in cases {
            let zip = dir.path().join(format!("{name}.zip"));
            make_zip(&zip, entries);
            let error = extract(&zip, &dir.path().join(format!("{name}-out"))).unwrap_err();
            assert_eq!(error.code, codes::BAD_PACKAGE, "{name}");
            assert!(!dir.path().join("evil.dll").exists(), "{name}");
        }
        let not_zip = dir.path().join("not.zip");
        fs::write(&not_zip, b"definitely not a zip").unwrap();
        assert_eq!(
            extract(&not_zip, &dir.path().join("x")).unwrap_err().code,
            codes::BAD_PACKAGE
        );
    }

    #[test]
    fn swaps_files_and_cleans_up_the_old_ones() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("Programs").join(APP_NAME);
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join(EXE_NAME), b"old exe").unwrap();
        fs::write(install.join("uninstall.ps1"), b"kept").unwrap();
        let staged = dir.path().join("staged");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join(EXE_NAME), b"new exe").unwrap();
        fs::write(staged.join("LICENSE.txt"), b"MIT").unwrap();

        // The running executable stays open while it is renamed (as on Windows).
        let running = File::open(install.join(EXE_NAME)).unwrap();
        swap_in(
            &install,
            &staged,
            &[PathBuf::from(EXE_NAME), PathBuf::from("LICENSE.txt")],
        )
        .unwrap();
        assert_eq!(fs::read(install.join(EXE_NAME)).unwrap(), b"new exe");
        assert_eq!(fs::read(install.join("LICENSE.txt")).unwrap(), b"MIT");
        assert_eq!(fs::read(install.join("uninstall.ps1")).unwrap(), b"kept");
        drop(running);

        assert_eq!(remove_old_files(&install), 0);
        let mut names: Vec<_> = fs::read_dir(&install)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["LICENSE.txt", EXE_NAME, "uninstall.ps1"]);
    }

    #[test]
    fn a_failed_swap_puts_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join(EXE_NAME), b"old exe").unwrap();
        fs::write(install.join("LICENSE.txt"), b"old license").unwrap();
        let staged = dir.path().join("staged");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join(EXE_NAME), b"new exe").unwrap();
        fs::write(staged.join("LICENSE.txt"), b"new license").unwrap();

        let mut copies = 0;
        let error = swap_in_with(
            &install,
            &staged,
            &[PathBuf::from(EXE_NAME), PathBuf::from("LICENSE.txt")],
            &mut |from, to| {
                copies += 1;
                if copies == 2 {
                    return Err(io::Error::other("disk full"));
                }
                fs::copy(from, to).map(drop)
            },
        )
        .unwrap_err();
        assert_eq!(error.code, codes::INSTALL_FAILED);
        assert_eq!(fs::read(install.join(EXE_NAME)).unwrap(), b"old exe");
        assert_eq!(
            fs::read(install.join("LICENSE.txt")).unwrap(),
            b"old license"
        );
        assert_eq!(fs::read_dir(&install).unwrap().count(), 2, "no leftovers");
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
