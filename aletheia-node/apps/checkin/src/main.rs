//! `aletheia-checkin`: proof that a licensed checker node is online and in sync (ADR-084).
//!
//! ```text
//! # On the checker node, every few minutes (systemd timer, or --every-secs):
//! aletheia-checkin send --rpc 127.0.0.1:7781 --to http://checkin.example:7790 \
//!     --licence AGV-NODE-0001 --node-keystore /etc/aletheia/node-key.json \
//!     --password-file /etc/aletheia/node-key-password
//!
//! # On the State's collector, beside a node the State runs:
//! aletheia-checkin serve --listen 0.0.0.0:7790 --rpc 127.0.0.1:7781 \
//!     --licences /etc/aletheia-checkin/licences.toml --register /var/lib/aletheia-checkin/uptime.json
//! ```
//!
//! A check-in is the node's finalized height and block id, signed with its node key. The
//! collector accepts it only if the key holds a licence, the clock is close, and the block id
//! at that height equals the one the State's own node finalized, within a minute of its tip.
//!
//! Exit status: 0 success, 1 a check-in was refused or could not be sent, 64 usage,
//! 78 configuration.

mod chain;
mod collector;
mod message;
mod register;
mod server;

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use aletheia_core::base16;
use aletheia_crypto::{Ed25519SigningKey, Secret};
use clap::{Parser, Subcommand};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::chain::NodeRpc;
use crate::collector::Limits;
use crate::message::CheckIn;
use crate::register::{LicenceFile, UptimeRegister};

#[derive(Debug, Parser)]
#[command(name = "aletheia-checkin", version, about = "Checker node check-ins")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Sign this node's finalized tip and send it to the collector.
    Send {
        /// This node's RPC, host:port.
        #[arg(long, default_value = "127.0.0.1:7781")]
        rpc: String,
        /// The collector, http://host:port (an IP address).
        #[arg(long)]
        to: String,
        /// The licence this node runs under.
        #[arg(long)]
        licence: String,
        /// The node key in an encrypted keystore (as aletheiad uses it).
        #[arg(long, requires = "password_file", conflicts_with = "node_key_file")]
        node_keystore: Option<PathBuf>,
        #[arg(long)]
        password_file: Option<PathBuf>,
        /// Devnet and regtest only: the node key as 64 base16 digits in a file.
        #[arg(long)]
        node_key_file: Option<PathBuf>,
        /// Keep running and send every this many seconds (without a systemd timer).
        #[arg(long)]
        every_secs: Option<u64>,
    },
    /// Accept check-ins and serve the uptime register.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7790")]
        listen: SocketAddr,
        /// The State's own node, host:port, that check-ins are compared with.
        #[arg(long, default_value = "127.0.0.1:7781")]
        rpc: String,
        #[arg(long)]
        licences: PathBuf,
        #[arg(long)]
        register: PathBuf,
        /// Length of one uptime slot; nodes check in once per slot or more often.
        #[arg(long, default_value_t = 300)]
        slot_secs: u64,
        /// How far behind the State's node a checker may be and still count.
        #[arg(long, default_value_t = 120)]
        max_lag_blocks: u64,
    },
}

pub(crate) fn log(level: &str, message: &str) {
    let line = format!("aletheia-checkin {level} {message}\n");
    // A failed write to stderr has nowhere better to be reported.
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

fn say(text: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{text}");
}

fn load_key(
    keystore: Option<&Path>,
    password: Option<&Path>,
    plain: Option<&Path>,
) -> Result<Ed25519SigningKey, String> {
    match (keystore, password, plain) {
        (Some(keystore), Some(password), None) => {
            let seed = aletheia_wallet::keystore::open_with_password_file(keystore, password)
                .map_err(|e| format!("node key: {e}"))?;
            Ok(Ed25519SigningKey::from_seed(&seed))
        }
        (None, None, Some(path)) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let seed = base16::decode_fixed::<32>(text.trim())
                .map_err(|_| format!("{}: not 64 base16 digits", path.display()))?;
            Ok(Ed25519SigningKey::from_seed(&Secret::new(seed)))
        }
        _ => Err("give --node-keystore with --password-file, or --node-key-file".to_owned()),
    }
}

/// POSTs `body` to `http://host:port/api/v1/checkin` and returns the status code and JSON.
async fn post(to: &str, body: &str) -> Result<(u16, Value), String> {
    let address: SocketAddr = to
        .strip_prefix("http://")
        .unwrap_or(to)
        .trim_end_matches('/')
        .parse()
        .map_err(|_| format!("collector \"{to}\" is not http://ip:port"))?;
    let mut stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(address))
        .await
        .map_err(|_| format!("the collector at {address} did not answer in 10 s"))?
        .map_err(|e| format!("cannot reach the collector at {address}: {e}"))?;
    let request = format!(
        "POST /api/v1/checkin HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("sending to the collector: {e}"))?;
    let mut response = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(30),
        stream.take(64 * 1024).read_to_end(&mut response),
    )
    .await
    .map_err(|_| "the collector did not finish answering in 30 s".to_owned())?
    .map_err(|e| format!("reading from the collector: {e}"))?;
    let text = String::from_utf8_lossy(&response);
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let payload = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let json = serde_json::from_str(payload.trim()).unwrap_or(Value::Null);
    Ok((code, json))
}

async fn send_once(
    rpc: &NodeRpc,
    to: &str,
    licence: &str,
    key: &Ed25519SigningKey,
) -> Result<String, String> {
    let tip = rpc.tip().await.map_err(|e| format!("this node: {e}"))?;
    let check_in = CheckIn::signed(
        key,
        tip.chain_id,
        tip.height,
        tip.block_id,
        server::now_ms(),
        licence.to_owned(),
    );
    let body = serde_json::to_string(&check_in).map_err(|e| e.to_string())?;
    let (code, answer) = post(to, &body).await?;
    if answer.get("accepted").and_then(Value::as_bool) == Some(true) {
        Ok(format!(
            "check-in accepted: licence {licence}, height {}, {} blocks behind the State's node",
            check_in.height,
            answer.get("lagBlocks").and_then(Value::as_u64).unwrap_or(0)
        ))
    } else {
        Err(format!(
            "check-in refused (HTTP {code}): {}",
            answer
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("no reason given")
        ))
    }
}

async fn run(cli: Cli) -> ExitCode {
    match cli.command {
        Command::Send {
            rpc,
            to,
            licence,
            node_keystore,
            password_file,
            node_key_file,
            every_secs,
        } => {
            let key = match load_key(
                node_keystore.as_deref(),
                password_file.as_deref(),
                node_key_file.as_deref(),
            ) {
                Ok(k) => k,
                Err(e) => {
                    log("error", &e);
                    return ExitCode::from(78);
                }
            };
            let rpc = match NodeRpc::parse(&rpc) {
                Ok(r) => r,
                Err(e) => {
                    log("error", &e);
                    return ExitCode::from(64);
                }
            };
            say(&format!(
                "node key {}",
                base16::encode(&key.public_key().to_bytes())
            ));
            loop {
                let result = send_once(&rpc, &to, &licence, &key).await;
                match (&result, every_secs) {
                    (Ok(line), _) => say(line),
                    (Err(e), _) => log("error", e),
                }
                match every_secs {
                    None => {
                        return if result.is_ok() {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        };
                    }
                    Some(secs) => tokio::time::sleep(Duration::from_secs(secs.max(10))).await,
                }
            }
        }
        Command::Serve {
            listen,
            rpc,
            licences,
            register,
            slot_secs,
            max_lag_blocks,
        } => {
            let slot_ms = slot_secs.max(10).saturating_mul(1_000);
            let setup = (|| -> Result<_, String> {
                let licences = LicenceFile::load(&licences)?;
                let uptime = UptimeRegister::open(&register, slot_ms)?;
                let chain = NodeRpc::parse(&rpc)?;
                Ok((licences, uptime, chain))
            })();
            let (licence_file, uptime, chain) = match setup {
                Ok(s) => s,
                Err(e) => {
                    log("error", &e);
                    return ExitCode::from(78);
                }
            };
            let limits = Limits {
                max_lag_blocks,
                ..Limits::default()
            };
            log(
                "info",
                &format!(
                    "collector for chain {} with {} licences, slots of {slot_secs} s, listening on {listen}",
                    licence_file.chain_id,
                    licence_file.licences.len()
                ),
            );
            let collector = Arc::new(server::Collector::new(
                chain,
                licence_file,
                uptime,
                register,
                limits,
            ));
            let listener = match tokio::net::TcpListener::bind(listen).await {
                Ok(l) => l,
                Err(e) => {
                    log("error", &format!("cannot listen on {listen}: {e}"));
                    return ExitCode::from(78);
                }
            };
            let app = server::router(collector).into_make_service_with_connect_info::<SocketAddr>();
            let served = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await;
            match served {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    log("error", &format!("server stopped: {e}"));
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::from(64)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(run(cli)),
        Err(e) => {
            log("error", &format!("cannot start the runtime: {e}"));
            ExitCode::from(70)
        }
    }
}
