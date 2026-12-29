//! How often someone may try a password, ask for a link to choose another (#125), or sign up (#246).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use actix_web::HttpRequest;

/// At most `max` tries in a window that starts with the first of them.
#[derive(Clone, Copy)]
pub struct Limit {
    pub max: u32,
    pub window: Duration,
}

const HOUR: Duration = Duration::from_secs(3600);

/// Wrong passwords for one account: enough for typos, too few to guess.
pub const SIGN_IN_ACCOUNT: Limit = Limit { max: 10, window: Duration::from_secs(15 * 60) };
/// Wrong passwords from one address, whichever the accounts: an office shares one.
pub const SIGN_IN_ADDRESS: Limit = Limit { max: 50, window: Duration::from_secs(15 * 60) };
/// Emails to one account: each one tells them someone asked.
pub const RESET_ACCOUNT: Limit = Limit { max: 3, window: HOUR };
pub const RESET_ADDRESS: Limit = Limit { max: 10, window: HOUR };
/// Sign-ups of one email: each one sends it an email.
pub const SIGN_UP_ACCOUNT: Limit = Limit { max: 3, window: HOUR };
pub const SIGN_UP_ADDRESS: Limit = Limit { max: 10, window: HOUR };
/// OAuth requests kept from one address, while their person decides: a client retries, a visitor fills a table.
pub const OAUTH_ADDRESS: Limit = Limit { max: 30, window: Duration::from_secs(15 * 60) };
/// Clients registered from one address: each one is a row for good.
pub const OAUTH_REGISTER: Limit = Limit { max: 20, window: HOUR };
/// Drafts a member asks of the model, which the workspace pays for.
pub const DRAFT: Limit = Limit { max: 60, window: HOUR };

/// Issues a key makes of the errors it reports: past it, a loop writes its titles.
pub const ERRORS: Limit = Limit { max: 30, window: HOUR };

/// Past this many keys, those whose window is over are dropped.
const KEPT: usize = 10_000;

/// The tries of each key: the start of its window, and how many so far.
// shortcut: in the memory of this server, so each replica counts its own (#58), one table in Postgres or Redis
// when there are replicas.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (Instant, u32)>>);

impl Limiter {
    /// Counts one more try of `key`. `Err`: it already had them all, and must wait that long.
    pub fn hit(&self, key: &str, limit: Limit) -> Result<(), Duration> {
        self.hit_at(key, limit, Instant::now())
    }

    /// Takes back one try of `key`: it was not a wrong one.
    pub fn forgive(&self, key: &str) {
        if let Some((_, n)) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get_mut(key) {
            *n = n.saturating_sub(1);
        }
    }

    /// Under one lock: tries sent all at once cannot all pass.
    fn hit_at(&self, key: &str, limit: Limit, now: Instant) -> Result<(), Duration> {
        let mut tries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if tries.len() >= KEPT {
            // No limit has a longer window.
            tries.retain(|_, (start, _)| now.saturating_duration_since(*start) < HOUR);
        }
        let (start, n) = tries.entry(key.to_owned()).or_insert((now, 0));
        let left = limit.window.saturating_sub(now.saturating_duration_since(*start));
        if left.is_zero() {
            (*start, *n) = (now, 0);
        } else if *n >= limit.max {
            return Err(left);
        }
        *n = n.saturating_add(1);
        Ok(())
    }
}

/// What a person is told when they must wait.
pub fn wait(left: Duration) -> String {
    match left.as_secs().div_ceil(60) {
        0 | 1 => "Too many attempts. Try again in a minute.".to_owned(),
        n => format!("Too many attempts. Try again in {n} minutes."),
    }
}

/// Where a request comes from: the address that connects, or, when that is a proxy on this machine or network, the
/// address it says it took the request from.
// shortcut: trusts the last proxy only, so behind a chain of them everyone counts as the first, a trusted_proxies
// setting when Bento runs behind more than one.
pub fn address(req: &HttpRequest) -> String {
    let peer = req.peer_addr().map(|at| at.ip());
    let near = peer.is_some_and(|ip| match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    });
    let forwarded = || {
        let header = req.headers().get("x-forwarded-for")?.to_str().ok()?;
        header.rsplit(',').next()?.trim().parse::<IpAddr>().ok()
    };
    let ip = if near { forwarded().or(peer) } else { peer };
    ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string())
}

#[cfg(test)]
mod tests {
    use actix_web::test::TestRequest;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_key_waits_out_its_window_then_starts_again() {
        let limiter = Limiter::default();
        let limit = Limit { max: 2, window: MINUTE };
        let start = Instant::now();
        let at = |seconds| start.checked_add(Duration::from_secs(seconds)).unwrap();
        assert_eq!(limiter.hit_at("ann", limit, start), Ok(()));
        assert_eq!(limiter.hit_at("ann", limit, at(10)), Ok(()));
        assert_eq!(limiter.hit_at("ann", limit, at(20)), Err(Duration::from_secs(40)));
        assert_eq!(limiter.hit_at("bob", limit, at(20)), Ok(()), "each key has its own");
        limiter.forgive("ann");
        assert_eq!(limiter.hit_at("ann", limit, at(30)), Ok(()), "a right password is given back");
        assert!(limiter.hit_at("ann", limit, at(30)).is_err());
        assert_eq!(limiter.hit_at("ann", limit, at(60)), Ok(()), "a new window");
        assert_eq!(limiter.hit_at("ann", limit, at(61)), Ok(()));
        assert!(limiter.hit_at("ann", limit, at(62)).is_err());
    }

    #[test]
    fn the_wait_is_in_minutes() {
        assert_eq!(wait(Duration::from_secs(5)), "Too many attempts. Try again in a minute.");
        assert_eq!(wait(Duration::from_secs(14 * 60 + 1)), "Too many attempts. Try again in 15 minutes.");
    }

    #[test]
    fn only_a_proxy_nearby_says_who_asks() {
        let ask = |peer: &str| {
            TestRequest::default()
                .peer_addr(peer.parse().unwrap())
                .insert_header(("x-forwarded-for", "6.6.6.6, 203.0.113.7"))
                .to_http_request()
        };
        assert_eq!(address(&ask("172.18.0.2:5000")), "203.0.113.7", "the proxy's own entry, not the client's");
        assert_eq!(address(&ask("[::1]:5000")), "203.0.113.7");
        assert_eq!(address(&ask("198.51.100.1:5000")), "198.51.100.1", "from outside, the header is ignored");
        assert_eq!(address(&TestRequest::default().to_http_request()), "unknown");
    }
}
