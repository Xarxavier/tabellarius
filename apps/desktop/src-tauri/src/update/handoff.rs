//! Handing over to the new version after the swap, with confirmation:
//!
//! 1. this (old) process pauses its mail engine (watchers stopped, commands refused; it keeps
//!    the mail store lock until it exits),
//! 2. starts the new `Tabellarius.exe --updated <tag>`,
//! 3. waits (at most [`CONFIRM_WITHIN`]) for the new process to write the "started" marker,
//!    which it does once its window has loaded, before it can open the mail store,
//! 4. marker seen: commits the journal and exits (releasing the store lock, which the new
//!    process is waiting for). No marker (crashed, quarantined, too slow): stops the new
//!    process, rolls the files back, resumes its mail engine and reports the failure.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use super::error::{UpdateError, codes};
use super::install::{self, FsOps};

/// How long the old version waits for the new one to confirm it started.
pub const CONFIRM_WITHIN: Duration = Duration::from_secs(45);
const POLL_EVERY: Duration = Duration::from_millis(250);
/// The "started" marker, in the app's local data folder; holds the update's tag.
pub const STARTED_MARKER: &str = "update.started";

/// The new process, as started.
pub trait Launched {
    fn has_exited(&mut self) -> bool;
    /// Stops it and waits until it is gone.
    fn stop(&mut self);
}

impl Launched for std::process::Child {
    fn has_exited(&mut self) -> bool {
        self.try_wait().map_or(true, |status| status.is_some())
    }
    fn stop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// What the handoff needs from the running app.
pub trait HandoffHost {
    fn pause_mail(&self);
    fn resume_mail(&self);
    fn launch(&self, tag: &str) -> io::Result<Box<dyn Launched>>;
}

/// Writes the marker (the new process, once its window has loaded).
pub fn confirm_started(data_dir: &Path, tag: &str) -> io::Result<()> {
    fs::write(data_dir.join(STARTED_MARKER), tag)
}

fn confirmed(marker: &Path, tag: &str) -> bool {
    fs::read_to_string(marker).is_ok_and(|text| text.trim() == tag)
}

/// Waits for the marker; gives up early when the new process has already exited.
fn wait_for_confirmation(
    child: &mut dyn Launched,
    marker: &Path,
    tag: &str,
    within: Duration,
    fs: &dyn FsOps,
) -> bool {
    let polls = within.as_millis().div_ceil(POLL_EVERY.as_millis()).max(1);
    for _ in 0..polls {
        if confirmed(marker, tag) {
            return true;
        }
        if child.has_exited() {
            // It may have confirmed just before exiting (it is not supposed to exit, though).
            return confirmed(marker, tag);
        }
        fs.pause(POLL_EVERY);
    }
    confirmed(marker, tag)
}

/// Runs the handoff for the swapped update `tag`. `Ok`: the new version runs and the journal
/// is committed, so this process must exit now. `Err`: the previous version is back in place
/// (or `tabUpdateRollbackFailed`) and this process keeps running.
pub fn hand_over(
    install_dir: &Path,
    data_dir: &Path,
    tag: &str,
    within: Duration,
    host: &dyn HandoffHost,
    fs: &dyn FsOps,
) -> Result<(), UpdateError> {
    let marker = data_dir.join(STARTED_MARKER);
    let _ = fs::remove_file(&marker);
    host.pause_mail();
    let started = match host.launch(tag) {
        Ok(mut child) => {
            if wait_for_confirmation(child.as_mut(), &marker, tag, within, fs) {
                true
            } else {
                child.stop();
                false
            }
        }
        Err(_) => false,
    };
    let _ = fs::remove_file(&marker);
    if started {
        if install::commit(install_dir, fs).is_err() {
            // The new version runs; at worst the next start rolls back to this one.
            tracing::info!(code = codes::INSTALL_FAILED, "update commit not recorded");
        }
        return Ok(());
    }
    let rolled_back = install::roll_back(install_dir, fs);
    host.resume_mail();
    rolled_back?;
    Err(UpdateError::new(
        codes::RESTART_FAILED,
        "The new version did not start, so the installed version was kept",
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::update::install::tests::{FaultyFs, make_zip};
    use crate::update::install::{EXE_NAME, JOURNAL, RealFs, stage, swap};

    /// The new process: confirms after `confirm_after` polls (never with `None`) or exits.
    struct FakeChild {
        marker: PathBuf,
        tag: String,
        confirm_after: Option<usize>,
        exits: bool,
        polls: usize,
        stopped: std::rc::Rc<RefCell<bool>>,
    }

    impl Launched for FakeChild {
        fn has_exited(&mut self) -> bool {
            self.polls += 1;
            if self.confirm_after == Some(self.polls) {
                confirm_started(self.marker.parent().unwrap(), &self.tag).unwrap();
            }
            self.exits
        }
        fn stop(&mut self) {
            *self.stopped.borrow_mut() = true;
        }
    }

    struct Host {
        data: PathBuf,
        confirm_after: Option<usize>,
        exits: bool,
        launch_fails: bool,
        events: RefCell<Vec<&'static str>>,
        stopped: std::rc::Rc<RefCell<bool>>,
    }

    impl HandoffHost for Host {
        fn pause_mail(&self) {
            self.events.borrow_mut().push("pause");
        }
        fn resume_mail(&self) {
            self.events.borrow_mut().push("resume");
        }
        fn launch(&self, tag: &str) -> io::Result<Box<dyn Launched>> {
            self.events.borrow_mut().push("launch");
            if self.launch_fails {
                return Err(io::Error::new(io::ErrorKind::NotFound, "quarantined"));
            }
            Ok(Box::new(FakeChild {
                marker: self.data.join(STARTED_MARKER),
                tag: tag.to_owned(),
                confirm_after: self.confirm_after,
                exits: self.exits,
                polls: 0,
                stopped: self.stopped.clone(),
            }))
        }
    }

    struct Swapped {
        _dir: tempfile::TempDir,
        install: PathBuf,
        data: PathBuf,
        tag: String,
    }

    fn swapped() -> Swapped {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        let data = dir.path().join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(install.join(EXE_NAME), b"old exe").unwrap();
        let zip = dir.path().join("build.zip");
        make_zip(&zip, &[(EXE_NAME, b"new exe")]);
        let staged = stage(&zip, &install, &|_| None).unwrap();
        let journal = swap(&install, &staged, "0.3.0", "0.4.0", &RealFs).unwrap();
        Swapped {
            _dir: dir,
            install,
            data,
            tag: journal.tag,
        }
    }

    fn host(s: &Swapped, confirm_after: Option<usize>, exits: bool) -> Host {
        Host {
            data: s.data.clone(),
            confirm_after,
            exits,
            launch_fails: false,
            events: RefCell::default(),
            stopped: Default::default(),
        }
    }

    #[test]
    fn a_confirmed_start_commits_and_lets_the_old_version_exit() {
        let s = swapped();
        let host = host(&s, Some(3), false);
        let fs = FaultyFs::default();
        hand_over(&s.install, &s.data, &s.tag, CONFIRM_WITHIN, &host, &fs).unwrap();
        assert_eq!(*host.events.borrow(), ["pause", "launch"]);
        assert!(!*host.stopped.borrow());
        assert!(!s.install.join(JOURNAL).exists(), "committed");
        assert!(!s.data.join(STARTED_MARKER).exists());
        assert_eq!(fs::read(s.install.join(EXE_NAME)).unwrap(), b"new exe");
    }

    #[test]
    fn no_confirmation_stops_the_new_version_rolls_back_and_resumes() {
        let s = swapped();
        let host = host(&s, None, false);
        let fs = FaultyFs::default();
        let error = hand_over(&s.install, &s.data, &s.tag, CONFIRM_WITHIN, &host, &fs).unwrap_err();
        assert_eq!(error.code, codes::RESTART_FAILED);
        assert_eq!(*host.events.borrow(), ["pause", "launch", "resume"]);
        assert!(*host.stopped.borrow(), "the unconfirmed process is stopped");
        let polls = (CONFIRM_WITHIN.as_millis() / POLL_EVERY.as_millis()) as usize;
        assert_eq!(
            fs.pauses.load(Ordering::SeqCst),
            polls,
            "waited the whole bound"
        );
        assert_eq!(fs::read(s.install.join(EXE_NAME)).unwrap(), b"old exe");
        assert!(!s.install.join(JOURNAL).exists());
    }

    #[test]
    fn a_crashed_or_quarantined_new_version_rolls_back_at_once() {
        let s = swapped();
        let crashed = host(&s, None, true);
        let fs = FaultyFs::default();
        let error =
            hand_over(&s.install, &s.data, &s.tag, CONFIRM_WITHIN, &crashed, &fs).unwrap_err();
        assert_eq!(error.code, codes::RESTART_FAILED);
        assert_eq!(
            fs.pauses.load(Ordering::SeqCst),
            0,
            "no waiting for a dead process"
        );
        assert_eq!(fs::read(s.install.join(EXE_NAME)).unwrap(), b"old exe");

        let s = swapped();
        let quarantined = Host {
            launch_fails: true,
            ..host(&s, None, false)
        };
        let error = hand_over(
            &s.install,
            &s.data,
            &s.tag,
            CONFIRM_WITHIN,
            &quarantined,
            &RealFs,
        )
        .unwrap_err();
        assert_eq!(error.code, codes::RESTART_FAILED);
        assert_eq!(*quarantined.events.borrow(), ["pause", "launch", "resume"]);
        assert_eq!(fs::read(s.install.join(EXE_NAME)).unwrap(), b"old exe");
    }

    #[test]
    fn a_marker_of_another_update_does_not_count() {
        let s = swapped();
        let host = host(&s, None, false);
        confirm_started(&s.data, &"0".repeat(32)).unwrap();
        let fs = FaultyFs::default();
        assert!(
            hand_over(&s.install, &s.data, &s.tag, POLL_EVERY * 2, &host, &fs).is_err(),
            "a stale marker is removed first and never matches"
        );
    }
}
