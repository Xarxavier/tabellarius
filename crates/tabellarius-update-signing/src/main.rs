//! `tabellarius-sign`: signs the desktop update manifest in CI and checks the signing set-up.
//!
//! Keys come only from environment variables (never from arguments, so they do not show in
//! process lists or logs); an Azure Pipelines variable that is not defined arrives as the literal
//! `$(NAME)` and counts as unset.
//!
//! ```text
//! tabellarius-sign keygen               prints a new key pair (secret key first)
//! tabellarius-sign check                fails when TABELLARIUS_UPDATE_PUBLIC_KEY is set but
//!                                       TABELLARIUS_UPDATE_SIGNING_KEY is missing or belongs to
//!                                       none of its keys (one, or several separated by commas
//!                                       during a key rotation); with
//!                                       TABELLARIUS_REQUIRE_SIGNED=1 it also fails whenever
//!                                       the public key is missing
//! tabellarius-sign sign <desktop.json>  writes <desktop.json>.sig with
//!                                       TABELLARIUS_UPDATE_SIGNING_KEY (does nothing when it is
//!                                       unset) and verifies it with the public key when set
//! tabellarius-sign verify <desktop.json> [<signature file>]
//!                                       verifies with TABELLARIUS_UPDATE_PUBLIC_KEY
//! ```

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tabellarius_update_signing::{
    PUBLIC_KEY_VAR, PublicKey, REQUIRE_SIGNED_VAR, SIGNATURE_SUFFIX, SIGNING_KEY_VAR, SecretKey,
    generate, is_unset, keys_match_any, parse_public_keys, parse_require_signed, parse_secret_key,
    public_key_text, sign, verify_any,
};
use zeroize::Zeroizing;

const USAGE: &str = "usage: tabellarius-sign keygen | check | sign <desktop.json> | verify <desktop.json> [<signature file>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["keygen"] => keygen(),
        ["check"] => check(),
        ["sign", manifest] => sign_file(Path::new(manifest)),
        ["verify", manifest] => verify_file(Path::new(manifest), &signature_path(manifest)),
        ["verify", manifest, signature] => verify_file(Path::new(manifest), Path::new(signature)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("tabellarius-sign: {message}");
            ExitCode::FAILURE
        }
    }
}

fn signature_path(manifest: &str) -> PathBuf {
    PathBuf::from(format!("{manifest}{SIGNATURE_SUFFIX}"))
}

/// A variable's value, `None` when unset (see [`is_unset`]).
fn var(name: &str) -> Option<Zeroizing<String>> {
    let value = Zeroizing::new(std::env::var(name).ok()?);
    (!is_unset(Some(&value))).then_some(value)
}

fn public_keys() -> Result<Option<Vec<PublicKey>>, String> {
    var(PUBLIC_KEY_VAR)
        .map(|text| parse_public_keys(&text).map_err(|e| format!("{PUBLIC_KEY_VAR}: {e}")))
        .transpose()
}

fn secret_key() -> Result<Option<SecretKey>, String> {
    var(SIGNING_KEY_VAR)
        .map(|text| parse_secret_key(&text).map_err(|e| format!("{SIGNING_KEY_VAR}: {e}")))
        .transpose()
}

fn keygen() -> Result<(), String> {
    let (secret, public) =
        generate().map_err(|_| "the OS random number generator failed".to_owned())?;
    println!("{SIGNING_KEY_VAR}={}", *secret);
    println!("{PUBLIC_KEY_VAR}={public}");
    Ok(())
}

fn check() -> Result<(), String> {
    let required = parse_require_signed(var(REQUIRE_SIGNED_VAR).as_deref().map(String::as_str))?;
    match (public_keys()?, secret_key()?) {
        (None, _) if required => Err(format!(
            "{REQUIRE_SIGNED_VAR} is set but {PUBLIC_KEY_VAR} is not: this build would accept              unsigned manifests"
        )),
        (None, None) => {
            println!("No update signing keys: the build accepts unsigned manifests (development).");
            Ok(())
        }
        (Some(_), None) => Err(format!(
            "{PUBLIC_KEY_VAR} is set but {SIGNING_KEY_VAR} is not: the app would refuse every update"
        )),
        (None, Some(secret)) => {
            println!(
                "{SIGNING_KEY_VAR} is set but {PUBLIC_KEY_VAR} is not: manifests are signed, \
                 but this build does not check them (public key {}).",
                public_key_text(&secret)
            );
            Ok(())
        }
        (Some(public), Some(secret)) if keys_match_any(&secret, &public) => {
            println!("Update signing keys match.");
            Ok(())
        }
        (Some(_), Some(_)) => Err(format!(
            "{SIGNING_KEY_VAR} belongs to none of the keys in {PUBLIC_KEY_VAR}"
        )),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn sign_file(manifest: &Path) -> Result<(), String> {
    let Some(secret) = secret_key()? else {
        println!("{SIGNING_KEY_VAR} is not set: the manifest is not signed.");
        return Ok(());
    };
    let bytes = read(manifest)?;
    let signature = sign(&secret, &bytes);
    if let Some(public) = public_keys()? {
        verify_any(&public, &bytes, signature.as_bytes())
            .map_err(|_| format!("{SIGNING_KEY_VAR} does not belong to {PUBLIC_KEY_VAR}"))?;
    }
    let target = signature_path(&manifest.to_string_lossy());
    std::fs::write(&target, signature)
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    println!("Signed {} -> {}", manifest.display(), target.display());
    Ok(())
}

fn verify_file(manifest: &Path, signature: &Path) -> Result<(), String> {
    let public = public_keys()?.ok_or_else(|| format!("{PUBLIC_KEY_VAR} is not set"))?;
    let bytes = read(manifest)?;
    let sig = read(signature)?;
    verify_any(&public, &bytes, &sig).map_err(|e| format!("{}: {e}", signature.display()))?;
    println!("Signature OK.");
    Ok(())
}
