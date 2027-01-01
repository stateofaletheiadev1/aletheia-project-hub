//! `aletheia-cli contract` against a running node: compile the ABS Phase 0 probe with the real
//! Arno compiler, deploy it, call it to FINALIZED, read it back, and see a refused call stop
//! before signing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use aletheia_core::{Address, AssetId, NetworkKind, base16};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_node::{Node, NodeConfig};
use aletheia_rpc::Service;
use aletheia_storage::MemoryKvStore;
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
use serde_json::Value;

const PROBE: &str = include_str!("../../../abs/contracts/probe/AbsProbe.arno");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aletheia-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(rpc: SocketAddr, password_file: &Path, args: &[String]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_aletheia-cli"))
        .arg("--rpc")
        .arg(rpc.to_string())
        .args(args)
        .env("ALETHEIA_PASSWORD_FILE", password_file)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

async fn run(rpc: SocketAddr, password: &Path, args: &[&str]) -> (bool, String, String) {
    let password = password.to_path_buf();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    tokio::task::spawn_blocking(move || cli(rpc, &password, &args))
        .await
        .unwrap()
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_compiled_contract_deploys_and_is_called_through_the_cli() {
    let devnet = Devnet::new(3, 100 * ONE_AEY, 1_000 * ONE_ALNT);
    let dir = scratch("contract");
    let config = NodeConfig {
        data_dir: dir.join("node"),
        genesis: devnet.genesis.clone(),
        listen: "127.0.0.1:0".parse().unwrap(),
        peers: Vec::new(),
        node_key: Ed25519SigningKey::from_seed(&Secret::new([5; 32])),
        produce_every: Some(Duration::from_millis(100)),
        consensus_key: None,
        remote_signer: None,
        snapshots: aletheia_node::SnapshotPolicy::DISABLED,
        restore_snapshot: None,
        next_signer: None,
    };
    let node = Node::start(config, Arc::new(MemoryKvStore::new()))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rpc = listener.local_addr().unwrap();
    let server = tokio::spawn(aletheia_rpc::server::serve(
        listener,
        Service::new(node.rpc_backend()),
        1_000,
    ));
    let password = dir.join("password");
    std::fs::write(&password, "a long passphrase\n").unwrap();
    let keystore = dir.join("deployer.json");
    let k = keystore.to_str().unwrap().to_owned();

    // The probe, compiled by the real compiler.
    let source = aletheia_arno::SourceFile::new("AbsProbe.arno", PROBE);
    let package = aletheia_arno::compile(&source).expect("the probe compiles");
    let package_path = dir.join("AbsProbe.arnobc");
    std::fs::write(&package_path, &package).unwrap();
    let p = package_path.to_str().unwrap().to_owned();

    // A deployer key, funded with ALnT for fees.
    let (ok, out, err) = run(
        rpc,
        &password,
        &["--output", "json", "keys", "new", "--keystore", &k],
    )
    .await;
    assert!(ok, "{err}");
    let me_text = json(&out)["address"].as_str().unwrap().to_owned();
    let me = Address::parse(&me_text, NetworkKind::Devnet).unwrap();
    node.submit(devnet.transfer(0, 0, me, AssetId::ALNT, 500 * ONE_ALNT))
        .await
        .unwrap();
    let mut funded = false;
    for _ in 0..100 {
        let (_, out, _) = run(
            rpc,
            &password,
            &["--output", "json", "balance", &me_text, "--asset", "ALnT"],
        )
        .await;
        if out.contains("available") && json(&out)["available"] != "0" {
            funded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(funded, "the funding never finalized");
    let fees = ["--max-fee", "400000", "--eu-limit", "400000", "--yes"];

    // A file that is not a package is refused before anything is signed.
    let junk = dir.join("junk.arnobc");
    std::fs::write(&junk, b"junk").unwrap();
    let junk = junk.to_str().unwrap().to_owned();
    let (ok, _, err) = run(
        rpc,
        &password,
        &[
            "contract",
            "deploy",
            "--keystore",
            &k,
            "--package",
            &junk,
            "--yes",
        ],
    )
    .await;
    assert!(
        !ok && err.contains("not a package the chain accepts"),
        "{err}"
    );

    // So is one that could empty a vault of its coins (ADR-084). The compiler refuses the
    // source, so the reset is written into the compiled package.
    let mut reset = aletheia_vm::Package::from_bytes(
        &aletheia_arno::compile(&aletheia_arno::SourceFile::new(
            "Reset.arno",
            "contract Reset { version 0.1; uses Auth, Coins; private Vault of AEY safe; private UInt64 n;
            constructor(Signer caller) changes storage { safe = Vault.Empty; }
            public function f(Signer caller) changes storage { n = 1; } }",
        ))
        .expect("the contract compiles"),
    )
    .unwrap();
    let store = aletheia_vm::Instr::abx(aletheia_vm::Op::SStore, 0, 0).encode()[3];
    let at = reset
        .code
        .iter()
        .skip(3)
        .step_by(4)
        .position(|op| *op == store)
        .unwrap()
        * 4;
    reset.code[at..at + 4]
        .copy_from_slice(&aletheia_vm::Instr::abx(aletheia_vm::Op::VEmpty, 0, 0).encode());
    let reset_path = dir.join("Reset.arnobc");
    std::fs::write(&reset_path, reset.to_bytes()).unwrap();
    let reset_path = reset_path.to_str().unwrap().to_owned();
    let (ok, _, err) = run(
        rpc,
        &password,
        &[
            "contract",
            "deploy",
            "--keystore",
            &k,
            "--package",
            &reset_path,
            "--yes",
        ],
    )
    .await;
    assert!(
        !ok && err.contains("'safe' is set to empty outside the constructor"),
        "{err}"
    );

    // A format-2 package (Arno 0.2) passes the CLI's own check; this chain runs protocol
    // version 1, so the simulation refuses it and nothing is signed.
    let v2 = aletheia_arno::compile(&aletheia_arno::SourceFile::new(
        "Later.arno",
        "contract Later { version 0.2; uses Auth, Contracts;
            interface Peer { function ping(); }
            public function call(Signer caller, Address peer) calls contracts { Peer(peer).ping(); } }",
    ))
    .expect("the 0.2 contract compiles");
    let v2_path = dir.join("Later.arnobc");
    std::fs::write(&v2_path, &v2).unwrap();
    let v2_path = v2_path.to_str().unwrap().to_owned();
    let (ok, _, err) = run(
        rpc,
        &password,
        &[
            "--network",
            "devnet",
            "contract",
            "deploy",
            "--keystore",
            &k,
            "--package",
            &v2_path,
            "--max-fee",
            "400000",
            "--eu-limit",
            "400000",
            "--yes",
        ],
    )
    .await;
    assert!(
        !ok && err.contains("VM_VERIFY_FAILED; nothing was signed"),
        "the chain, not the CLI, refuses a format it does not run yet: {err}"
    );

    // Deploy.
    let mut args = vec![
        "--output",
        "json",
        "--network",
        "devnet",
        "contract",
        "deploy",
        "--keystore",
        &k,
        "--package",
        &p,
    ];
    args.extend(fees);
    let (ok, out, err) = run(rpc, &password, &args).await;
    assert!(ok, "{err}");
    let deployed = json(&out);
    assert_eq!(deployed["transaction"]["status"], "FINALIZED", "{deployed}");
    assert_eq!(
        deployed["transaction"]["receipt"]["status"], "SUCCESS",
        "{deployed}"
    );
    let address = deployed["address"].as_str().unwrap().to_owned();
    let code_hash = deployed["codeHash"].as_str().unwrap().to_owned();

    // The node reports the contract at the address the CLI derived, with the same code hash.
    let (ok, out, err) = run(
        rpc,
        &password,
        &["--output", "json", "contract", "show", &address],
    )
    .await;
    assert!(ok, "{err}");
    let shown = json(&out);
    assert_eq!(
        shown["codeHash"].as_str(),
        Some(code_hash.as_str()),
        "{shown}"
    );
    let names: Vec<&str> = shown["routines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    for routine in ["note", "totalOf", "grandTotal", "sequence", "digestOfTx"] {
        assert!(names.contains(&routine), "{shown}");
    }

    // Call `note(42)`: a UInt128 argument is 16 bytes little-endian.
    let forty_two = base16::encode(&42u128.to_le_bytes());
    let mut args = vec![
        "--output",
        "json",
        "contract",
        "call",
        "--keystore",
        &k,
        "--address",
        &address,
        "--routine",
        "note",
        "--args",
        &forty_two,
    ];
    args.extend(fees);
    let (ok, out, err) = run(rpc, &password, &args).await;
    assert!(ok, "{err}");
    let called = json(&out);
    assert_eq!(called["status"], "FINALIZED", "{called}");
    assert_eq!(called["receipt"]["status"], "SUCCESS", "{called}");

    // `note(0)` is refused by the contract: the simulation stops it before signing.
    let zero = base16::encode(&0u128.to_le_bytes());
    let mut args = vec![
        "contract",
        "call",
        "--keystore",
        &k,
        "--address",
        &address,
        "--routine",
        "note",
        "--args",
        &zero,
    ];
    args.extend(fees);
    let (ok, _, err) = run(rpc, &password, &args).await;
    assert!(
        !ok && err.contains("would fail on chain") && err.contains("nothing was signed"),
        "{err}"
    );

    server.abort();
    node.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
