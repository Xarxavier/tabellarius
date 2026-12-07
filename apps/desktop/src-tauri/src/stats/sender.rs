use std::future::poll_fn;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::watch;
use uuid::Uuid;

use super::SENT_FIELDS;
use super::install_id::load_or_create;
use super::payload::{EventKind, Payload};
use super::settings::{DEFAULT_USAGE_STATS, Settings};

pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(30 * 60);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Hard wall-clock cap for the `close` event at shutdown.
pub const CLOSE_CAP: Duration = Duration::from_secs(2);

/// Where events go. Fire-and-forget: errors are ignored by the caller (no retries, no queue).
#[async_trait]
pub trait Transport: Send + Sync + 'static {
    async fn post(&self, body: String) -> Result<(), String>;
}

/// HTTPS POST with a 20 s timeout, no redirects followed, `tabellarius/{version}` User-Agent.
pub struct HttpTransport {
    /// Built on the first event (TLS set-up is not free), not at start-up.
    client: std::sync::OnceLock<Result<reqwest::Client, String>>,
    url: String,
}

impl HttpTransport {
    pub fn new(url: &str) -> Result<Self, String> {
        if !url.starts_with("https://") {
            return Err("the statistics endpoint must use https".into());
        }
        Ok(Self {
            client: std::sync::OnceLock::new(),
            url: url.to_owned(),
        })
    }

    fn client(&self) -> Result<&reqwest::Client, String> {
        self.client
            .get_or_init(|| {
                reqwest::Client::builder()
                    .https_only(true)
                    // Never re-send the body to another place (307/308 would).
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(REQUEST_TIMEOUT)
                    .user_agent(concat!("tabellarius/", env!("CARGO_PKG_VERSION")))
                    .build()
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

#[async_trait]
impl Transport for HttpTransport {
    async fn post(&self, body: String) -> Result<(), String> {
        let response = self
            .client()?
            .post(&self.url)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(response.status().to_string())
        }
    }
}

/// Sends one event on a separate thread and waits at most `cap`. Returns whether it finished.
pub fn send_with_cap(transport: Arc<dyn Transport>, body: String, cap: Duration) -> bool {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let _ = runtime.block_on(transport.post(body));
        let _ = done.send(());
    });
    finished.recv_timeout(cap).is_ok()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsInfo {
    /// This build has a statistics endpoint.
    pub available: bool,
    pub enabled: bool,
    /// The user has made a choice (switch or first-run prompt).
    pub asked: bool,
    /// Exactly what is sent, for the Settings page.
    pub fields: Vec<&'static str>,
}

/// Whether one run may still hand events to the transport. Each run has its own, so turning
/// statistics back on never revives an earlier run.
type Gate = Arc<Mutex<bool>>;

/// Hands `body` to the transport only while `gate` is open. The check and the request's first
/// poll (where the request is created and starts) happen under the gate's lock, so once
/// [`Running::close`] returns no new request can start; one already started may finish.
/// Returns `None` when the gate was closed and nothing was sent.
async fn hand_off(
    gate: &Mutex<bool>,
    transport: &dyn Transport,
    body: String,
) -> Option<Result<(), String>> {
    let mut body = Some(body);
    let mut request = None;
    let first = poll_fn(|cx| {
        let open = gate.lock().unwrap_or_else(PoisonError::into_inner);
        if !*open {
            return Poll::Ready(None);
        }
        let request =
            request.get_or_insert_with(|| transport.post(body.take().unwrap_or_default()));
        Poll::Ready(Some(request.as_mut().poll(cx)))
    })
    .await?;
    match first {
        Poll::Ready(result) => Some(result),
        Poll::Pending => Some(request?.await),
    }
}

struct Running {
    install_id: Uuid,
    stop: watch::Sender<bool>,
    gate: Gate,
}

impl Running {
    /// Closes the gate (waiting for a hand-off in progress, which is a single poll) and wakes
    /// the worker so it exits. After this returns the run hands nothing else to the transport.
    fn close(&self) {
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = false;
        let _ = self.stop.send(true);
    }
}

struct Inner {
    settings: Settings,
    running: Option<Running>,
}

/// Owns the statistics lifecycle: starts on launch when enabled, stops immediately when turned
/// off, sends `close` (capped at 2 s) on shutdown.
pub struct Stats {
    dir: PathBuf,
    transport: Option<Arc<dyn Transport>>,
    runtime: Handle,
    session_id: Uuid,
    heartbeat_every: Duration,
    inner: Mutex<Inner>,
}

impl Stats {
    /// `transport` is `None` for builds without an endpoint: nothing is ever sent.
    pub fn new(dir: PathBuf, transport: Option<Arc<dyn Transport>>, runtime: Handle) -> Self {
        Self::with_heartbeat(dir, transport, runtime, HEARTBEAT_EVERY)
    }

    pub fn with_heartbeat(
        dir: PathBuf,
        transport: Option<Arc<dyn Transport>>,
        runtime: Handle,
        heartbeat_every: Duration,
    ) -> Self {
        let settings = Settings::load(&dir);
        Self {
            dir,
            transport,
            runtime,
            session_id: Uuid::new_v4(),
            heartbeat_every,
            inner: Mutex::new(Inner {
                settings,
                running: None,
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn info(&self) -> StatsInfo {
        // One lock: two `self.inner()` guards in one expression would deadlock.
        let choice = self.inner().settings.usage_stats;
        StatsInfo {
            available: self.transport.is_some(),
            enabled: choice.unwrap_or(DEFAULT_USAGE_STATS),
            asked: choice.is_some(),
            fields: SENT_FIELDS.to_vec(),
        }
    }

    /// Starts sending if statistics are enabled (called at launch).
    pub fn start_if_enabled(&self) {
        let mut inner = self.inner();
        if inner.settings.usage_stats_enabled() {
            self.start(&mut inner);
        }
    }

    /// The Settings switch: saved, and applied immediately.
    pub fn set_enabled(&self, enabled: bool) -> StatsInfo {
        {
            let mut inner = self.inner();
            inner.settings.usage_stats = Some(enabled);
            if !enabled && let Some(running) = inner.running.take() {
                // Turned off: stop at once (before the slower settings write), and don't send
                // anything else (no close).
                running.close();
            }
            if let Err(error) = inner.settings.save(&self.dir) {
                eprintln!("could not save settings: {error}");
            }
            if enabled {
                self.start(&mut inner);
            }
        }
        self.info()
    }

    fn start(&self, inner: &mut Inner) {
        if inner.running.is_some() {
            return;
        }
        let Some(transport) = self.transport.clone() else {
            return;
        };
        // The install id is created on the first enabled run; unwritable → send nothing.
        let Some(install_id) = load_or_create(&self.dir) else {
            return;
        };
        let (stop, mut stopped) = watch::channel(false);
        let gate: Gate = Arc::new(Mutex::new(true));
        let worker_gate = gate.clone();
        let session_id = self.session_id;
        let every = self.heartbeat_every;
        self.runtime.spawn(async move {
            // `None`: the run was closed, so stop. A failed request is ignored (no retries).
            let send = |kind| {
                let body = Payload::new(install_id, session_id, kind).to_json();
                hand_off(&worker_gate, transport.as_ref(), body)
            };
            if send(EventKind::Open).await.is_none() {
                return;
            }
            loop {
                tokio::select! {
                    () = tokio::time::sleep(every) => {
                        if send(EventKind::Heartbeat).await.is_none() {
                            break;
                        }
                    }
                    _ = stopped.changed() => break,
                }
            }
        });
        inner.running = Some(Running {
            install_id,
            stop,
            gate,
        });
    }

    /// At application exit: stop heartbeats and send `close`, waiting at most [`CLOSE_CAP`].
    pub fn shutdown(&self) {
        self.shutdown_with_cap(CLOSE_CAP);
    }

    pub fn shutdown_with_cap(&self, cap: Duration) -> bool {
        let Some(running) = self.inner().running.take() else {
            return false;
        };
        running.close();
        let Some(transport) = self.transport.clone() else {
            return false;
        };
        let body = Payload::new(running.install_id, self.session_id, EventKind::Close).to_json();
        send_with_cap(transport, body, cap)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::stats::settings::SETTINGS_FILE;

    /// Records bodies; can be made slow.
    #[derive(Default)]
    struct FakeTransport {
        sent: Mutex<Vec<serde_json::Value>>,
        delay: Duration,
    }

    #[async_trait]
    impl Transport for FakeTransport {
        async fn post(&self, body: String) -> Result<(), String> {
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            self.sent
                .lock()
                .unwrap()
                .push(serde_json::from_str(&body).unwrap());
            Ok(())
        }
    }

    impl FakeTransport {
        fn events(&self) -> Vec<String> {
            self.sent
                .lock()
                .unwrap()
                .iter()
                .map(|v| v["event"].as_str().unwrap().to_owned())
                .collect()
        }
    }

    /// Blocks inside the hand-off of the first heartbeat (a synchronous first poll, like a
    /// request starting) until released, then records it.
    struct BlockingTransport {
        sent: FakeTransport,
        entered: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    #[async_trait]
    impl Transport for BlockingTransport {
        async fn post(&self, body: String) -> Result<(), String> {
            let first_heartbeat =
                body.contains("\"heartbeat\"") && self.entered.lock().unwrap().is_some();
            if first_heartbeat {
                let entered = self.entered.lock().unwrap().take().unwrap();
                let _ = entered.send(());
                let _ = self
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
            }
            self.sent.post(body).await
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn on_by_default_open_heartbeats_and_capped_close() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeTransport::default());
        let stats = Stats::with_heartbeat(
            dir.path().into(),
            Some(fake.clone()),
            Handle::current(),
            Duration::from_millis(100),
        );
        assert!(stats.info().enabled, "on by default");
        stats.start_if_enabled();
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(stats.shutdown_with_cap(CLOSE_CAP));
        let events = fake.events();
        assert_eq!(events.first().map(String::as_str), Some("open"));
        assert_eq!(events.last().map(String::as_str), Some("close"));
        assert!(
            events.iter().filter(|e| *e == "heartbeat").count() >= 2,
            "{events:?}"
        );
        // Same install and session on every event; install id persisted next to the settings.
        let sent = fake.sent.lock().unwrap();
        assert!(
            sent.iter().all(|v| v["installId"] == sent[0]["installId"]
                && v["sessionId"] == sent[0]["sessionId"])
        );
        assert!(dir.path().join(crate::stats::INSTALL_ID_FILE).exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turned_off_sends_nothing_and_stops_immediately() {
        let dir = tempfile::tempdir().unwrap();
        Settings {
            usage_stats: Some(false),
        }
        .save(dir.path())
        .unwrap();
        let fake = Arc::new(FakeTransport::default());
        let stats = Stats::with_heartbeat(
            dir.path().into(),
            Some(fake.clone()),
            Handle::current(),
            Duration::from_millis(50),
        );
        stats.start_if_enabled();
        settle().await;
        assert!(!stats.shutdown_with_cap(CLOSE_CAP));
        assert!(fake.events().is_empty());
        assert!(
            !dir.path().join(crate::stats::INSTALL_ID_FILE).exists(),
            "no install id while off"
        );

        // Turning it on starts at once; turning it off stops at once, without a close.
        stats.set_enabled(true);
        settle().await;
        assert_eq!(fake.events().first().map(String::as_str), Some("open"));
        stats.set_enabled(false);
        let count = fake.events().len();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(fake.events().len(), count, "nothing after turning off");
        assert!(!fake.events().contains(&"close".to_owned()));
        let saved = std::fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(saved.contains("\"usage_stats\": false"));
    }

    /// A hand-off already under way when the switch is turned off completes before
    /// `set_enabled(false)` returns; nothing reaches the transport afterwards.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn turning_off_waits_for_a_hand_off_in_progress_and_nothing_follows() {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let transport = Arc::new(BlockingTransport {
            sent: FakeTransport::default(),
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
        });
        let stats = Arc::new(Stats::with_heartbeat(
            dir.path().into(),
            Some(transport.clone()),
            Handle::current(),
            Duration::from_millis(20),
        ));
        stats.set_enabled(true);
        tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(5)))
            .await
            .unwrap()
            .expect("a heartbeat hand-off started");
        // Release the blocked hand-off only once the switch is being turned off: `set_enabled`
        // holds `inner` from its first line and closes the gate right after (no I/O in between),
        // so a later heartbeat cannot slip in before the switch however slow the machine is.
        let watched = stats.clone();
        let releaser = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while watched.inner.try_lock().is_ok() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(50));
            let _ = release_tx.send(());
        });
        let off = stats.clone();
        tokio::task::spawn_blocking(move || off.set_enabled(false))
            .await
            .unwrap();
        let after_off = transport.sent.events();
        assert_eq!(
            after_off,
            ["open", "heartbeat"],
            "the hand-off finished first"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            transport.sent.events(),
            after_off,
            "nothing after turning off"
        );
        releaser.join().unwrap();
    }

    /// A heartbeat whose timer has already fired when the switch is turned off is not sent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_heartbeat_already_due_is_not_sent_after_turning_off() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeTransport::default());
        let stats = Stats::with_heartbeat(
            dir.path().into(),
            Some(fake.clone()),
            Handle::current(),
            Duration::from_millis(1),
        );
        for round in 0..300 {
            stats.set_enabled(true);
            // Land the switch at varying points of the 1 ms heartbeat cycle.
            std::thread::sleep(Duration::from_micros(round % 7 * 250));
            stats.set_enabled(false);
            let count = fake.events().len();
            tokio::time::sleep(Duration::from_millis(3)).await;
            assert_eq!(
                fake.events().len(),
                count,
                "round {round}: sent after turning off"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn builds_without_an_endpoint_never_send() {
        let dir = tempfile::tempdir().unwrap();
        let stats = Stats::new(dir.path().into(), None, Handle::current());
        stats.start_if_enabled();
        assert!(!stats.info().available);
        assert!(!stats.shutdown_with_cap(CLOSE_CAP));
        assert!(!dir.path().join(crate::stats::INSTALL_ID_FILE).exists());
    }

    #[test]
    fn close_never_blocks_longer_than_the_cap() {
        let slow = Arc::new(FakeTransport {
            delay: Duration::from_secs(10),
            ..Default::default()
        });
        let started = Instant::now();
        assert!(!send_with_cap(
            slow,
            "{}".into(),
            Duration::from_millis(300)
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn http_transport_requires_https() {
        assert!(HttpTransport::new("http://stats.example.com/api/telemetry/events").is_err());
        assert!(HttpTransport::new("https://stats.example.com/api/telemetry/events").is_ok());
    }
}
