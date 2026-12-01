use std::fs;
use std::path::Path;

use uuid::Uuid;

/// Lives next to the settings file, never inside it, so exporting settings never leaks it.
pub const INSTALL_ID_FILE: &str = "install_id";

/// Reads the install id, creating a new random (v4) one when missing, unreadable or invalid.
/// Returns `None` when it cannot be written: then nothing must be sent.
pub fn load_or_create(dir: &Path) -> Option<Uuid> {
    let path = dir.join(INSTALL_ID_FILE);
    if let Ok(text) = fs::read_to_string(&path)
        && let Ok(id) = Uuid::parse_str(text.trim())
        && id.get_version_num() == 4
    {
        return Some(id);
    }
    let id = Uuid::new_v4();
    fs::create_dir_all(dir).ok()?;
    fs::write(&path, id.to_string()).ok()?;
    // Only trust an id that really is on disk (a read-only profile would regenerate it on
    // every launch and inflate the install count).
    let written = fs::read_to_string(&path).ok()?;
    (written.trim() == id.to_string()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_and_reuses() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create(dir.path()).unwrap();
        assert_eq!(first.get_version_num(), 4);
        assert_eq!(load_or_create(dir.path()), Some(first));
        assert_eq!(
            fs::read_to_string(dir.path().join(INSTALL_ID_FILE)).unwrap(),
            first.to_string()
        );
    }

    #[test]
    fn regenerates_an_invalid_id() {
        let dir = tempfile::tempdir().unwrap();
        for junk in [
            "not-a-uuid",
            "",
            "00000000-0000-0000-0000-000000000000",
            "6ba7b810-9dad-11d1-80b4-00c04fd430c8",
        ] {
            fs::write(dir.path().join(INSTALL_ID_FILE), junk).unwrap();
            let id = load_or_create(dir.path()).unwrap();
            assert_eq!(id.get_version_num(), 4, "{junk}");
            assert_eq!(
                fs::read_to_string(dir.path().join(INSTALL_ID_FILE)).unwrap(),
                id.to_string()
            );
        }
    }

    #[test]
    fn returns_none_when_it_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        // A *file* where the directory should be makes the write impossible.
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, "x").unwrap();
        assert_eq!(load_or_create(&blocked.join("sub")), None);
    }
}
