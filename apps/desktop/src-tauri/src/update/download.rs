//! HTTPS requests of the updater: the manifest and the zip. Plain GETs with no identifiers
//! (no install id, no cookies, no User-Agent, no query), no redirects followed.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use url::Url;

use super::error::{UpdateError, codes};
use super::manifest::{MAX_MANIFEST_BYTES, Manifest, SignaturePolicy, signature_url};
use tabellarius_update_signing::MAX_SIGNATURE_BYTES;

/// Connection set-up limit.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A download stalls when no byte arrives for this long (not a cap on the total time).
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The whole manifest request.
pub const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Receives a response body chunk by chunk.
pub type Sink<'a> = &'a mut (dyn FnMut(&[u8]) -> Result<(), UpdateError> + Send);

#[async_trait]
pub trait Fetcher: Send + Sync + 'static {
    /// GETs `url` and hands the body to `sink`; fails as soon as more than `max_bytes` arrive.
    async fn get(&self, url: &Url, max_bytes: u64, sink: Sink<'_>) -> Result<(), UpdateError>;
}

#[derive(Default)]
pub struct HttpFetcher {
    /// Built on the first request (TLS set-up is not free), not at start-up.
    client: std::sync::OnceLock<Option<reqwest::Client>>,
}

impl HttpFetcher {
    pub fn new() -> Self {
        Self::default()
    }

    fn client(&self) -> Result<&reqwest::Client, UpdateError> {
        self.client
            .get_or_init(|| {
                reqwest::Client::builder()
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(CONNECT_TIMEOUT)
                    .read_timeout(STALL_TIMEOUT)
                    .build()
                    .ok()
            })
            .as_ref()
            .ok_or_else(|| UpdateError::new(codes::NETWORK, "No HTTPS client"))
    }
}

#[async_trait]
impl Fetcher for HttpFetcher {
    async fn get(&self, url: &Url, max_bytes: u64, sink: Sink<'_>) -> Result<(), UpdateError> {
        let network =
            |_| UpdateError::new(codes::NETWORK, "The update server could not be reached");
        let mut response = self
            .client()?
            .get(url.clone())
            .send()
            .await
            .map_err(network)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(UpdateError::new(
                codes::HTTP_STATUS,
                format!("The update server answered {}", response.status().as_u16()),
            ));
        }
        if response.content_length().is_some_and(|len| len > max_bytes) {
            return Err(too_large());
        }
        let mut received = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            received += chunk.len() as u64;
            if received > max_bytes {
                return Err(too_large());
            }
            sink(&chunk)?;
        }
        Ok(())
    }
}

fn too_large() -> UpdateError {
    UpdateError::new(codes::TOO_LARGE, "The download is larger than announced")
}

/// GETs a small document whole, within [`MANIFEST_TIMEOUT`].
async fn fetch_small(fetcher: &dyn Fetcher, url: &Url, max: u64) -> Result<Vec<u8>, UpdateError> {
    let mut body = Vec::new();
    let mut sink = |chunk: &[u8]| {
        body.extend_from_slice(chunk);
        Ok(())
    };
    let request = fetcher.get(url, max, &mut sink);
    tokio::time::timeout(MANIFEST_TIMEOUT, request)
        .await
        .map_err(|_| {
            UpdateError::new(codes::NETWORK, "The update server did not answer in time")
        })??;
    Ok(body)
}

/// Fetches the manifest (at most [`MAX_MANIFEST_BYTES`], [`MANIFEST_TIMEOUT`]), checks its
/// signature when this build requires one (`desktop.json.sig`, verified over the exact bytes
/// received, before anything in it is read) and parses it.
pub async fn fetch_manifest(
    fetcher: &dyn Fetcher,
    url: &Url,
    policy: &SignaturePolicy,
) -> Result<Manifest, UpdateError> {
    let body = fetch_small(fetcher, url, MAX_MANIFEST_BYTES).await?;
    let signature = match policy {
        SignaturePolicy::Required(_) => {
            match fetch_small(fetcher, &signature_url(url), MAX_SIGNATURE_BYTES).await {
                Ok(signature) => Some(signature),
                // The manifest was served, its signature was not: missing.
                Err(error) if error.code == codes::HTTP_STATUS => None,
                // Far longer than a signature: not one.
                Err(error) if error.code == codes::TOO_LARGE => Some(Vec::new()),
                Err(error) => return Err(error),
            }
        }
        SignaturePolicy::NotRequired | SignaturePolicy::Unusable => None,
    };
    policy.check(&body, signature.as_deref())?;
    Manifest::parse(&body)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloads the build to `dest`, refusing it unless its size and SHA-256 match the manifest
/// exactly. Nothing is left behind on failure. `progress` gets the bytes received so far.
pub async fn download_verified(
    fetcher: &dyn Fetcher,
    url: &Url,
    manifest: &Manifest,
    dest: &Path,
    progress: &mut (dyn FnMut(u64) + Send),
) -> Result<(), UpdateError> {
    let io_error = |_| UpdateError::new(codes::INSTALL_FAILED, "Could not write the download");
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(io_error)?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let result = async {
        let mut file = File::create(&part).map_err(io_error)?;
        let mut hasher = Sha256::new();
        let mut received = 0u64;
        fetcher
            .get(url, manifest.size, &mut |chunk| {
                file.write_all(chunk).map_err(io_error)?;
                hasher.update(chunk);
                received += chunk.len() as u64;
                progress(received);
                Ok(())
            })
            .await?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        if received != manifest.size {
            return Err(UpdateError::new(
                codes::SIZE_MISMATCH,
                "The download does not have the published size",
            ));
        }
        if hex(&hasher.finalize()) != manifest.sha256 {
            return Err(UpdateError::new(
                codes::HASH_MISMATCH,
                "The download does not match the published SHA-256; it was discarded",
            ));
        }
        fs::rename(&part, dest).map_err(io_error)
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(dest);
    }
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;

    type Served = (String, Result<Vec<u8>, UpdateError>);

    /// Serves fixed bodies by URL and records every request.
    #[derive(Default)]
    pub struct FakeFetcher {
        pub bodies: Mutex<Vec<Served>>,
        pub requests: Mutex<Vec<String>>,
    }

    impl FakeFetcher {
        /// Serves `body` at `url` from now on (replacing what was served there).
        pub fn serve(&self, url: &str, body: Result<Vec<u8>, UpdateError>) {
            let mut bodies = self.bodies.lock().unwrap();
            bodies.retain(|(u, _)| u != url);
            bodies.push((url.to_owned(), body));
        }

        pub fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl Fetcher for FakeFetcher {
        async fn get(&self, url: &Url, max_bytes: u64, sink: Sink<'_>) -> Result<(), UpdateError> {
            self.requests.lock().unwrap().push(url.to_string());
            let body = self
                .bodies
                .lock()
                .unwrap()
                .iter()
                .find(|(u, _)| u == url.as_str())
                .map(|(_, b)| b.clone())
                .unwrap_or_else(|| Err(UpdateError::new(codes::HTTP_STATUS, "404")))?;
            // In two chunks, like a real response, with the same cap as the real fetcher.
            let (a, b) = body.split_at(body.len() / 2);
            let mut received = 0u64;
            for chunk in [a, b] {
                received += chunk.len() as u64;
                if received > max_bytes {
                    return Err(too_large());
                }
                sink(chunk)?;
            }
            Ok(())
        }
    }

    pub fn manifest_for(body: &[u8]) -> Manifest {
        Manifest {
            version: "0.3.0".into(),
            file: "tabellarius-0.3.0-win-x64.zip".into(),
            sha256: hex(&Sha256::digest(body)),
            size: body.len() as u64,
        }
    }

    const ZIP_URL: &str = "https://tabellarius.example.com/downloads/tabellarius-0.3.0-win-x64.zip";

    #[tokio::test]
    async fn keeps_a_download_whose_size_and_hash_match() {
        let dir = tempfile::tempdir().unwrap();
        let body = b"portable build".to_vec();
        let fetcher = FakeFetcher::default();
        fetcher.serve(ZIP_URL, Ok(body.clone()));
        let dest = dir.path().join("update.zip");
        let mut seen = Vec::new();
        download_verified(
            &fetcher,
            &Url::parse(ZIP_URL).unwrap(),
            &manifest_for(&body),
            &dest,
            &mut |n| seen.push(n),
        )
        .await
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(seen.last(), Some(&(body.len() as u64)));
    }

    #[tokio::test]
    async fn refuses_a_download_whose_hash_does_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let fetcher = FakeFetcher::default();
        fetcher.serve(ZIP_URL, Ok(b"tampered build".to_vec()));
        let dest = dir.path().join("update.zip");
        // Same size as the tampered body, hash of the genuine one.
        let error = download_verified(
            &fetcher,
            &Url::parse(ZIP_URL).unwrap(),
            &manifest_for(b"portable build"),
            &dest,
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, codes::HASH_MISMATCH);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing is kept"
        );
    }

    #[tokio::test]
    async fn refuses_a_download_of_another_size() {
        let dir = tempfile::tempdir().unwrap();
        let fetcher = FakeFetcher::default();
        let dest = dir.path().join("update.zip");
        let url = Url::parse(ZIP_URL).unwrap();

        fetcher.serve(ZIP_URL, Ok(b"short".to_vec()));
        let error = download_verified(
            &fetcher,
            &url,
            &manifest_for(b"longer body"),
            &dest,
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, codes::SIZE_MISMATCH);

        let fetcher = FakeFetcher::default();
        fetcher.serve(ZIP_URL, Ok(b"a much longer body than announced".to_vec()));
        let error = download_verified(&fetcher, &url, &manifest_for(b"short"), &dest, &mut |_| {})
            .await
            .unwrap_err();
        assert_eq!(error.code, codes::TOO_LARGE, "stops at the announced size");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_real_client_refuses_plain_http() {
        let fetcher = HttpFetcher::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime
            .block_on(fetch_manifest(
                &fetcher,
                &Url::parse("http://127.0.0.1:9/downloads/desktop.json").unwrap(),
                &SignaturePolicy::NotRequired,
            ))
            .unwrap_err();
        assert_eq!(error.code, codes::NETWORK);
    }
}
