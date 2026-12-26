//! `GET /metrics`, in the Prometheus text format. Off until `server.metrics_token` is set, then behind that token.
//! Written by hand: a few counters do not need a metrics crate (ADR-0023).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use actix_web::dev::{Service, ServiceRequest, ServiceResponse};
use actix_web::http::Method;
use actix_web::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use actix_web::web::Data;
use actix_web::{Error, HttpRequest, HttpResponse, get};
use aws_lc_rs::constant_time::verify_slices_are_equal;
use bento_domain::ports::DatabaseGauges;

use crate::Stores;

/// The token a scraper sends as `Authorization: Bearer …`. `None`: there is no `/metrics`.
pub struct Token(pub Option<String>);

/// (method, route template, status) → (requests, seconds). Templates, never paths: no ids in the labels.
type Requests = BTreeMap<(&'static str, String, u16), (u64, f64)>;

static REQUESTS: Mutex<Requests> = Mutex::new(BTreeMap::new());
static LIVE: AtomicU64 = AtomicU64::new(0);
static RECURRING_FIRED: AtomicU64 = AtomicU64::new(0);
static RECURRING_FAILED: AtomicU64 = AtomicU64::new(0);

/// One answered request. `route` is `None` when no route matched: those are counted together.
fn request(method: &Method, route: Option<String>, status: u16, took: Duration) {
    // Any token is a method: only the known ones get their own label.
    let method = match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        _ => "other",
    };
    let key = (method, route.unwrap_or_else(|| "unmatched".to_owned()), status);
    let mut requests = REQUESTS.lock().unwrap_or_else(PoisonError::into_inner);
    let (count, seconds) = requests.entry(key).or_default();
    *count = count.saturating_add(1);
    *seconds += took.as_secs_f64();
}

/// Middleware: counts each request under its route template, with how long it took.
pub fn track<S, B>(req: ServiceRequest, app: &S) -> impl Future<Output = Result<ServiceResponse<B>, Error>> + use<S, B>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
{
    let (method, route, start) = (req.method().clone(), req.match_pattern(), Instant::now());
    let answer = app.call(req);
    async move {
        let answer = answer.await?;
        request(&method, route, answer.status().as_u16(), start.elapsed());
        Ok(answer)
    }
}

/// Counts a live connection for as long as it is kept.
pub struct LiveConnection(());

impl LiveConnection {
    pub fn open() -> Self {
        LIVE.fetch_add(1, Ordering::Relaxed);
        Self(())
    }
}

impl Drop for LiveConnection {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn recurring_run(fired: bool) {
    let runs = if fired { &RECURRING_FIRED } else { &RECURRING_FAILED };
    runs.fetch_add(1, Ordering::Relaxed);
}

/// Metrics for Prometheus
#[get("/metrics")]
pub async fn scrape(req: HttpRequest, token: Data<Token>, stores: Data<Stores>) -> HttpResponse {
    let Some(expected) = &token.0 else { return HttpResponse::NotFound().finish() };
    let sent = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    if !sent.is_some_and(|sent| verify_slices_are_equal(sent.as_bytes(), expected.as_bytes()).is_ok()) {
        return HttpResponse::Unauthorized().insert_header((WWW_AUTHENTICATE, "Bearer")).finish();
    }
    let database = stores.instance.gauges().await.inspect_err(|e| tracing::warn!(error = ?e, "metrics: no database"));
    HttpResponse::Ok().content_type("text/plain; version=0.0.4; charset=utf-8").body(render(database.ok()))
}

fn render(database: Option<DatabaseGauges>) -> String {
    let mut out = String::new();
    let requests = REQUESTS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    out.push_str("# HELP bento_http_request_duration_seconds Answered HTTP requests, by route template, and the seconds they took.\n");
    out.push_str("# TYPE bento_http_request_duration_seconds summary\n");
    for ((method, route, status), (count, seconds)) in &requests {
        let labels = format!("method=\"{method}\",route=\"{}\",status=\"{status}\"", escape(route));
        out.push_str(&format!(
            "bento_http_request_duration_seconds_count{{{labels}}} {count}\nbento_http_request_duration_seconds_sum{{{labels}}} {seconds}\n"
        ));
    }
    out.push_str("# HELP bento_recurring_task_runs_total Recurring tasks fired on schedule, or that could not be.\n");
    out.push_str("# TYPE bento_recurring_task_runs_total counter\n");
    for (result, runs) in [("fired", &RECURRING_FIRED), ("failed", &RECURRING_FAILED)] {
        out.push_str(&format!(
            "bento_recurring_task_runs_total{{result=\"{result}\"}} {}\n",
            runs.load(Ordering::Relaxed)
        ));
    }
    gauge(
        &mut out,
        "bento_live_connections",
        "Open WebSockets of live changes.",
        vec![(String::new(), LIVE.load(Ordering::Relaxed))],
    );
    gauge(
        &mut out,
        "bento_database_up",
        "Whether the database answered this scrape.",
        vec![(String::new(), u64::from(database.is_some()))],
    );
    let Some(db) = database else { return out };
    let by_status = |rows: Vec<(String, i64)>| {
        rows.into_iter()
            .map(|(status, n)| (format!("status=\"{}\"", escape(&status)), u64::try_from(n).unwrap_or(0)))
            .collect()
    };
    gauge(
        &mut out,
        "bento_webhook_deliveries",
        "Webhook deliveries kept, by status: pending is waiting.",
        by_status(db.webhook_deliveries),
    );
    gauge(&mut out, "bento_agent_sessions", "Agent sessions kept, by status.", by_status(db.agent_sessions));
    gauge(
        &mut out,
        "bento_database_connections",
        "Connections of this server's database pool.",
        vec![
            ("state=\"idle\"".to_owned(), u64::from(db.idle_connections)),
            ("state=\"used\"".to_owned(), u64::from(db.connections.saturating_sub(db.idle_connections))),
        ],
    );
    out
}

/// A gauge, one line per set of labels (empty for none).
fn gauge(out: &mut String, name: &str, help: &str, rows: Vec<(String, u64)>) {
    out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} gauge\n"));
    for (labels, value) in rows {
        match labels.as_str() {
            "" => out.push_str(&format!("{name} {value}\n")),
            labels => out.push_str(&format!("{name}{{{labels}}} {value}\n")),
        }
    }
}

fn escape(label: &str) -> String {
    label.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}
