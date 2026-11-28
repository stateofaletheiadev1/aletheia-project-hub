//! Protocol time follows UTC on mainnet (ADR-078). A validator whose chain stopped long ago
//! (here: a genesis six days in the past, as Mainnet Beta's clock had fallen six days behind on
//! 2026-11-28) catches up with the slot clock on start, and the blocks it finalizes carry the
//! current time. A restart after downtime does the same.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::as_conversions,
    clippy::cast_possible_truncation
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aletheia_core::{Hash32, Height, NetworkIdentity, NetworkKind};
use aletheia_crypto::{BlsSecretKey, Ed25519SigningKey, Secret};
use aletheia_execution::{GenesisConfig, GenesisState};
use aletheia_node::{Node, NodeConfig};
use aletheia_storage::MemoryKvStore;

const WAIT: Duration = Duration::from_secs(120);
const SLOT_MS: u64 = 500;
const SIX_DAYS_MS: u64 = 6 * 24 * 3_600_000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("aletheia-slot-clock-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn consensus_key() -> BlsSecretKey {
    BlsSecretKey::from_key_material(&Secret::new([201; 32])).unwrap()
}

fn node_key() -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([150; 32]))
}

/// A one-validator mainnet-kind chain whose genesis was six days ago.
fn genesis(genesis_time_ms: u64) -> GenesisState {
    let pre = NetworkIdentity::new(
        aletheia_core::ChainId::new(7779),
        NetworkKind::Mainnet,
        Hash32::ZERO,
    );
    let key = consensus_key();
    let toml = format!(
        "[chain]\nchain_id = 7779\nnetwork = \"mainnet\"\nprotocol_version = 1\ngenesis_time_ms = {genesis_time_ms}\nslot_duration_ms = {SLOT_MS}\n\n[fees]\neu_price_aey = \"1000000000\"\neu_price_alnt = \"1\"\n\n[[validators]]\nconsensus_key = \"{}\"\nproof_of_possession = \"{}\"\nnode_key = \"{}\"\n",
        aletheia_core::base16::encode(&key.public_key().to_bytes()),
        aletheia_core::base16::encode(&key.prove_possession(&pre).to_bytes()),
        aletheia_core::base16::encode(&node_key().public_key().to_bytes()),
    );
    GenesisConfig::from_toml(&toml).unwrap().to_state().unwrap()
}

async fn start(
    data_dir: &std::path::Path,
    genesis: &GenesisState,
    store: Arc<MemoryKvStore>,
) -> Node {
    Node::start(
        NodeConfig {
            data_dir: data_dir.to_path_buf(),
            genesis: genesis.clone(),
            listen: "127.0.0.1:0".parse().unwrap(),
            peers: vec![],
            node_key: node_key(),
            produce_every: None,
            consensus_key: Some(consensus_key()),
            remote_signer: None,
            snapshots: aletheia_node::SnapshotPolicy::DISABLED,
            restore_snapshot: None,
            next_signer: None,
        },
        store,
    )
    .await
    .unwrap()
}

/// The protocol time of the newest finalized block, after waiting for `blocks` more.
async fn time_after(node: &mut Node, blocks: u64) -> u64 {
    let target = Height::new(node.tip().height.get() + blocks);
    let tip = node.wait_for_height(target, WAIT).await.unwrap();
    node.block_at(tip.height)
        .await
        .unwrap()
        .unwrap()
        .block
        .header
        .protocol_time_ms
}

#[tokio::test]
async fn a_validator_far_behind_the_clock_catches_up_and_stamps_the_current_time() {
    let genesis_time = now_ms() - SIX_DAYS_MS;
    let genesis = genesis(genesis_time);
    let data_dir = scratch("catch-up");
    let store = Arc::new(MemoryKvStore::new());
    let mut node = start(&data_dir, &genesis, store.clone()).await;

    let stamped = time_after(&mut node, 10).await;
    let now = now_ms();
    assert!(
        stamped + 90_000 >= now && stamped <= now + 2 * SLOT_MS,
        "the newest block is stamped {} ms from now (six days behind before the catch-up)",
        now as i64 - stamped as i64
    );
    node.shutdown().await.unwrap();

    // Down for a while, then back: the restart catches up again.
    tokio::time::sleep(Duration::from_secs(70)).await;
    let mut node = start(&data_dir, &genesis, store).await;
    let stamped = time_after(&mut node, 10).await;
    let now = now_ms();
    assert!(
        stamped + 90_000 >= now,
        "after the restart the newest block is stamped {} ms from now",
        now as i64 - stamped as i64
    );
    node.shutdown().await.unwrap();
}
