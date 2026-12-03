//! Background sync scheduling: the per-account sync loop (a periodic safety sync plus immediate
//! syncs on demand), the push listener that reconnects with backoff (IMAP IDLE), and the
//! detector for a resume from sleep. The engine wires these to real accounts (`engine.rs`);
//! here they only see closures and traits, so they are tested with paused time and fakes.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};

use crate::error::{MailResult, codes};

/// Every account syncs in the background at least this often, whatever pushes it gets.
pub const BACKGROUND_SYNC_EVERY: Duration = Duration::from_secs(2 * 60);

/// When and how often the background work runs; [`WatchTiming::default`] is what the app uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchTiming {
    /// Safety sync interval of every account (IMAP with or without IDLE, Microsoft).
    pub sync_every: Duration,
    /// A background sync skipped because another sync of the account was running is tried
    /// again after this.
    pub busy_retry: Duration,
    /// One IDLE round: the command is ended (DONE) and issued again on the same connection
    /// after this, which also proves the connection is alive.
    pub idle_round: Duration,
    /// Extra time a round (or opening the push connection) may take before the connection is
    /// taken for dead and dropped.
    pub stall_grace: Duration,
    /// First and largest wait before reconnecting the push connection (doubling in between).
    pub reconnect_first: Duration,
    pub reconnect_max: Duration,
    /// How often the resume detector looks at the clocks, and the unexplained gap that means
    /// the computer slept (or the network was frozen with it).
    pub resume_check: Duration,
    pub resume_gap: Duration,
    /// The window regaining focus syncs an account whose last sync is older than this.
    pub focus_stale: Duration,
}

impl Default for WatchTiming {
    fn default() -> Self {
        Self {
            sync_every: BACKGROUND_SYNC_EVERY,
            busy_retry: Duration::from_secs(10),
            idle_round: Duration::from_secs(4 * 60),
            stall_grace: Duration::from_secs(60),
            reconnect_first: Duration::from_secs(5),
            reconnect_max: Duration::from_secs(5 * 60),
            resume_check: Duration::from_secs(30),
            resume_gap: Duration::from_secs(60),
            focus_stale: Duration::from_secs(60),
        }
    }
}

/// What one background sync attempt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTick {
    /// It ran (successfully or not: the account status tells).
    Ran,
    /// Another sync of the account was running; try again soon.
    Busy,
    /// The account's sign-in is refused: no periodic syncs (each would be one more refused
    /// sign-in, which can lock the account); only a wake (the user signing in again or syncing
    /// by hand, a resume, the window regaining focus) tries again.
    SignInRequired,
    /// The account (or the engine) is gone: stop.
    Gone,
}

/// Exponential reconnect delay: `first`, doubling up to `max`; back to `first` after a success.
#[derive(Debug, Clone)]
pub struct Backoff {
    first: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    pub fn new(first: Duration, max: Duration) -> Self {
        Self {
            first,
            max,
            next: first,
        }
    }

    /// The delay to wait now; the following one doubles.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(self.max);
        delay
    }

    /// After a refused sign-in, retrying fast only risks the account being locked: wait longest.
    pub fn after_auth_failure(&mut self) -> Duration {
        self.next = self.max;
        self.max
    }

    pub fn reset(&mut self) {
        self.next = self.first;
    }
}

/// Runs one account's background syncs: one every `timing.sync_every`, and one as soon as
/// `wake` is notified (a push from the server, a resume, the window regaining focus). Wakes that
/// arrive while a sync runs collapse into one more sync. While `sync` answers
/// [`SyncTick::SignInRequired`] only wakes run it. Returns when `sync` says the account is
/// gone.
pub async fn sync_loop<F, Fut>(timing: WatchTiming, wake: Arc<Notify>, mut sync: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = SyncTick>,
{
    let mut wait = Some(timing.sync_every);
    loop {
        match wait {
            Some(wait) => tokio::select! {
                _ = sleep(wait) => {}
                _ = wake.notified() => {}
            },
            None => wake.notified().await,
        }
        wait = match sync().await {
            SyncTick::Ran => Some(timing.sync_every),
            SyncTick::Busy => Some(timing.busy_retry),
            SyncTick::SignInRequired => None,
            SyncTick::Gone => return,
        };
    }
}

/// An open push connection (IMAP IDLE on the inbox).
#[async_trait]
pub trait ChangeFeed: Send {
    /// Waits up to `max` for a change; `Ok(true)` when the server reported one, `Ok(false)` when
    /// the round ended quietly with the connection still alive.
    async fn next_change(&mut self, max: Duration) -> MailResult<bool>;
}

/// Opens push connections for one account.
#[async_trait]
pub trait ChangeSource: Send + Sync {
    /// `Ok(None)`: this account gets no pushes (the server has no IDLE, or the account is
    /// gone); the periodic sync is all it gets.
    async fn open(&self) -> MailResult<Option<Box<dyn ChangeFeed>>>;
}

/// Listens for server pushes and wakes the sync loop. Every round is bounded (a connection
/// that stops answering is dropped after `idle_round + stall_grace`), failures reconnect after
/// a growing delay ([`Backoff`]) and a reconnect after a failure syncs at once (what arrived
/// while disconnected). Diagnostic log: error codes only.
pub async fn change_loop(source: Arc<dyn ChangeSource>, wake: Arc<Notify>, timing: WatchTiming) {
    let mut backoff = Backoff::new(timing.reconnect_first, timing.reconnect_max);
    let mut reconnecting = false;
    loop {
        let open_limit = timing.idle_round + timing.stall_grace;
        let mut feed = match timeout(open_limit, source.open()).await {
            Ok(Ok(Some(feed))) => feed,
            Ok(Ok(None)) => return,
            Ok(Err(e)) => {
                tracing::info!(code = e.code, "mail push connection failed");
                let delay = if e.code == codes::AUTH_FAILED {
                    backoff.after_auth_failure()
                } else {
                    backoff.next_delay()
                };
                reconnecting = true;
                sleep(delay).await;
                continue;
            }
            Err(_) => {
                tracing::info!(
                    code = codes::CONNECT_FAILED,
                    "mail push connection timed out"
                );
                reconnecting = true;
                sleep(backoff.next_delay()).await;
                continue;
            }
        };
        if reconnecting {
            wake.notify_one();
        }
        loop {
            let round = timing.idle_round + timing.stall_grace;
            match timeout(round, feed.next_change(timing.idle_round)).await {
                Ok(Ok(changed)) => {
                    backoff.reset();
                    if changed {
                        wake.notify_one();
                    }
                }
                Ok(Err(e)) => {
                    tracing::info!(code = e.code, "mail push connection lost");
                    break;
                }
                Err(_) => {
                    tracing::info!(code = codes::CONNECT_FAILED, "mail push connection stalled");
                    break;
                }
            }
        }
        drop(feed);
        reconnecting = true;
        sleep(backoff.next_delay()).await;
    }
}

/// True when a wait of `expected` took clearly longer by either clock: the computer slept (the
/// monotonic clock may or may not count the sleep, the wall clock does) or the clock jumped.
pub fn resumed(expected: Duration, monotonic: Duration, wall: Duration, gap: Duration) -> bool {
    monotonic.max(wall) > expected + gap
}

/// Calls `on_resume` after the computer resumes from sleep (seen as a gap between what a
/// `timing.resume_check` wait should take and what the clocks say it took).
pub async fn resume_loop(timing: WatchTiming, wall: impl Fn() -> SystemTime, on_resume: impl Fn()) {
    loop {
        let (mono_start, wall_start) = (Instant::now(), wall());
        sleep(timing.resume_check).await;
        let wall_elapsed = wall().duration_since(wall_start).unwrap_or(Duration::ZERO);
        if resumed(
            timing.resume_check,
            mono_start.elapsed(),
            wall_elapsed,
            timing.resume_gap,
        ) {
            tracing::info!("resume detected; syncing every account");
            on_resume();
        }
    }
}

/// Whether the window regaining focus should sync an account last synced at `last`.
pub fn stale(last: Option<Instant>, now: Instant, limit: Duration) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= limit)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::error::MailError;

    const T: WatchTiming = WatchTiming {
        sync_every: Duration::from_secs(120),
        busy_retry: Duration::from_secs(10),
        idle_round: Duration::from_secs(240),
        stall_grace: Duration::from_secs(60),
        reconnect_first: Duration::from_secs(5),
        reconnect_max: Duration::from_secs(300),
        resume_check: Duration::from_secs(30),
        resume_gap: Duration::from_secs(60),
        focus_stale: Duration::from_secs(60),
    };

    /// Lets spawned tasks run up to their next timer without moving the clock.
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    async fn advance(by: Duration) {
        tokio::time::advance(by).await;
        settle().await;
    }

    fn counting_sync(
        ticks: Arc<Mutex<VecDeque<SyncTick>>>,
        count: Arc<AtomicUsize>,
    ) -> impl FnMut() -> std::future::Ready<SyncTick> {
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            std::future::ready(ticks.lock().unwrap().pop_front().unwrap_or(SyncTick::Ran))
        }
    }

    #[test]
    fn the_app_syncs_every_account_every_two_minutes() {
        assert_eq!(WatchTiming::default().sync_every, Duration::from_secs(120));
        assert!(
            WatchTiming::default().idle_round + WatchTiming::default().stall_grace
                <= Duration::from_secs(5 * 60)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn syncs_periodically_without_any_push() {
        let count = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(Notify::new());
        tokio::spawn(sync_loop(
            T,
            wake,
            counting_sync(Arc::default(), count.clone()),
        ));
        settle().await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        advance(Duration::from_secs(119)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        advance(Duration::from_secs(1)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        advance(Duration::from_secs(120)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wake_syncs_at_once_and_restarts_the_period() {
        let count = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(Notify::new());
        tokio::spawn(sync_loop(
            T,
            wake.clone(),
            counting_sync(Arc::default(), count.clone()),
        ));
        settle().await;
        advance(Duration::from_secs(100)).await;
        wake.notify_one();
        settle().await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        advance(Duration::from_secs(119)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        advance(Duration::from_secs(1)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_account_is_tried_again_soon_and_a_gone_one_stops() {
        let count = Arc::new(AtomicUsize::new(0));
        let ticks = Arc::new(Mutex::new(VecDeque::from([SyncTick::Busy, SyncTick::Gone])));
        let wake = Arc::new(Notify::new());
        let task = tokio::spawn(sync_loop(T, wake, counting_sync(ticks, count.clone())));
        settle().await;
        advance(Duration::from_secs(120)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        advance(Duration::from_secs(10)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(task.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn an_account_whose_sign_in_is_refused_only_syncs_when_woken() {
        let count = Arc::new(AtomicUsize::new(0));
        let ticks = Arc::new(Mutex::new(VecDeque::from([
            SyncTick::SignInRequired,
            SyncTick::SignInRequired,
            SyncTick::Ran,
        ])));
        let wake = Arc::new(Notify::new());
        tokio::spawn(sync_loop(
            T,
            wake.clone(),
            counting_sync(ticks, count.clone()),
        ));
        settle().await;
        advance(Duration::from_secs(120)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        // No periodic sign-in attempts however long it waits.
        advance(Duration::from_secs(3600)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        wake.notify_one();
        settle().await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
        advance(Duration::from_secs(3600)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // Signed in again (the wake's sync ran): periodic syncs resume.
        wake.notify_one();
        settle().await;
        assert_eq!(count.load(Ordering::SeqCst), 3);
        advance(Duration::from_secs(120)).await;
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }

    /// A scripted push source: each `open` takes the next script entry; each feed answers its
    /// rounds from its own list (`None`: never answers, like a dead connection).
    #[derive(Default)]
    struct FakeSource {
        opens: Mutex<VecDeque<MailResult<Rounds>>>,
        opened_at: Mutex<Vec<Instant>>,
    }

    /// One connection's rounds (`None`: a round the server never answers).
    type Rounds = Vec<Option<MailResult<bool>>>;

    struct FakeFeed(VecDeque<Option<MailResult<bool>>>);

    #[async_trait]
    impl ChangeFeed for FakeFeed {
        async fn next_change(&mut self, max: Duration) -> MailResult<bool> {
            match self.0.pop_front() {
                Some(Some(Ok(true))) => Ok(true),
                Some(Some(Ok(false))) => {
                    sleep(max).await;
                    Ok(false)
                }
                Some(Some(Err(e))) => Err(e),
                // A hung connection, or the script ran out: wait forever.
                Some(None) | None => std::future::pending().await,
            }
        }
    }

    #[async_trait]
    impl ChangeSource for FakeSource {
        async fn open(&self) -> MailResult<Option<Box<dyn ChangeFeed>>> {
            self.opened_at.lock().unwrap().push(Instant::now());
            match self.opens.lock().unwrap().pop_front() {
                Some(Ok(rounds)) => Ok(Some(Box::new(FakeFeed(rounds.into())))),
                Some(Err(e)) => Err(e),
                None => Ok(None),
            }
        }
    }

    fn lost() -> MailError {
        MailError::connect("lost")
    }

    fn offsets(source: &FakeSource, start: Instant) -> Vec<u64> {
        source
            .opened_at
            .lock()
            .unwrap()
            .iter()
            .map(|at| at.duration_since(start).as_secs())
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_push_wakes_the_sync_loop() {
        let source = Arc::new(FakeSource::default());
        source
            .opens
            .lock()
            .unwrap()
            .push_back(Ok(vec![Some(Ok(true))]));
        let wake = Arc::new(Notify::new());
        tokio::spawn(change_loop(source, wake.clone(), T));
        settle().await;
        tokio::time::timeout(Duration::from_millis(1), wake.notified())
            .await
            .expect("woken by the push");
    }

    #[tokio::test(start_paused = true)]
    async fn a_hung_idle_wait_is_abandoned_within_the_round_and_reconnects() {
        let source = Arc::new(FakeSource::default());
        source
            .opens
            .lock()
            .unwrap()
            .extend([Ok(vec![None]), Ok(vec![None])]);
        let wake = Arc::new(Notify::new());
        let start = Instant::now();
        tokio::spawn(change_loop(source.clone(), wake.clone(), T));
        settle().await;
        assert_eq!(offsets(&source, start), vec![0]);
        // Still waiting just before the round (4 min) plus its grace (1 min) runs out.
        advance(Duration::from_secs(299)).await;
        assert_eq!(offsets(&source, start), vec![0]);
        // Dropped at 5 min, reconnected after the first backoff step (5 s).
        advance(Duration::from_secs(1)).await;
        advance(Duration::from_secs(5)).await;
        assert_eq!(offsets(&source, start), vec![0, 305]);
        // The reconnect catches up on what arrived meanwhile.
        tokio::time::timeout(Duration::from_millis(1), wake.notified())
            .await
            .expect("sync after reconnecting");
    }

    #[tokio::test(start_paused = true)]
    async fn failures_back_off_exponentially_and_a_good_round_resets_it() {
        let source = Arc::new(FakeSource::default());
        source.opens.lock().unwrap().extend([
            Err(lost()),
            Err(lost()),
            Err(lost()),
            // Connected: one quiet round (4 min), then the connection drops.
            Ok(vec![Some(Ok(false)), Some(Err(lost()))]),
            Err(lost()),
            Ok(vec![None]),
        ]);
        let start = Instant::now();
        tokio::spawn(change_loop(source.clone(), Arc::new(Notify::new()), T));
        settle().await;
        for _ in 0..(5 + 10 + 20 + 240 + 5 + 10) {
            advance(Duration::from_secs(1)).await;
        }
        // 5 s, 10 s, 20 s between failures; after the good round the steps start at 5 s again.
        assert_eq!(offsets(&source, start), vec![0, 5, 15, 35, 280, 290]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_sign_in_waits_the_longest_step() {
        let source = Arc::new(FakeSource::default());
        source.opens.lock().unwrap().extend([
            Err(MailError::new(codes::AUTH_FAILED, "refused")),
            Ok(vec![None]),
        ]);
        let start = Instant::now();
        tokio::spawn(change_loop(source.clone(), Arc::new(Notify::new()), T));
        settle().await;
        advance(Duration::from_secs(299)).await;
        assert_eq!(offsets(&source, start), vec![0]);
        advance(Duration::from_secs(1)).await;
        assert_eq!(offsets(&source, start), vec![0, 300]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_without_push_leaves_only_the_periodic_sync() {
        let source = Arc::new(FakeSource::default());
        let task = tokio::spawn(change_loop(source, Arc::new(Notify::new()), T));
        settle().await;
        assert!(task.is_finished());
    }

    #[test]
    fn a_gap_between_the_clocks_means_a_resume() {
        let (check, gap) = (Duration::from_secs(30), Duration::from_secs(60));
        let s = Duration::from_secs;
        assert!(!resumed(check, s(30), s(30), gap));
        assert!(!resumed(check, s(31), s(80), gap));
        assert!(
            resumed(check, s(30), s(30 * 60), gap),
            "monotonic clock stopped while asleep"
        );
        assert!(
            resumed(check, s(30 * 60), s(30 * 60), gap),
            "both clocks counted the sleep"
        );
        assert!(
            !resumed(check, s(30), Duration::ZERO, gap),
            "wall clock set back"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_clock_jump_triggers_an_immediate_sync() {
        let wall = Arc::new(Mutex::new(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000),
        ));
        let resumes = Arc::new(AtomicUsize::new(0));
        tokio::spawn(resume_loop(
            T,
            {
                let wall = wall.clone();
                move || *wall.lock().unwrap()
            },
            {
                let resumes = resumes.clone();
                move || {
                    resumes.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));
        settle().await;
        // A normal check: both clocks move 30 s.
        *wall.lock().unwrap() += Duration::from_secs(30);
        advance(Duration::from_secs(30)).await;
        assert_eq!(resumes.load(Ordering::SeqCst), 0);
        // The computer slept an hour (the wall clock counts it).
        *wall.lock().unwrap() += Duration::from_secs(3600 + 30);
        advance(Duration::from_secs(30)).await;
        assert_eq!(resumes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn focus_syncs_only_accounts_not_synced_lately() {
        let now = Instant::now();
        let minute = Duration::from_secs(60);
        assert!(stale(None, now, minute));
        assert!(!stale(Some(now), now, minute));
        assert!(stale(Some(now), now + minute, minute));
    }
}
