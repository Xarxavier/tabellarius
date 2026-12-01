//! Per-client fixed-window rate limiting and client IP resolution for public endpoints.
//!
//! Client key: IPv4 address, or the /64 prefix of an IPv6 address (one host usually owns a whole
//! /64, so per-address keys would be trivial to evade). Memory is bounded: at most
//! `max_tracked` clients; when full, the client whose window started first is evicted (amortized
//! O(1), no scan per request).

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

/// Default bound on tracked clients.
pub const DEFAULT_MAX_TRACKED: usize = 100_000;

struct Windows {
    /// key → (window start, count)
    by_key: HashMap<IpAddr, (Instant, u32)>,
    /// Keys in window-start order; may hold stale entries, skipped lazily.
    order: VecDeque<(IpAddr, Instant)>,
}

pub struct RateLimiter {
    limit: u32,
    window: Duration,
    max_tracked: usize,
    state: Mutex<Windows>,
}

/// The rate-limit key of an address: IPv4 as is, IPv6 truncated to its /64.
pub fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

impl RateLimiter {
    pub fn per_minute(limit: u32) -> Self {
        Self::new(limit, Duration::from_secs(60), DEFAULT_MAX_TRACKED)
    }

    pub fn new(limit: u32, window: Duration, max_tracked: usize) -> Self {
        Self {
            limit,
            window,
            max_tracked: max_tracked.max(1),
            state: Mutex::new(Windows {
                by_key: HashMap::new(),
                order: VecDeque::new(),
            }),
        }
    }

    /// Counts one request; `false` when the client is over the limit for the current window.
    pub fn allow(&self, client: IpAddr) -> bool {
        self.allow_at(client, Instant::now())
    }

    pub fn allow_at(&self, client: IpAddr, now: Instant) -> bool {
        let key = client_key(client);
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = s.by_key.get_mut(&key) {
            if now.duration_since(entry.0) < self.window {
                entry.1 += 1;
                return entry.1 <= self.limit;
            }
            *entry = (now, 1);
            s.order.push_back((key, now));
            Self::compact(&mut s, self.max_tracked);
            return self.limit >= 1;
        }
        while s.by_key.len() >= self.max_tracked {
            // Evict the client whose current window started first.
            let Some((old, started)) = s.order.pop_front() else {
                break;
            };
            if s.by_key.get(&old).is_some_and(|e| e.0 == started) {
                s.by_key.remove(&old);
            }
        }
        s.by_key.insert(key, (now, 1));
        s.order.push_back((key, now));
        Self::compact(&mut s, self.max_tracked);
        self.limit >= 1
    }

    /// Drops stale order entries when they pile up (amortized: at most once per `cap` pushes).
    fn compact(s: &mut Windows, cap: usize) {
        if s.order.len() > cap * 2 {
            let by_key = &s.by_key;
            s.order
                .retain(|(key, started)| by_key.get(key).is_some_and(|e| e.0 == *started));
        }
    }

    pub fn tracked(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_key
            .len()
    }
}

/// The client address used for rate limiting (never stored).
///
/// The TCP peer, or — only when the peer is the local reverse proxy (loopback) — the **last**
/// `X-Forwarded-For` entry, which is the one that proxy wrote (`infra/nginx-site.conf.example`
/// sets `X-Forwarded-For $remote_addr`, replacing anything the client sent). Behind a CDN or a
/// second proxy that last entry is the CDN's address and every visitor would share one bucket:
/// configure the proxy to pass the real client address (e.g. nginx `real_ip_header` with the
/// CDN's ranges) before relying on these limits.
pub fn client_ip(peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let peer_ip = peer.ip();
    if !peer_ip.is_loopback() {
        return peer_ip;
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|part| part.trim().parse::<IpAddr>().ok())
        .next_back()
        .unwrap_or(peer_ip)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn limits_per_client_and_window() {
        let limiter = RateLimiter::per_minute(2);
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let b: IpAddr = "192.0.2.2".parse().unwrap();
        let t0 = Instant::now();
        assert!(limiter.allow_at(a, t0));
        assert!(limiter.allow_at(a, t0));
        assert!(!limiter.allow_at(a, t0));
        assert!(limiter.allow_at(b, t0));
        assert!(limiter.allow_at(a, t0 + MINUTE));
    }

    #[test]
    fn ipv6_clients_share_their_64() {
        let limiter = RateLimiter::per_minute(1);
        let t0 = Instant::now();
        assert!(limiter.allow_at("2001:db8:1:2::1".parse().unwrap(), t0));
        assert!(!limiter.allow_at("2001:db8:1:2:ffff::9".parse().unwrap(), t0));
        assert!(limiter.allow_at("2001:db8:1:3::1".parse().unwrap(), t0));
        assert_eq!(
            client_key("::ffff:192.0.2.7".parse().unwrap()),
            "192.0.2.7".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn memory_is_bounded_by_evicting_the_oldest_window() {
        let limiter = RateLimiter::new(1, MINUTE, 3);
        let t0 = Instant::now();
        let ip = |n: u8| IpAddr::from([192, 0, 2, n]);
        for n in 1..=3 {
            assert!(limiter.allow_at(ip(n), t0 + Duration::from_secs(u64::from(n))));
        }
        assert!(!limiter.allow_at(ip(1), t0 + Duration::from_secs(5)));
        // A fourth client evicts the oldest (1), which then starts afresh.
        assert!(limiter.allow_at(ip(4), t0 + Duration::from_secs(6)));
        assert_eq!(limiter.tracked(), 3);
        assert!(limiter.allow_at(ip(1), t0 + Duration::from_secs(7)));
        assert_eq!(limiter.tracked(), 3);
        for n in 0..1000u32 {
            limiter.allow_at(IpAddr::from(n.to_be_bytes()), t0 + Duration::from_secs(8));
        }
        assert_eq!(limiter.tracked(), 3);
    }

    #[test]
    fn trusts_forwarded_for_only_from_loopback() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.7, 203.0.113.9"),
        );
        let proxy: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let direct: SocketAddr = "192.0.2.50:40000".parse().unwrap();
        assert_eq!(
            client_ip(proxy, &headers),
            "203.0.113.9".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            client_ip(direct, &headers),
            "192.0.2.50".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            client_ip(proxy, &HeaderMap::new()),
            "127.0.0.1".parse::<IpAddr>().unwrap()
        );
    }
}
