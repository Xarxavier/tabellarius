//! `tabellarius-sign` end to end: key generation, the CI guard, signing and verifying a manifest.

use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_tabellarius-sign");
const PUBLIC: &str = "TABELLARIUS_UPDATE_PUBLIC_KEY";
const SECRET: &str = "TABELLARIUS_UPDATE_SIGNING_KEY";
const REQUIRE: &str = "TABELLARIUS_REQUIRE_SIGNED";

fn run(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env_remove(PUBLIC)
        .env_remove(SECRET)
        .env_remove(REQUIRE);
    for (name, value) in env {
        command.env(name, value);
    }
    command.output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A fresh key pair from `keygen`: (secret, public).
fn keygen() -> (String, String) {
    let output = run(&["keygen"], &[]);
    assert!(output.status.success());
    let stdout = text(&output.stdout);
    let value = |name: &str| {
        stdout
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{name}=")))
            .unwrap()
            .to_owned()
    };
    (value(SECRET), value(PUBLIC))
}

fn manifest(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("desktop.json");
    std::fs::write(
        &path,
        "{\r\n  \"version\": \"0.4.0\",\r\n  \"file\": \"tabellarius-0.4.0-win-x64.zip\"\r\n}",
    )
    .unwrap();
    path
}

#[test]
fn signs_and_verifies_a_manifest() {
    let (secret, public) = keygen();
    let dir = tempfile::tempdir().unwrap();
    let path = manifest(dir.path());
    let path = path.to_str().unwrap();
    let keys = [(SECRET, secret.as_str()), (PUBLIC, public.as_str())];

    let signed = run(&["sign", path], &keys);
    assert!(signed.status.success(), "{}", text(&signed.stderr));
    assert!(dir.path().join("desktop.json.sig").exists());
    assert!(
        !text(&signed.stdout).contains(&secret),
        "the secret is never printed"
    );

    let verified = run(&["verify", path], &[(PUBLIC, &public)]);
    assert!(verified.status.success(), "{}", text(&verified.stderr));

    // A tampered manifest fails.
    std::fs::write(path, "{}").unwrap();
    assert!(
        !run(&["verify", path], &[(PUBLIC, &public)])
            .status
            .success()
    );
}

#[test]
fn signing_without_a_key_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = manifest(dir.path());
    for env in [vec![], vec![(SECRET, "$(TABELLARIUS_UPDATE_SIGNING_KEY)")]] {
        let output = run(&["sign", path.to_str().unwrap()], &env);
        assert!(output.status.success());
        assert!(!dir.path().join("desktop.json.sig").exists());
    }
}

#[test]
fn signing_refuses_a_key_that_does_not_match_the_public_key() {
    let (secret, _) = keygen();
    let (_, other_public) = keygen();
    let dir = tempfile::tempdir().unwrap();
    let path = manifest(dir.path());
    let output = run(
        &["sign", path.to_str().unwrap()],
        &[(SECRET, &secret), (PUBLIC, &other_public)],
    );
    assert!(!output.status.success());
    assert!(!dir.path().join("desktop.json.sig").exists());
}

#[test]
fn the_ci_guard_requires_a_matching_signing_key_when_a_public_key_is_set() {
    let (secret, public) = keygen();
    let (other_secret, _) = keygen();
    let unset_secret = (SECRET, "$(TABELLARIUS_UPDATE_SIGNING_KEY)");
    let unset_public = (PUBLIC, "$(TABELLARIUS_UPDATE_PUBLIC_KEY)");

    // Nothing configured (development, forks): passes.
    assert!(run(&["check"], &[]).status.success());
    assert!(
        run(&["check"], &[unset_secret, unset_public])
            .status
            .success()
    );
    // Public key without its secret: fails.
    assert!(!run(&["check"], &[(PUBLIC, &public)]).status.success());
    assert!(
        !run(&["check"], &[(PUBLIC, &public), unset_secret])
            .status
            .success()
    );
    // Keys that do not belong together: fails.
    assert!(
        !run(&["check"], &[(PUBLIC, &public), (SECRET, &other_secret)])
            .status
            .success()
    );
    // A malformed key: fails.
    assert!(
        !run(&["check"], &[(PUBLIC, "not a key"), (SECRET, &secret)])
            .status
            .success()
    );
    // The pair: passes.
    assert!(
        run(&["check"], &[(PUBLIC, &public), (SECRET, &secret)])
            .status
            .success()
    );
}

#[test]
fn a_build_that_requires_signing_fails_without_the_public_key() {
    let (secret, public) = keygen();
    let unset_public = (PUBLIC, "$(TABELLARIUS_UPDATE_PUBLIC_KEY)");
    for require in ["1", "true", "TRUE", " 1 "] {
        let required = (REQUIRE, require);
        // Signing key alone: the manifest would be signed but never checked by this build.
        let only_secret = run(&["check"], &[(SECRET, &secret), required]);
        assert!(!only_secret.status.success(), "{require}");
        assert!(
            text(&only_secret.stderr).contains(PUBLIC),
            "{}",
            text(&only_secret.stderr)
        );
        assert!(
            !run(&["check"], &[(SECRET, &secret), unset_public, required])
                .status
                .success()
        );
        // Nothing at all: fails too.
        assert!(!run(&["check"], &[required]).status.success());
        // The pair: passes.
        assert!(
            run(
                &["check"],
                &[(PUBLIC, &public), (SECRET, &secret), required]
            )
            .status
            .success()
        );
    }
    // Not required (unset, undefined in the pipeline, or 0): the signing key alone passes.
    for require in ["0", "", "$(TABELLARIUS_REQUIRE_SIGNED)", "false"] {
        assert!(
            run(&["check"], &[(SECRET, &secret), (REQUIRE, require)])
                .status
                .success(),
            "{require}"
        );
    }
    // A value that is neither: refused rather than guessed.
    assert!(
        !run(
            &["check"],
            &[
                (PUBLIC, &public),
                (SECRET, &secret),
                (REQUIRE, "yes please")
            ]
        )
        .status
        .success()
    );
}

#[test]
fn a_rotation_release_trusts_the_old_and_the_new_key() {
    let (old_secret, old_public) = keygen();
    let (new_secret, new_public) = keygen();
    let both = format!("{old_public},{new_public}");
    let dir = tempfile::tempdir().unwrap();
    let path = manifest(dir.path());
    let path = path.to_str().unwrap();
    for secret in [&old_secret, &new_secret] {
        assert!(
            run(&["check"], &[(PUBLIC, &both), (SECRET, secret)])
                .status
                .success()
        );
        assert!(
            run(&["sign", path], &[(PUBLIC, &both), (SECRET, secret)])
                .status
                .success()
        );
        // Copies built with only the old key accept the release signed with it, and copies of
        // the rotation release accept either.
        assert!(run(&["verify", path], &[(PUBLIC, &both)]).status.success());
    }
    // Signed with the new key: a copy that trusts only the old key refuses it.
    assert!(
        !run(&["verify", path], &[(PUBLIC, &old_public)])
            .status
            .success()
    );
}

#[test]
fn bad_usage_exits_with_2() {
    assert_eq!(run(&[], &[]).status.code(), Some(2));
    assert_eq!(run(&["sign"], &[]).status.code(), Some(2));
}
