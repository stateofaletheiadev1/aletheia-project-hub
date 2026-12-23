//! The collector's HTTP side: `POST /api/v1/checkin`, `GET /api/v1/status` and a plain status
//! page at `/`. Run it behind a TLS proxy when it faces the internet; check-ins are signed, so
//! the proxy adds privacy, not integrity.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::collector::{ChainView, Limits, accept};
use crate::message::CheckIn;
use crate::register::{LicenceFile, UptimeRegister, uptime_bps};

/// The largest check-in body accepted.
const MAX_BODY_BYTES: usize = 4 * 1024;
/// Check-ins one address may send per minute (a node sends one every few minutes).
const PER_IP_PER_MINUTE: u32 = 30;
/// Addresses tracked by the rate limiter before it starts over.
const MAX_TRACKED_IPS: usize = 10_000;

pub(crate) struct Collector<C> {
    pub(crate) chain: C,
    pub(crate) licences: LicenceFile,
    pub(crate) register: Mutex<UptimeRegister>,
    pub(crate) register_path: PathBuf,
    pub(crate) limits: Limits,
    /// Online means a check-in within this many slots.
    pub(crate) online_slots: u64,
    rate: Mutex<HashMap<IpAddr, (u64, u32)>>,
}

impl<C> core::fmt::Debug for Collector<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Collector")
            .field("register_path", &self.register_path)
            .finish_non_exhaustive()
    }
}

impl<C: ChainView> Collector<C> {
    pub(crate) fn new(
        chain: C,
        licences: LicenceFile,
        register: UptimeRegister,
        register_path: PathBuf,
        limits: Limits,
    ) -> Collector<C> {
        Collector {
            chain,
            licences,
            register: Mutex::new(register),
            register_path,
            limits,
            online_slots: 2,
            rate: Mutex::new(HashMap::new()),
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

async fn allowed<C>(collector: &Collector<C>, ip: IpAddr, now_ms: u64) -> bool {
    let minute = now_ms.checked_div(60_000).unwrap_or(0);
    let mut rate = collector.rate.lock().await;
    if rate.len() >= MAX_TRACKED_IPS && !rate.contains_key(&ip) {
        rate.clear();
    }
    let entry = rate.entry(ip).or_insert((minute, 0));
    if entry.0 != minute {
        *entry = (minute, 0);
    }
    entry.1 = entry.1.saturating_add(1);
    entry.1 <= PER_IP_PER_MINUTE
}

async fn check_in<C: ChainView + 'static>(
    State(collector): State<Arc<Collector<C>>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Response {
    let now = now_ms();
    if !allowed(&collector, peer.ip(), now).await {
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            &json!({ "accepted": false, "reason": "too many check-ins from this address" }),
        );
    }
    let message: CheckIn = match serde_json::from_slice(&body) {
        Ok(m) => m,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({ "accepted": false, "reason": format!("not a check-in: {e}") }),
            );
        }
    };
    let mut register = collector.register.lock().await;
    let result = accept(
        &message,
        now,
        &collector.licences,
        &mut register,
        &collector.chain,
        collector.limits,
    )
    .await;
    match result {
        Ok(accepted) => {
            if let Err(e) = register.save(&collector.register_path) {
                crate::log("error", &format!("uptime register not saved: {e}"));
                return json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &json!({ "accepted": false, "reason": "the register could not be saved; retry" }),
                );
            }
            crate::log(
                "info",
                &format!(
                    "check-in accepted licence={} height={} lag={}",
                    accepted.licence, message.height, accepted.lag
                ),
            );
            json_response(
                StatusCode::OK,
                &json!({ "accepted": true, "licence": accepted.licence, "lagBlocks": accepted.lag }),
            )
        }
        Err(refusal) => {
            crate::log(
                "info",
                &format!("check-in refused from {}: {refusal}", peer.ip()),
            );
            json_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                &json!({ "accepted": false, "reason": refusal.to_string() }),
            )
        }
    }
}

/// One row of the status report.
fn rows<C>(collector: &Collector<C>, register: &UptimeRegister, now: u64) -> Vec<Value> {
    let now_slot = register.slot_of(now);
    collector
        .licences
        .licences
        .iter()
        .map(|licence| match register.nodes.get(&licence.node_key) {
            None => json!({
                "licence": licence.id, "label": licence.label, "nodeKey": licence.node_key,
                "status": "never", "uptimeBps": 0,
            }),
            Some(record) => {
                let online = now_slot.saturating_sub(record.last_slot) < collector.online_slots;
                json!({
                    "licence": licence.id, "label": licence.label, "nodeKey": licence.node_key,
                    "status": if online { "online" } else { "offline" },
                    "lastSeenMs": record.last_received_at_ms,
                    "height": record.last_height,
                    "blockId": record.last_block_id,
                    "uptimeBps": uptime_bps(record, now_slot),
                    "slotsSeen": record.slots_seen,
                })
            }
        })
        .collect()
}

async fn status<C: ChainView + 'static>(State(collector): State<Arc<Collector<C>>>) -> Response {
    let register = collector.register.lock().await;
    let now = now_ms();
    let rows = rows(&collector, &register, now);
    let online = rows.iter().filter(|r| r["status"] == "online").count();
    json_response(
        StatusCode::OK,
        &json!({
            "chainId": collector.licences.chain_id,
            "slotMs": register.slot_ms,
            "licences": rows.len(),
            "online": online,
            "nodes": rows,
            "generatedAtMs": now,
        }),
    )
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '&' => "&amp;".to_owned(),
            '"' => "&quot;".to_owned(),
            other => other.to_string(),
        })
        .collect()
}

fn percent(bps: u64) -> String {
    format!(
        "{}.{:02} %",
        bps.checked_div(100).unwrap_or(0),
        bps.checked_rem(100).unwrap_or(0)
    )
}

/// Seconds since `then_ms`, written for people.
fn ago(now_ms: u64, then_ms: u64) -> String {
    let secs = now_ms
        .saturating_sub(then_ms)
        .checked_div(1_000)
        .unwrap_or(0);
    match secs {
        0..=59 => format!("{secs} s ago"),
        60..=3_599 => format!("{} min ago", secs.checked_div(60).unwrap_or(0)),
        _ => format!("{} h ago", secs.checked_div(3_600).unwrap_or(0)),
    }
}

async fn page<C: ChainView + 'static>(State(collector): State<Arc<Collector<C>>>) -> Response {
    let register = collector.register.lock().await;
    let now = now_ms();
    let rows = rows(&collector, &register, now);
    let online = rows.iter().filter(|r| r["status"] == "online").count();
    let mut body = String::new();
    for row in &rows {
        let text = |name: &str| escape(row[name].as_str().unwrap_or(""));
        let key = text("nodeKey");
        let short = key.get(..12).unwrap_or(&key);
        let seen = row["lastSeenMs"]
            .as_u64()
            .map(|t| ago(now, t))
            .unwrap_or_else(|| "never".to_owned());
        let height = row["height"]
            .as_u64()
            .map(|h| h.to_string())
            .unwrap_or_default();
        body.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td class=\"mono\">{short}</td><td class=\"{status}\">{status}</td><td>{seen}</td><td class=\"num\">{height}</td><td class=\"num\">{}</td></tr>\n",
            text("licence"),
            text("label"),
            percent(row["uptimeBps"].as_u64().unwrap_or(0)),
            status = text("status"),
        ));
    }
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="refresh" content="30">
<title>Checker nodes: test register</title>
<style>
body {{ font-family: Manrope, system-ui, sans-serif; color: #15294A; background: #F4EEDF; margin: 2rem; }}
h1 {{ font-size: 1.4rem; margin: 0 0 .3rem; }}
p {{ margin: .2rem 0 1rem; }}
table {{ border-collapse: collapse; width: 100%; background: #fff; }}
th, td {{ text-align: left; padding: .45rem .7rem; border-bottom: 1px solid #e3dccb; font-size: .92rem; }}
th {{ font-weight: 600; }}
.num {{ text-align: right; font-variant-numeric: tabular-nums; }}
.mono {{ font-family: ui-monospace, monospace; }}
.online {{ color: #2F6B4F; font-weight: 600; }}
.offline {{ color: #9a3b2e; font-weight: 600; }}
.never {{ color: #777; }}
</style></head><body>
<h1>Checker nodes: test register</h1>
<p>Chain {chain}. {online} of {total} licensed nodes online. A node counts as online when its signed report of the chain matched the State's node in the last {window} minutes. Test chain only.</p>
<table><thead><tr><th>Licence</th><th>Label</th><th>Node key</th><th>Status</th><th>Last check-in</th><th class="num">Height</th><th class="num">Uptime</th></tr></thead>
<tbody>
{body}</tbody></table>
</body></html>
"#,
        chain = collector.licences.chain_id,
        total = rows.len(),
        window = register
            .slot_ms
            .saturating_mul(collector.online_slots)
            .checked_div(60_000)
            .unwrap_or(0),
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

pub(crate) fn router<C: ChainView + 'static>(collector: Arc<Collector<C>>) -> Router {
    Router::new()
        .route("/", get(page::<C>))
        .route("/api/v1/status", get(status::<C>))
        .route("/api/v1/checkin", post(check_in::<C>))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(collector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escaping_and_formatting() {
        assert_eq!(
            escape("<a href=\"x\">&"),
            "&lt;a href=&quot;x&quot;&gt;&amp;"
        );
        assert_eq!(percent(9_876), "98.76 %");
        assert_eq!(percent(5), "0.05 %");
        assert_eq!(ago(130_000, 10_000), "2 min ago");
        assert_eq!(ago(10_000, 10_000), "0 s ago");
    }
}
