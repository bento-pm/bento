//! Sends the events of a workspace to its webhooks (ADR-0020): sealed secrets, signed bodies, tries again with a growing
//! delay, and never to an address of a private network but those the instance allows.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::hmac;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bento_domain::ports::WebhookStore;
use bento_domain::{DueDelivery, Notice, Outcome};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

/// Tries of one delivery, the first included: about an hour from the first to the last.
pub const MAX_ATTEMPTS: u16 = 8;
const FIRST_DELAY_SECONDS: i64 = 30;
const TIMEOUT: Duration = Duration::from_secs(10);
/// Longer than a try, so that no other server sends the same delivery meanwhile.
const LEASE_SECONDS: u16 = 60;
const BATCH: u16 = 20;
/// The longest the deliverer sleeps, in case a notice got lost.
const FALLBACK: Duration = Duration::from_secs(60);
/// The shortest: rows another server is taking stay due a moment, and must not make it spin.
const NAP: Duration = Duration::from_secs(1);
pub const SECRET_PREFIX: &str = "whsec_";

/// Seals what must be read again, such as the secrets of webhooks, with `server.instance_key`.
#[derive(Clone)]
pub struct Seal(Arc<LessSafeKey>);

#[derive(Debug, thiserror::Error)]
#[error("server.instance_key must be 32 bytes in base64, such as the output of `openssl rand -base64 32`")]
pub struct BadKey;

impl Seal {
    pub fn new(base64: &str) -> Result<Self, BadKey> {
        let bytes = STANDARD.decode(base64.trim()).map_err(|_| BadKey)?;
        let key = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| BadKey)?;
        Ok(Self(Arc::new(LessSafeKey::new(key))))
    }

    /// A random nonce, then the sealed bytes and their tag.
    pub fn seal(&self, clear: &[u8]) -> Option<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).ok()?;
        let mut sealed = clear.to_vec();
        self.0.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut sealed).ok()?;
        Some([nonce.as_slice(), &sealed].concat())
    }

    /// `None`: sealed with another key, or changed.
    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, rest) = sealed.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut rest = rest.to_vec();
        Some(self.0.open_in_place(nonce, Aad::empty(), &mut rest).ok()?.to_vec())
    }
}

/// `t=<unix seconds>,v1=<hex of HMAC-SHA256(secret, "<t>.<body>")>`: the time stops a delivery from being sent again later.
pub fn signature(secret: &[u8], at: DateTime<Utc>, body: &[u8]) -> String {
    let t = at.timestamp();
    let signed = [t.to_string().as_bytes(), b".", body].concat();
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), &signed);
    format!("t={t},v1={}", hex::encode(tag.as_ref()))
}

/// The private ranges whoever runs the server lets webhooks reach (`server.webhook_private_networks`).
#[derive(Clone, Debug, Default)]
pub struct Allowed(Arc<[ipnet::IpNet]>);

impl Allowed {
    pub fn new(networks: &[ipnet::IpNet]) -> Self {
        Self(networks.into())
    }

    fn reaches(&self, ip: IpAddr) -> bool {
        is_public(ip) || self.0.iter().any(|network| network.contains(&ip))
    }
}

/// Why a URL is refused, or `None`. Names are checked again, with their addresses, at each delivery.
pub fn url_problem(url: &str) -> Option<&'static str> {
    webhook_url_problem(url, &Allowed::default())
}

/// `url_problem`, with the private ranges of the instance. For webhooks only: what else reads a URL stays public.
pub fn webhook_url_problem(url: &str, allowed: &Allowed) -> Option<&'static str> {
    let Ok(url) = Url::parse(url) else { return Some("Enter a full URL, starting with https://.") };
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return Some("Enter an http:// or https:// URL, without a user name or password.");
    }
    let private = match url.host() {
        None => return Some("Enter a full URL, starting with https://."),
        Some(url::Host::Ipv4(ip)) => !allowed.reaches(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !allowed.reaches(IpAddr::V6(ip)),
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            let local = name == "localhost"
                || [".localhost", ".local", ".internal", ".lan", ".home.arpa"].iter().any(|s| name.ends_with(s));
            // With ranges allowed, the resolver decides where a local name leads.
            local && allowed.0.is_empty()
        }
    };
    private.then_some("Bento does not send to an address of a private network.")
}

/// Reachable from the internet: not loopback, private, link-local, shared, reserved, documentation or multicast.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let [first, second, ..] = ip.segments();
            // NAT64 says where it goes in its last 32 bits.
            if first == 0x64 && second == 0xff9b {
                let [.., a, b, c, d] = ip.octets();
                return is_public_v4(Ipv4Addr::new(a, b, c, d));
            }
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first == 0x2001 && second == 0x0db8))
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b & 0xfe) == 18))
}

/// Resolves names as the system does, then keeps public addresses (and the allowed ranges) only: a name cannot lead into
/// the private network, whatever it says at the time of the delivery.
struct PublicOnly(Allowed);

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let allowed = self.0.clone();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|addr| allowed.reaches(addr.ip())).collect();
            if public.is_empty() {
                return Err("the address is in a private network".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// A client for URLs given by someone outside. `guard`: only to public addresses, whatever a name resolves to.
pub fn outside(guard: bool, agent: &str) -> reqwest::Result<Client> {
    client(guard.then(Allowed::default), agent)
}

fn client(guard: Option<Allowed>, agent: &str) -> reqwest::Result<Client> {
    // No proxy: it would resolve the name itself. No redirect: it could lead anywhere.
    let mut builder = Client::builder().redirect(Policy::none()).no_proxy().timeout(TIMEOUT).user_agent(agent);
    if let Some(allowed) = guard {
        builder = builder.dns_resolver(Arc::new(PublicOnly(allowed)));
    }
    builder.build()
}

/// Sends deliveries over HTTP.
pub struct Sender {
    client: Client,
    /// `None` in tests only, which listen on 127.0.0.1.
    guard: Option<Allowed>,
}

impl Sender {
    pub fn new(allowed: Allowed) -> reqwest::Result<Self> {
        Self::build(Some(allowed))
    }

    fn build(guard: Option<Allowed>) -> reqwest::Result<Self> {
        Ok(Self { client: client(guard.clone(), "Bento-Webhooks")?, guard })
    }

    /// One try. A 2xx answer is a delivery.
    pub async fn send(&self, seal: &Seal, due: &DueDelivery, now: DateTime<Utc>) -> Outcome {
        let attempts = due.attempts.saturating_add(1);
        let failed = |response_status: Option<u16>, error: String| Outcome {
            response_status,
            error: Some(error.chars().take(300).collect()),
            retry_at: retry_at(attempts, now),
        };
        if let Some(allowed) = &self.guard
            && let Some(problem) = webhook_url_problem(&due.url, allowed)
        {
            return Outcome { retry_at: None, ..failed(None, problem.to_owned()) };
        }
        let Some(secret) = seal.open(&due.sealed_secret) else {
            return Outcome {
                retry_at: None,
                ..failed(None, "The secret was sealed with another instance key.".into())
            };
        };
        let Ok(body) = serde_json::to_vec(&due.body) else { return failed(None, "Cannot write the body.".into()) };
        let request = self
            .client
            .post(&due.url)
            .header("Content-Type", "application/json")
            .header("Bento-Event", &due.event_name)
            .header("Bento-Delivery", due.id.to_string())
            .header("Bento-Signature", signature(&secret, now, &body))
            .body(body);
        match request.send().await {
            Ok(answer) if answer.status().is_success() => {
                Outcome { response_status: Some(answer.status().as_u16()), error: None, retry_at: None }
            }
            Ok(answer) => failed(Some(answer.status().as_u16()), format!("The server answered {}.", answer.status())),
            Err(e) => failed(None, reason(&e)),
        }
    }
}

/// The deepest cause says the most, such as "Connection refused", and never shows the secret.
fn reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "No answer within 10 seconds.".into();
    }
    let mut cause: &dyn std::error::Error = e;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    cause.to_string()
}

/// After `attempts` failed tries: 30 s, then twice longer each time. `None`: give up.
pub fn retry_at(attempts: u16, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if attempts >= MAX_ATTEMPTS {
        return None;
    }
    let delay = FIRST_DELAY_SECONDS.checked_shl(u32::from(attempts.saturating_sub(1)))?;
    now.checked_add_signed(TimeDelta::seconds(delay))
}

/// Sends what is due: when a delivery is queued, when the next one is due, and at least every minute.
pub async fn deliver(store: Arc<dyn WebhookStore>, sender: Sender, seal: Seal, mut heard: Receiver<Notice>) {
    loop {
        let wait = match store.take_due(BATCH, LEASE_SECONDS).await {
            Ok(due) => {
                let sent = due.iter().map(|due| async { (due.id, sender.send(&seal, due, Utc::now()).await) });
                for (id, outcome) in futures_util::future::join_all(sent).await {
                    if let Err(e) = store.record(id, &outcome).await {
                        tracing::error!(error = ?e, "cannot record a webhook delivery, it will be sent again");
                    }
                }
                if due.len() >= usize::from(BATCH) {
                    continue;
                }
                match store.next_due().await {
                    Ok(Some(at)) => at.signed_duration_since(Utc::now()).to_std().unwrap_or(NAP).clamp(NAP, FALLBACK),
                    Ok(None) => FALLBACK,
                    Err(e) => {
                        tracing::error!(error = ?e, "cannot read when the next webhook delivery is due");
                        FALLBACK
                    }
                }
            }
            Err(e) => {
                tracing::error!(error = ?e, "cannot read the webhook deliveries, next try in a minute");
                FALLBACK
            }
        };
        woken(&mut heard, wait).await;
    }
}

/// Waits until a delivery may have been queued, or for `wait` at most.
async fn woken(heard: &mut Receiver<Notice>, wait: Duration) {
    let wake = async {
        loop {
            match heard.recv().await {
                Ok(Notice::Deliveries | Notice::Missed) | Err(RecvError::Lagged(_)) => return,
                Err(RecvError::Closed) => std::future::pending().await,
                Ok(_) => {}
            }
        }
    };
    // Time up wakes it too.
    tokio::time::timeout(wait, wake).await.unwrap_or(());
}

#[cfg(test)]
mod tests {
    use actix_web::web::Bytes;
    use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
    use bento_domain::WebhookDeliveryId;
    use serde_json::json;
    use tokio::sync::mpsc;

    use super::*;

    fn seal() -> Seal {
        Seal::new(&STANDARD.encode([7u8; 32])).unwrap()
    }

    #[test]
    fn a_sealed_secret_opens_with_its_key_only() {
        let sealed = seal().seal(b"whsec_x").unwrap();
        assert_eq!(seal().open(&sealed).unwrap(), b"whsec_x");
        assert_ne!(seal().seal(b"whsec_x").unwrap(), sealed, "a nonce of its own");
        let other = Seal::new(&STANDARD.encode([8u8; 32])).unwrap();
        assert!(other.open(&sealed).is_none());
        assert!(seal().open(&sealed[..5]).is_none());
        assert!(Seal::new("short").is_err());
        assert!(Seal::new(&STANDARD.encode([1u8; 16])).is_err());
    }

    #[test]
    fn the_signature_covers_the_time_and_the_body() {
        let at = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        // echo -n '1700000000.{}' | openssl dgst -sha256 -hmac secret
        assert_eq!(
            signature(b"secret", at, b"{}"),
            "t=1700000000,v1=b8569b78799ff9e3cbff0fc2d63a33a2b57f3282abd07c37ae5e8e7d79a5f163"
        );
        assert_ne!(signature(b"secret", at, b"{}"), signature(b"secret", at, b"{ }"));
    }

    #[test]
    fn private_networks_are_refused() {
        for url in [
            "http://127.0.0.1/x",
            "http://10.1.2.3/",
            "http://192.168.1.1/",
            "http://172.16.0.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[64:ff9b::a00:1]/",
            "http://localhost:8080/",
            "http://db.internal/",
            "http://printer.local./",
        ] {
            assert!(url_problem(url).is_some(), "{url}");
        }
        for url in ["ftp://example.com/", "https://me:pw@example.com/", "example.com", "https://"] {
            assert!(url_problem(url).is_some(), "{url}");
        }
        for url in ["https://example.com/hook", "http://93.184.215.14:8080/", "https://[2606:4700::1111]/"] {
            assert_eq!(url_problem(url), None, "{url}");
        }
    }

    #[test]
    fn the_ranges_of_the_instance_open_to_webhooks_and_nothing_else() {
        let allowed = Allowed::new(&["10.0.0.0/24".parse().unwrap(), "fd00::/64".parse().unwrap()]);
        for url in ["http://10.0.0.7:8090/hooks", "http://[fd00::2]/", "http://bento-git.internal/", "http://git.lan/"]
        {
            assert_eq!(webhook_url_problem(url, &allowed), None, "{url}");
        }
        for url in
            ["http://10.0.1.7/", "http://169.254.169.254/latest/meta-data", "http://127.0.0.1/", "http://[fd01::1]/"]
        {
            assert!(webhook_url_problem(url, &allowed).is_some(), "{url}");
        }
        assert!(url_problem("http://10.0.0.7/").is_some(), "what is not a webhook stays public");
        assert!(url_problem("http://bento-git.internal/").is_some());
    }

    #[tokio::test]
    async fn the_deliverer_wakes_on_a_queued_delivery_or_when_time_is_up() {
        let (tell, mut heard) = tokio::sync::broadcast::channel(8);
        tell.send(Notice::Pending(bento_domain::MemberId::new())).unwrap();
        tell.send(Notice::Deliveries).unwrap();
        let long = Duration::from_secs(30);
        tokio::time::timeout(Duration::from_secs(5), woken(&mut heard, long)).await.expect("woken by the notice");
        let started = std::time::Instant::now();
        woken(&mut heard, Duration::from_millis(50)).await;
        assert!(started.elapsed() >= Duration::from_millis(50), "nothing told: waits");
        drop(tell);
        woken(&mut heard, Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn a_name_resolves_into_an_allowed_range_only() {
        let resolve = |allowed: Allowed| async move {
            PublicOnly(allowed).resolve("localhost".parse().unwrap()).await.map(|addrs| addrs.count())
        };
        assert!(resolve(Allowed::default()).await.is_err());
        let loopback = Allowed::new(&["127.0.0.0/8".parse().unwrap(), "::1/128".parse().unwrap()]);
        assert!(resolve(loopback).await.is_ok_and(|n| n > 0));
    }

    #[test]
    fn tries_wait_longer_each_time_then_stop() {
        let now = Utc::now();
        let waits: Vec<i64> = (1..MAX_ATTEMPTS).map(|n| (retry_at(n, now).unwrap() - now).num_seconds()).collect();
        assert_eq!(waits, [30, 60, 120, 240, 480, 960, 1920]);
        assert_eq!(retry_at(MAX_ATTEMPTS, now), None);
    }

    fn due(url: String) -> DueDelivery {
        DueDelivery {
            id: WebhookDeliveryId::new(),
            url,
            sealed_secret: seal().seal(b"whsec_test").unwrap(),
            event_name: "issue.created".into(),
            attempts: 0,
            body: json!({ "name": "issue.created" }),
        }
    }

    #[actix_web::test]
    async fn a_delivery_is_signed_and_a_failure_tried_again() {
        let (heard, mut hear) = mpsc::unbounded_channel();
        let server = HttpServer::new(move || {
            let heard = heard.clone();
            App::new().route(
                "/{answer}",
                web::post().to(move |req: HttpRequest, body: Bytes, answer: web::Path<u16>| {
                    let signed = req.headers().get("Bento-Signature").and_then(|v| v.to_str().ok()).map(str::to_owned);
                    let event = req.headers().get("Bento-Event").and_then(|v| v.to_str().ok()).map(str::to_owned);
                    heard.send((signed, event, body)).unwrap();
                    async move { HttpResponse::build(actix_web::http::StatusCode::from_u16(*answer).unwrap()).finish() }
                }),
            )
        })
        .bind(("127.0.0.1", 0))
        .unwrap();
        let port = server.addrs()[0].port();
        let running = server.run();
        let stop = running.handle();
        tokio::spawn(running);

        let now = Utc::now();
        let sender = Sender::build(None).unwrap();
        let ok = sender.send(&seal(), &due(format!("http://127.0.0.1:{port}/204")), now).await;
        assert_eq!(ok, Outcome { response_status: Some(204), error: None, retry_at: None });
        let (signed, event, body) = hear.recv().await.unwrap();
        assert_eq!(signed.unwrap(), signature(b"whsec_test", now, &body));
        assert_eq!(event.as_deref(), Some("issue.created"));
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap(), json!({ "name": "issue.created" }));

        let failed = sender.send(&seal(), &due(format!("http://127.0.0.1:{port}/500")), now).await;
        assert_eq!(failed.response_status, Some(500));
        assert_eq!(failed.retry_at, retry_at(1, now));
        stop.stop(true).await;

        // Nobody listens there any more.
        let mut last = due(format!("http://127.0.0.1:{port}/204"));
        last.attempts = MAX_ATTEMPTS - 1;
        let gone = sender.send(&seal(), &last, now).await;
        assert!(gone.error.is_some() && gone.retry_at.is_none(), "{gone:?}");

        let guarded = Sender::new(Allowed::default())
            .unwrap()
            .send(&seal(), &due(format!("http://127.0.0.1:{port}/204")), now)
            .await;
        assert_eq!(guarded.error.as_deref(), Some("Bento does not send to an address of a private network."));
        assert_eq!(guarded.retry_at, None);
    }
}
