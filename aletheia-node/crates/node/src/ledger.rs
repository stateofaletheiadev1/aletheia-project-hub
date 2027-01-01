//! The ledger: the finalize path and crash recovery (spec Sections 20, 24).
//!
//! Finalizing block `h` (Section 24.2 fsync policy):
//!
//! ```text
//! 1. WAL FINALIZE_BEGIN(h, hash)                          synced
//! 2. archive append                                       synced
//! 3. one KV batch: JMT nodes + values, receipts, tx and   synced
//!    block index, Meta last_finalized
//! 4. WAL FINALIZE_COMMITTED(h, hash)                      synced
//! ```
//!
//! Recovery (Section 24.3, single node): lock the directory, verify the WAL (torn tail
//! truncated, anything else refuses), read `last_finalized`, re-verify its archived block and
//! its JMT root, then reconcile an unfinished finalize: if the KV commit landed, record
//! FINALIZE_COMMITTED; if only the archive append landed, re-execute the archived block and
//! commit it; if neither, the block was never finalized here and consensus will deliver it
//! again. A node never continues from state it has not verified.
//!
//! Speculative execution (Section 19.3): under DSP a block is executed, voted on and built
//! upon before it is final. Its results are kept in memory, keyed by block hash, with the JMT
//! nodes it would write held in a batch. A child executes through a [`LayeredStore`] of the
//! base store and its uncommitted ancestors' batches. Finalizing re-applies the block to the
//! real store through the path above, so nothing speculative ever reaches disk unverified.
//!
//! Consensus safety data (Section 24.2) is a synced `SAFETY_DATA` WAL record, written before
//! the vote or timeout it authorizes is sent. Recovery restores the last one; every checkpoint
//! is followed by a fresh copy so pruning old segments can never lose it. A finality proof is
//! committed in the same KV batch as the block it finalizes.

use std::path::Path;

use aletheia_consensus::{FinalityProof, SafetyData};
use aletheia_core::block::Proposal;
use aletheia_core::{
    AceDecode, AceEncode, AceReader, AceWriter, AletheiaError, ErrorCode, Hash32, Height,
    NetworkIdentity,
};
use aletheia_execution::continuity::rules_for_height;
use aletheia_execution::model::{ValidatorRecord, validator_records_hash};
use aletheia_execution::{
    BlockContext, ExecutedBlock, GenesisState, Records, StatelessValidator, VerifiedTransaction,
    check_header_results, execute_block,
};
use aletheia_state::{JellyfishMerkleTree, StateKey, StateValue, StateView};
use aletheia_storage::archive::{ArchiveConfig, BlockArchive, index_entries};
use aletheia_storage::datadir::{DataDir, DataDirManifest, LastFinalized, StartupAction, decide};
use aletheia_storage::wal::{RecordType, Wal, WalConfig};
use aletheia_storage::{ColumnFamily, KvStore, LayeredStore, WriteBatch};

const META_LAST_FINALIZED: &[u8] = b"last_finalized";
/// Set once the account index covers every finalized transaction (ADR-064).
const META_ACCOUNT_INDEX: &[u8] = b"account_index_v1";

/// Account index (ADR-064): node-local, never hashed into state. Keys live in the `TxIndex`
/// column family beside the 32-byte transaction ids, told apart by length and a leading byte:
/// `b'a' || address(20) || height u64 BE || index u32 BE` (33 bytes) → the 32-byte tx id.
const ACCOUNT_INDEX_TAG: u8 = b'a';
const ACCOUNT_KEY_LEN: usize = 1 + 20 + 8 + 4;
/// Most entries one history read loads; older ones page from the cursor.
pub const ACCOUNT_HISTORY_SCAN: usize = 10_000;

/// The protocol version from which UInt128 constants of 2^127 or more load (ADR-082).
const WIDE_CONSTANTS_VERSION: u16 = 4;

/// Admission policy for protocol versions 1 to 3 (ADR-082), not a consensus rule. Under
/// those versions a UInt128 constant of 2^127 or more raises `VM_INTERNAL`, a fail-stop, when
/// it loads, so this node admits no deploy of a package holding one and no call to a deployed
/// contract holding one, and therefore never proposes either. Those versions have no
/// contract-to-contract calls, so a direct call is the only way to reach such code. Packages
/// that do not decode are left to the verifier.
fn refuse_wide_constants(
    records: &Records,
    view: &dyn StateView,
    payload: &aletheia_core::Payload,
) -> Result<(), AletheiaError> {
    let code = match payload {
        aletheia_core::Payload::ContractDeploy(deploy) => Some(deploy.package.clone()),
        aletheia_core::Payload::ContractCall(call) => {
            match records.contract_meta(view, &call.contract)? {
                Some(meta) => view
                    .get(&records.contract_code_key(&meta.code_hash))?
                    .map(|bytes| bytes.to_vec()),
                None => None,
            }
        }
        _ => None,
    };
    let Some(code) = code else {
        return Ok(());
    };
    let Ok(package) = aletheia_vm::Package::from_bytes(&code) else {
        return Ok(());
    };
    let wide = package
        .constants
        .iter()
        .any(|c| matches!(c, aletheia_vm::Constant::Int(v) if i128::try_from(*v).is_err()));
    if wide {
        return Err(AletheiaError::new(
            ErrorCode::VmVerifyFailed,
            "this node does not admit a contract with an integer constant of 2^127 or more              before protocol version 4 (ADR-082)"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Admission policy under every protocol version (ADR-084), not a consensus rule: this node
/// admits no deploy of a package that could set a vault to empty while it holds coins, and
/// therefore never proposes one. Blocks holding one stay valid, and calls to contracts already
/// on chain are admitted: they may be the only way to take coins out of their other vaults.
fn refuse_vault_resets(payload: &aletheia_core::Payload) -> Result<(), AletheiaError> {
    let aletheia_core::Payload::ContractDeploy(deploy) = payload else {
        return Ok(());
    };
    // A package that does not decode is left to the verifier.
    aletheia_vm::Package::from_bytes(&deploy.package)
        .map_or(Ok(()), |package| aletheia_vm::vaults_start_empty(&package))
}

fn account_key(
    address: &aletheia_core::Address,
    height: Height,
    index: u32,
) -> [u8; ACCOUNT_KEY_LEN] {
    let mut key = [0u8; ACCOUNT_KEY_LEN];
    key[0] = ACCOUNT_INDEX_TAG;
    key[1..21].copy_from_slice(address.as_bytes());
    key[21..29].copy_from_slice(&height.get().to_be_bytes());
    key[29..33].copy_from_slice(&index.to_be_bytes());
    key
}

/// The accounts a transaction touches: its sender and every transfer recipient.
fn touched_accounts(tx: &aletheia_core::tx::SignedTransaction) -> Vec<aletheia_core::Address> {
    use aletheia_core::tx::Payload;
    let mut out = vec![tx.body.sender];
    match &tx.body.payload {
        Payload::Transfer(leg) => out.push(leg.recipient),
        Payload::BatchTransfer(legs) => out.extend(legs.iter().map(|leg| leg.recipient)),
        _ => {}
    }
    out.sort();
    out.dedup();
    out
}

/// Set once the event index covers every finalized receipt (ADR-067).
const META_EVENT_INDEX: &[u8] = b"event_index_v1";
/// The first height this data directory holds blocks for, on a node started from a snapshot
/// (ADR-072); absent means genesis.
const META_HISTORY_FROM: &[u8] = b"history_from";
/// Present in a data directory while a snapshot restore is committing it.
const RESTORING_MARKER: &str = "RESTORING";

/// Event index (ADR-067): node-local, never hashed into state, in the `Events` column family.
/// `tag || subject || height u64 BE || index u32 BE || event u16 BE` → empty; the event itself
/// is read from the receipt. Tags: `e` emitter (20-byte subject), `y` event type and `t` topic
/// (32-byte subjects).
pub(crate) const EVENT_BY_EMITTER: u8 = b'e';
pub(crate) const EVENT_BY_TYPE: u8 = b'y';
pub(crate) const EVENT_BY_TOPIC: u8 = b't';
/// Most index entries one event read examines; further ones page from the cursor.
pub const EVENT_SCAN: usize = 10_000;

fn event_key(tag: u8, subject: &[u8], height: Height, index: u32, event: u16) -> Vec<u8> {
    let mut key = Vec::with_capacity(subject.len().saturating_add(15));
    key.push(tag);
    key.extend_from_slice(subject);
    key.extend_from_slice(&height.get().to_be_bytes());
    key.extend_from_slice(&index.to_be_bytes());
    key.extend_from_slice(&event.to_be_bytes());
    key
}

fn index_events(batch: &mut WriteBatch, height: Height, receipts: &[aletheia_execution::Receipt]) {
    for (index, receipt) in (0u32..).zip(receipts) {
        for (event_index, event) in (0u16..).zip(&receipt.events) {
            batch.put(
                ColumnFamily::Events,
                &event_key(
                    EVENT_BY_EMITTER,
                    event.emitter.as_bytes(),
                    height,
                    index,
                    event_index,
                ),
                &[],
            );
            batch.put(
                ColumnFamily::Events,
                &event_key(
                    EVENT_BY_TYPE,
                    event.event_type.as_bytes(),
                    height,
                    index,
                    event_index,
                ),
                &[],
            );
            let mut topics: Vec<&Hash32> = event.topics.iter().collect();
            topics.sort();
            topics.dedup();
            for topic in topics {
                batch.put(
                    ColumnFamily::Events,
                    &event_key(EVENT_BY_TOPIC, topic.as_bytes(), height, index, event_index),
                    &[],
                );
            }
        }
    }
}

fn index_accounts(batch: &mut WriteBatch, network: &NetworkIdentity, proposal: &Proposal) {
    let height = proposal.block.header.height;
    for (index, tx) in (0u32..).zip(&proposal.block.body.transactions) {
        let tx_id = tx.body.tx_id(network).hash();
        for address in touched_accounts(tx) {
            batch.put(
                ColumnFamily::TxIndex,
                &account_key(&address, height, index),
                tx_id.as_bytes(),
            );
        }
    }
}
const RELEASE: &str = concat!("aletheiad ", env!("CARGO_PKG_VERSION"));

/// Where a test may simulate a crash inside the finalize path.
#[cfg(feature = "fault-injection")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    AfterFinalizeBegin,
    AfterArchiveAppend,
    AfterKvCommit,
}

/// What recovery found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconciled {
    Clean,
    /// The KV commit had landed; FINALIZE_COMMITTED was recorded.
    CommitRecorded(Height),
    /// Only the archive append had landed; the block was re-executed and committed.
    ReExecuted(Height),
    /// Nothing durable beyond the WAL record; the block was not finalized here.
    Abandoned(Height),
}

fn finalize_payload(height: Height, hash: &Hash32) -> Vec<u8> {
    let mut out = AceWriter::new();
    height.encode(&mut out);
    hash.encode(&mut out);
    out.into_bytes()
}

fn parse_finalize_payload(payload: &[u8]) -> Result<(Height, Hash32), AletheiaError> {
    let mut reader = AceReader::new(payload);
    let parsed = (Height::decode(&mut reader)?, Hash32::decode(&mut reader)?);
    reader.finish()?;
    Ok(parsed)
}

fn receipt_key(height: Height, index: u32) -> [u8; 12] {
    let mut key = [0u8; 12];
    key[..8].copy_from_slice(&height.get().to_be_bytes());
    key[8..].copy_from_slice(&index.to_be_bytes());
    key
}

/// Reads committed state at one version.
struct VersionView<'a> {
    tree: JellyfishMerkleTree<'a>,
    version: u64,
}

impl StateView for VersionView<'_> {
    fn get(&self, key: &StateKey) -> Result<Option<StateValue>, AletheiaError> {
        self.tree.get(key, self.version)
    }
}

/// A block executed on a parent that is not final yet.
#[derive(Debug, Clone)]
struct Speculative {
    proposal: Proposal,
    executed: ExecutedBlock,
    /// The JMT nodes and values this block writes, read by its descendants.
    nodes: WriteBatch,
}

/// Where a new block attaches: the parent's height, hash and the protocol-time slot it was
/// built in.
#[derive(Debug, Clone, Copy)]
struct Parent {
    height: Height,
    hash: Hash32,
}

/// Where the consensus engine stands at the finalized tip (see [`Ledger::engine_epoch`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineEpoch {
    pub epoch: aletheia_core::Epoch,
    /// The epoch's set; `None` on a chain without validators (the devnet producer).
    pub records: Option<Vec<ValidatorRecord>>,
    /// The finalized hash the epoch's leader schedule is seeded with.
    pub seed_hash: Hash32,
    /// The finalized tip the engine resumes from, with the epoch's start round.
    pub root: aletheia_consensus::FinalizedTip,
}

/// Header fields chosen by consensus for a block this node builds.
#[derive(Debug, Clone)]
pub struct BuildParams {
    pub slot: aletheia_core::Slot,
    pub epoch: aletheia_core::Epoch,
    pub proposer: aletheia_core::ValidatorIndex,
    /// Certifies the parent; the parent is `parent_qc.block_hash`.
    pub parent_qc: aletheia_core::block::QuorumCertificate,
    pub timeout_cert: Option<aletheia_core::block::TimeoutCertificate>,
}

pub struct Ledger<S: KvStore> {
    datadir: DataDir,
    store: S,
    archive: BlockArchive,
    wal: Wal,
    network: NetworkIdentity,
    tip: LastFinalized,
    speculative: std::collections::BTreeMap<Hash32, Speculative>,
    /// The last safety data made durable, restored from the WAL at start-up.
    safety: Option<SafetyData>,
    /// The WAL segment that was current when the WAL was last compacted (ADR-077).
    compacted_at_segment: u64,
    #[cfg(feature = "fault-injection")]
    crash_at: Option<CrashPoint>,
}

impl<S: KvStore> core::fmt::Debug for Ledger<S> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Ledger")
            .field("network", &self.network)
            .field("tip", &self.tip)
            .finish_non_exhaustive()
    }
}

fn fail_stop(code: ErrorCode, detail: String) -> AletheiaError {
    AletheiaError::new(code, detail)
}

impl<S: KvStore> Ledger<S> {
    /// Creates a new data directory from genesis and commits height 0.
    pub fn init(root: &Path, genesis: &GenesisState, store: S) -> Result<Ledger<S>, AletheiaError> {
        let network = genesis.network();
        let datadir = DataDir::create(root, DataDirManifest::new(&network, RELEASE))?;
        let tree = JellyfishMerkleTree::new(&store, network);
        let mut batch = store.batch();
        let state_root = tree.apply(None, 0, &genesis.initial_changes()?, &mut batch)?;
        let header = genesis.header(state_root);
        let hash = header.block_hash(&network);
        let proposal = Proposal {
            block: aletheia_core::block::Block {
                header,
                body: aletheia_core::block::BlockBody {
                    transactions: Vec::new(),
                },
            },
            proposer_signature: [0; 96],
        };
        let mut archive = BlockArchive::open(
            &datadir.path("blocks"),
            network,
            ArchiveConfig::default(),
            None,
        )?;
        let location = archive.append(&proposal)?;
        index_entries(&mut batch, Height::GENESIS, &hash, location);
        let tip = LastFinalized {
            height: Height::GENESIS,
            hash,
            state_root,
        };
        batch.put(ColumnFamily::Meta, META_LAST_FINALIZED, &tip.to_ace_bytes());
        // A new chain's account index is complete from block 0.
        batch.put(
            ColumnFamily::Meta,
            META_ACCOUNT_INDEX,
            &tip.height.to_ace_bytes(),
        );
        store.write_sync(batch)?;
        let (mut wal, _) = Wal::open(&datadir.path("wal"), WalConfig::default())?;
        wal.append(
            RecordType::Checkpoint,
            &finalize_payload(tip.height, &tip.hash),
        )?;
        wal.sync()?;
        Ok(Ledger {
            datadir,
            store,
            archive,
            wal,
            network,
            tip,
            speculative: std::collections::BTreeMap::new(),
            safety: None,
            compacted_at_segment: u64::MAX,
            #[cfg(feature = "fault-injection")]
            crash_at: None,
        })
    }

    /// Creates a new data directory from a snapshot (ADR-072): the anchor and manifest are
    /// verified against the genesis file alone, the tree is rebuilt from the chunks and must
    /// reach the anchor block's state root, and the block, its proof, the tree and the tip are
    /// committed in one synced batch. History before the snapshot height is not on this node.
    pub fn init_from_snapshot(
        root: &Path,
        genesis: &GenesisState,
        store: S,
        snapshot: &Path,
    ) -> Result<Ledger<S>, AletheiaError> {
        let network = genesis.network();
        let manifest = aletheia_state::snapshot::read_manifest(snapshot)?;
        let anchor = crate::bootstrap::read_anchor(snapshot)?;
        let proof = crate::bootstrap::verify(genesis, &anchor, &manifest)?;
        if root.join("DATADIR").exists() {
            return Err(fail_stop(
                ErrorCode::StoIo,
                format!(
                    "{} already holds a data directory; a snapshot restores only into a new one",
                    root.display()
                ),
            ));
        }
        // Until the batch below lands, this directory is not a node's: say so on any start.
        let marker = root.join(RESTORING_MARKER);
        std::fs::create_dir_all(root)
            .and_then(|()| {
                std::fs::write(
                    &marker,
                    format!("restoring snapshot {}\n", snapshot.display()),
                )
            })
            .map_err(|e| fail_stop(ErrorCode::StoIo, format!("write {}: {e}", marker.display())))?;
        let datadir = DataDir::create(root, DataDirManifest::new(&network, RELEASE))?;
        let mut batch =
            aletheia_state::snapshot::restore_batch(&store, &network, snapshot, &manifest)?;
        let header = &anchor.block.block.header;
        let hash = header.block_hash(&network);
        let mut archive = BlockArchive::open(
            &datadir.path("blocks"),
            network,
            ArchiveConfig::default(),
            None,
        )?;
        let location = archive.append(&anchor.block)?;
        index_entries(&mut batch, header.height, &hash, location);
        batch.put(
            ColumnFamily::FinalityProofs,
            &header.height.get().to_be_bytes(),
            &proof.to_ace_bytes(),
        );
        let tip = LastFinalized {
            height: header.height,
            hash,
            state_root: header.state_root,
        };
        let from = header.height.to_ace_bytes();
        batch.put(ColumnFamily::Meta, META_LAST_FINALIZED, &tip.to_ace_bytes());
        batch.put(ColumnFamily::Meta, META_HISTORY_FROM, &from);
        // The indexes are complete from the snapshot height: there is nothing earlier here.
        batch.put(ColumnFamily::Meta, META_ACCOUNT_INDEX, &from);
        batch.put(ColumnFamily::Meta, META_EVENT_INDEX, &from);
        store.write_sync(batch)?;
        let (mut wal, _) = Wal::open(&datadir.path("wal"), WalConfig::default())?;
        wal.append(
            RecordType::Checkpoint,
            &finalize_payload(tip.height, &tip.hash),
        )?;
        wal.sync()?;
        std::fs::remove_file(&marker).map_err(|e| {
            fail_stop(
                ErrorCode::StoIo,
                format!("remove {}: {e}", marker.display()),
            )
        })?;
        let ledger = Ledger {
            datadir,
            store,
            archive,
            wal,
            network,
            tip,
            speculative: std::collections::BTreeMap::new(),
            safety: None,
            compacted_at_segment: u64::MAX,
            #[cfg(feature = "fault-injection")]
            crash_at: None,
        };
        ledger.verify_tip()?;
        Ok(ledger)
    }

    /// The first height this node holds blocks for: 0, or the snapshot it started from.
    pub fn history_from(&self) -> Result<Height, AletheiaError> {
        self.store
            .get(ColumnFamily::Meta, META_HISTORY_FROM)?
            .map(|bytes| {
                Height::from_ace_bytes(&bytes).map_err(|e| {
                    fail_stop(
                        ErrorCode::StoCorrupt,
                        format!("history_from marker: {}", e.detail()),
                    )
                })
            })
            .transpose()
            .map(|from| from.unwrap_or(Height::GENESIS))
    }

    /// What binds a snapshot of `height` to the chain (ADR-072): the finalized block there and
    /// every validator epoch change before it. `height` must carry a stored finality proof.
    pub fn snapshot_anchor(
        &self,
        height: Height,
    ) -> Result<(crate::bootstrap::SnapshotAnchor, FinalityProof), AletheiaError> {
        let unprovable = |what: &str| {
            AletheiaError::new(
                ErrorCode::StoCorrupt,
                format!("cannot prove a snapshot at height {height}: {what}"),
            )
        };
        let block = self
            .read_block(height)?
            .ok_or_else(|| unprovable("the block is not here"))?;
        let proof = self
            .finality_proof(height)?
            .ok_or_else(|| unprovable("no finality proof is stored there"))?;
        let links = crate::bootstrap::epoch_links(self, height.get())?;
        Ok((crate::bootstrap::SnapshotAnchor { block, links }, proof))
    }

    /// Opens an existing directory and recovers to a verified finalized tip.
    pub fn open(
        root: &Path,
        genesis: &GenesisState,
        store: S,
    ) -> Result<(Ledger<S>, Reconciled), AletheiaError> {
        let network = genesis.network();
        if root.join(RESTORING_MARKER).exists() {
            return Err(fail_stop(
                ErrorCode::StoCorrupt,
                format!(
                    "{} holds a snapshot restore that did not finish; delete the directory and restore again",
                    root.display()
                ),
            ));
        }
        let datadir = DataDir::open(root)?;
        match decide(
            datadir.manifest(),
            &network,
            aletheia_storage::datadir::BINARY_STORAGE_SCHEMA,
        )? {
            StartupAction::Recover | StartupAction::OpenNewer { .. } => {}
            StartupAction::Migrate { from, to } => {
                return Err(fail_stop(
                    ErrorCode::StoMigrationFailed,
                    format!(
                        "storage schema {from} needs migration to {to}; no steps are registered yet"
                    ),
                ));
            }
            StartupAction::ResumeMigration(migration) => {
                return Err(fail_stop(
                    ErrorCode::StoMigrationFailed,
                    format!(
                        "interrupted migration {}->{} must be resumed first",
                        migration.from, migration.to
                    ),
                ));
            }
        }
        // Step 7 (Section 24.3), folded as the WAL is read so recovery holds one segment at a
        // time (ADR-077): the last safety data, and the last FINALIZE_BEGIN without a matching
        // FINALIZE_COMMITTED.
        let mut safety: Option<SafetyData> = None;
        let mut open_finalize: Option<(Height, Hash32)> = None;
        let (wal, _) = Wal::open_with(&datadir.path("wal"), WalConfig::default(), |record| {
            match record.kind {
                RecordType::SafetyData => {
                    safety = Some(SafetyData::from_ace_bytes(&record.payload).map_err(|e| {
                        fail_stop(
                            ErrorCode::StoCorrupt,
                            format!("WAL safety data: {}", e.detail()),
                        )
                    })?);
                }
                RecordType::FinalizeBegin => {
                    open_finalize = Some(parse_finalize_payload(&record.payload)?)
                }
                RecordType::FinalizeCommitted => {
                    let committed = parse_finalize_payload(&record.payload)?;
                    if open_finalize == Some(committed) {
                        open_finalize = None;
                    }
                }
                _ => {}
            }
            Ok(())
        })?;

        let stored = store
            .get(ColumnFamily::Meta, META_LAST_FINALIZED)?
            .ok_or_else(|| {
                fail_stop(
                    ErrorCode::StoCorrupt,
                    "state database has no last_finalized marker".to_owned(),
                )
            })?;
        let tip = LastFinalized::from_ace_bytes(&stored).map_err(|e| {
            fail_stop(
                ErrorCode::StoCorrupt,
                format!("last_finalized marker: {}", e.detail()),
            )
        })?;
        // The archive must know which record is finalized before it decides what a torn tail is.
        let tip_location = store
            .get(
                ColumnFamily::BlockIndex,
                &aletheia_storage::archive::height_key(tip.height),
            )?
            .map(|bytes| aletheia_storage::archive::ArchiveLocation::from_ace_bytes(&bytes))
            .transpose()
            .map_err(|e| {
                fail_stop(
                    ErrorCode::StoCorrupt,
                    format!("block index entry: {}", e.detail()),
                )
            })?;
        let archive = BlockArchive::open(
            &datadir.path("blocks"),
            network,
            ArchiveConfig::default(),
            tip_location,
        )?;

        let mut ledger = Ledger {
            datadir,
            store,
            archive,
            wal,
            network,
            tip,
            speculative: std::collections::BTreeMap::new(),
            safety,
            compacted_at_segment: u64::MAX,
            #[cfg(feature = "fault-injection")]
            crash_at: None,
        };
        ledger.verify_tip()?;

        let reconciled = match open_finalize {
            None => Reconciled::Clean,
            Some((height, hash)) if height == ledger.tip.height && hash == ledger.tip.hash => {
                ledger.wal.append(
                    RecordType::FinalizeCommitted,
                    &finalize_payload(height, &hash),
                )?;
                Reconciled::CommitRecorded(height)
            }
            Some((height, hash)) if Some(height) == ledger.tip.height.next().ok() => {
                match ledger.archive.find(height)? {
                    Some(location) => {
                        let proposal = ledger.archive.read(location, height)?;
                        if proposal.block.header.block_hash(&network) != hash {
                            return Err(fail_stop(
                                ErrorCode::StoArchiveMismatch,
                                format!(
                                    "archived block at height {height} is not the one the WAL began finalizing"
                                ),
                            ));
                        }
                        let executed = ledger.execute(&proposal)?;
                        ledger.commit(&proposal, &executed, location, None)?;
                        Reconciled::ReExecuted(height)
                    }
                    None => {
                        ledger.wal.append(
                            RecordType::Checkpoint,
                            &finalize_payload(ledger.tip.height, &ledger.tip.hash),
                        )?;
                        if let Some(safety) = ledger.safety {
                            ledger
                                .wal
                                .append(RecordType::SafetyData, &safety.to_ace_bytes())?;
                        }
                        Reconciled::Abandoned(height)
                    }
                }
            }
            Some((height, _)) => {
                return Err(fail_stop(
                    ErrorCode::FinalizeOutOfOrder,
                    format!(
                        "WAL began finalizing height {height}, but the state database is at {}",
                        ledger.tip.height
                    ),
                ));
            }
        };
        ledger.wal.sync()?;
        ledger.compact_wal()?;
        ledger.backfill_account_index()?;
        ledger.backfill_event_index()?;
        Ok((ledger, reconciled))
    }

    /// Builds the account index for transactions finalized before it existed (ADR-064). Reads
    /// only the transaction index and the blocks that hold transactions, once per data
    /// directory; afterwards every commit maintains it.
    fn backfill_account_index(&mut self) -> Result<(), AletheiaError> {
        if self
            .store
            .get(ColumnFamily::Meta, META_ACCOUNT_INDEX)?
            .is_some()
        {
            return Ok(());
        }
        let mut positions: Vec<(Height, u32)> = Vec::new();
        let mut from: Vec<u8> = Vec::new();
        let to = [0xffu8; 34];
        loop {
            let page = self.store.range(ColumnFamily::TxIndex, &from, &to, 4_096)?;
            let Some((last, _)) = page.last() else { break };
            let mut next = last.clone();
            next.push(0);
            for (key, value) in &page {
                if key.len() != 32 {
                    continue;
                }
                let height = value.get(..8).and_then(|b| Height::from_ace_bytes(b).ok());
                let index = value
                    .get(8..12)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .map(u32::from_le_bytes);
                if let (Some(height), Some(index)) = (height, index) {
                    positions.push((height, index));
                }
            }
            if page.len() < 4_096 {
                break;
            }
            from = next;
        }
        positions.sort();
        positions.dedup_by_key(|(height, _)| *height);
        let mut batch = self.store.batch();
        for (height, _) in positions {
            if let Some(proposal) = self.read_block(height)? {
                index_accounts(&mut batch, &self.network, &proposal);
            }
        }
        batch.put(
            ColumnFamily::Meta,
            META_ACCOUNT_INDEX,
            &self.tip.height.to_ace_bytes(),
        );
        self.store.write_sync(batch)
    }

    /// Builds the event index from the receipts finalized before it existed (ADR-067), once
    /// per data directory; afterwards every commit maintains it.
    fn backfill_event_index(&mut self) -> Result<(), AletheiaError> {
        if self
            .store
            .get(ColumnFamily::Meta, META_EVENT_INDEX)?
            .is_some()
        {
            return Ok(());
        }
        let mut batch = self.store.batch();
        let mut from: Vec<u8> = Vec::new();
        let to = [0xffu8; 13];
        loop {
            let page = self
                .store
                .range(ColumnFamily::Receipts, &from, &to, 4_096)?;
            let Some((last, _)) = page.last() else { break };
            let mut next = last.clone();
            next.push(0);
            for (key, value) in &page {
                let height = key
                    .get(..8)
                    .and_then(|b| <[u8; 8]>::try_from(b).ok())
                    .map(u64::from_be_bytes);
                let index = key
                    .get(8..12)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .map(u32::from_be_bytes);
                let (Some(height), Some(index)) = (height, index) else {
                    return Err(fail_stop(ErrorCode::StoCorrupt, "receipt key".to_owned()));
                };
                let receipt = aletheia_execution::Receipt::from_ace_bytes(value).map_err(|e| {
                    fail_stop(
                        ErrorCode::StoCorrupt,
                        format!("receipt at {height}/{index}: {}", e.detail()),
                    )
                })?;
                for (event_index, event) in (0u16..).zip(&receipt.events) {
                    let height = Height::new(height);
                    batch.put(
                        ColumnFamily::Events,
                        &event_key(
                            EVENT_BY_EMITTER,
                            event.emitter.as_bytes(),
                            height,
                            index,
                            event_index,
                        ),
                        &[],
                    );
                    batch.put(
                        ColumnFamily::Events,
                        &event_key(
                            EVENT_BY_TYPE,
                            event.event_type.as_bytes(),
                            height,
                            index,
                            event_index,
                        ),
                        &[],
                    );
                    for topic in &event.topics {
                        batch.put(
                            ColumnFamily::Events,
                            &event_key(
                                EVENT_BY_TOPIC,
                                topic.as_bytes(),
                                height,
                                index,
                                event_index,
                            ),
                            &[],
                        );
                    }
                }
            }
            if page.len() < 4_096 {
                break;
            }
            from = next;
        }
        batch.put(
            ColumnFamily::Meta,
            META_EVENT_INDEX,
            &self.tip.height.to_ace_bytes(),
        );
        self.store.write_sync(batch)
    }

    /// Steps 5 and 6: the tip's archived block hashes to the recorded hash and the JMT root at
    /// its height equals the recorded state root.
    fn verify_tip(&self) -> Result<(), AletheiaError> {
        let height = self.tip.height;
        let location = self
            .store
            .get(
                ColumnFamily::BlockIndex,
                &aletheia_storage::archive::height_key(height),
            )?
            .ok_or_else(|| {
                fail_stop(
                    ErrorCode::StoCorrupt,
                    format!("block index has no entry for finalized height {height}"),
                )
            })?;
        let location = aletheia_storage::archive::ArchiveLocation::from_ace_bytes(&location)
            .map_err(|e| {
                fail_stop(
                    ErrorCode::StoCorrupt,
                    format!("block index entry: {}", e.detail()),
                )
            })?;
        let proposal = self.archive.read(location, height)?;
        if proposal.block.header.block_hash(&self.network) != self.tip.hash
            || proposal.block.header.state_root != self.tip.state_root
        {
            return Err(fail_stop(
                ErrorCode::StoArchiveMismatch,
                format!(
                    "archived block at finalized height {height} disagrees with last_finalized"
                ),
            ));
        }
        let root = JellyfishMerkleTree::new(&self.store, self.network).root_hash(height.get())?;
        if root != self.tip.state_root {
            return Err(fail_stop(
                ErrorCode::StoCorrupt,
                format!(
                    "JMT root at height {height} is {root}, last_finalized says {}",
                    self.tip.state_root
                ),
            ));
        }
        self.verify_supply()
    }

    /// Finalized supply ledgers satisfy I1-I8 (Section 18.4). A violation here should be
    /// impossible, since every block was checked before it was finalized, so it is a
    /// fail-stop and the node never repairs balances itself.
    fn verify_supply(&self) -> Result<(), AletheiaError> {
        let records = Records::new(self.network);
        let view = self.tip_view();
        for asset in [aletheia_core::AssetId::AEY, aletheia_core::AssetId::ALNT] {
            if let Some(ledger) = records.supply_ledger(&view, asset)? {
                ledger.check(asset).map_err(|error| {
                    fail_stop(
                        ErrorCode::MonetaryInvariantViolatedFinalized,
                        format!(
                            "finalized state at height {}: {}",
                            self.tip.height,
                            error.detail()
                        ),
                    )
                })?;
            }
        }
        Ok(())
    }

    pub fn tip(&self) -> LastFinalized {
        self.tip
    }

    pub fn network(&self) -> &NetworkIdentity {
        &self.network
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    #[cfg(feature = "fault-injection")]
    pub fn crash_at(&mut self, point: CrashPoint) {
        self.crash_at = Some(point);
    }

    #[cfg(feature = "fault-injection")]
    fn maybe_crash(&self, point: CrashPoint) -> Result<(), AletheiaError> {
        if self.crash_at == Some(point) {
            return Err(AletheiaError::new(
                ErrorCode::StoIo,
                format!("simulated crash {point:?}"),
            ));
        }
        Ok(())
    }

    /// The uncommitted ancestors of `parent` (inclusive), oldest first, ending at the tip.
    /// `None` when `parent` is neither the tip nor a block speculatively executed on it.
    fn lineage(&self, parent: &Hash32) -> Option<(Parent, Vec<&Speculative>)> {
        let mut chain = Vec::new();
        let mut cursor = *parent;
        while cursor != self.tip.hash {
            let block = self.speculative.get(&cursor)?;
            chain.push(block);
            cursor = block.proposal.block.header.parent_hash;
        }
        chain.reverse();
        let attach = match chain.last() {
            Some(last) => Parent {
                height: last.proposal.block.header.height,
                hash: *parent,
            },
            None => Parent {
                height: self.tip.height,
                hash: self.tip.hash,
            },
        };
        Some((attach, chain))
    }

    /// Validator path: stateless checks, re-execution on the parent's state, header
    /// comparison. Returns the result and the JMT writes it implies.
    fn execute_on(
        &self,
        store: &dyn KvStore,
        parent: Parent,
        proposal: &Proposal,
    ) -> Result<(ExecutedBlock, WriteBatch), AletheiaError> {
        let header = &proposal.block.header;
        if header.height != parent.height.next()? || header.parent_hash != parent.hash {
            return Err(fail_stop(
                ErrorCode::BlkParentMismatch,
                format!(
                    "block at height {} does not extend height {} ({})",
                    header.height, parent.height, parent.hash
                ),
            ));
        }
        let records = Records::new(self.network);
        let view = VersionView {
            tree: JellyfishMerkleTree::new(store, self.network),
            version: parent.height.get(),
        };
        let (rules, entry) = rules_for_height(&records, &view, header.height)?;
        if header.version.get() != entry.protocol_version {
            return Err(fail_stop(
                ErrorCode::BlkVersionMismatch,
                format!(
                    "header version {} at height {}; schedule says {}",
                    header.version, header.height, entry.protocol_version
                ),
            ));
        }
        let timing = records.chain_timing(&view)?;
        if header.protocol_time_ms != timing.protocol_time_ms(header.slot)? {
            return Err(fail_stop(
                ErrorCode::BlkTimeMismatch,
                format!(
                    "protocol time {} does not match slot {}",
                    header.protocol_time_ms, header.slot
                ),
            ));
        }
        let set_hash = self.validator_set_hash(&view, header.epoch)?;
        if header.validator_set_hash != set_hash {
            return Err(fail_stop(
                ErrorCode::BlkValidatorSetMismatch,
                format!(
                    "block at height {} commits to validator set {}, state has {set_hash}",
                    header.height, header.validator_set_hash
                ),
            ));
        }
        let validator = StatelessValidator::new(self.network, rules);
        let verified = proposal
            .block
            .body
            .transactions
            .iter()
            .map(|tx| validator.validate(&tx.to_ace_bytes()))
            .collect::<Result<Vec<_>, _>>()?;
        let ctx = BlockContext {
            height: header.height,
            slot: header.slot,
            epoch: header.epoch,
            protocol_time_ms: header.protocol_time_ms,
            proposer: header.proposer,
            parent_hash: header.parent_hash,
            protocol_version: header.version,
            parent_signers: aletheia_execution::context::Signers::from_bitmap(
                &header.parent_qc.signers,
            ),
        };
        let executed = execute_block(rules, &records, &view, &ctx, &verified)?;
        let mut nodes = WriteBatch::new();
        let state_root = JellyfishMerkleTree::new(store, self.network).apply(
            Some(parent.height.get()),
            header.height.get(),
            &executed.changes,
            &mut nodes,
        )?;
        check_header_results(&self.network, header, &executed, &state_root)?;
        // The next set: the same one unless this block closed the epoch (ADR-069).
        let next_hash = self.next_set_hash(header.epoch, set_hash, &executed)?;
        if header.next_validator_set_hash != next_hash {
            return Err(fail_stop(
                ErrorCode::BlkValidatorSetMismatch,
                format!(
                    "block at height {} commits to next validator set {}, execution gives {next_hash}",
                    header.height, header.next_validator_set_hash
                ),
            ));
        }
        Ok((executed, nodes))
    }

    /// `next_validator_set_hash`: the set of `epoch + 1` when the block closed `epoch`,
    /// otherwise `set_hash` unchanged.
    fn next_set_hash(
        &self,
        epoch: aletheia_core::Epoch,
        set_hash: Hash32,
        executed: &ExecutedBlock,
    ) -> Result<Hash32, AletheiaError> {
        match &executed.next_validator_set {
            None => Ok(set_hash),
            Some(members) => {
                let next =
                    aletheia_core::Epoch::new(epoch.get().checked_add(1).ok_or_else(|| {
                        AletheiaError::new(
                            ErrorCode::ArithmeticOverflow,
                            "validator epoch overflows".to_owned(),
                        )
                    })?);
                Ok(validator_records_hash(&self.network, next, members))
            }
        }
    }

    /// `validator_set_hash` for `epoch` as state records it; zero for a chain without
    /// validators (the devnet producer).
    fn validator_set_hash(
        &self,
        view: &dyn StateView,
        epoch: aletheia_core::Epoch,
    ) -> Result<Hash32, AletheiaError> {
        Ok(Records::new(self.network)
            .validator_set(view, epoch.get())?
            .map_or(Hash32::ZERO, |members| {
                validator_records_hash(&self.network, epoch, &members)
            }))
    }

    /// Validator path on the finalized tip.
    pub fn execute(&self, proposal: &Proposal) -> Result<ExecutedBlock, AletheiaError> {
        let parent = Parent {
            height: self.tip.height,
            hash: self.tip.hash,
        };
        self.execute_on(&self.store, parent, proposal)
            .map(|(executed, _)| executed)
    }

    /// Executes a block on its parent, which may itself be speculative, and keeps the result
    /// for finalization and for descendants. An unknown parent is an ordinary error: consensus
    /// only hands out blocks whose ancestors it holds, so this means they diverged.
    pub fn execute_speculative(&mut self, proposal: &Proposal) -> Result<(), AletheiaError> {
        let hash = proposal.block.header.block_hash(&self.network);
        if self.speculative.contains_key(&hash) {
            return Ok(());
        }
        let parent_hash = proposal.block.header.parent_hash;
        let (parent, chain) = self.lineage(&parent_hash).ok_or_else(|| {
            AletheiaError::new(
                ErrorCode::BlkParentMismatch,
                format!("block {hash} extends {parent_hash}, which this node has not executed"),
            )
        })?;
        let layered = LayeredStore::new(&self.store, chain.iter().map(|b| &b.nodes).collect());
        let (executed, nodes) = self.execute_on(&layered, parent, proposal)?;
        self.speculative.insert(
            hash,
            Speculative {
                proposal: proposal.clone(),
                executed,
                nodes,
            },
        );
        Ok(())
    }

    /// Finalizes a block executed with [`Ledger::execute_speculative`]; it must extend the
    /// tip. `proof` is stored with it (consensus passes it for the last block of each finalized
    /// run). Speculative blocks that no longer descend from the new tip are dropped.
    pub fn finalize_speculative(
        &mut self,
        hash: &Hash32,
        proof: Option<&FinalityProof>,
    ) -> Result<(), AletheiaError> {
        let block = self.speculative.remove(hash).ok_or_else(|| {
            fail_stop(
                ErrorCode::FinalizeParentMismatch,
                format!("consensus finalized {hash}, which this node never executed"),
            )
        })?;
        self.finalize_with_proof(&block.proposal, &block.executed, proof)?;
        self.prune_speculative();
        Ok(())
    }

    fn prune_speculative(&mut self) {
        let tip = self.tip;
        self.speculative
            .retain(|_, block| block.proposal.block.header.height > tip.height);
        loop {
            let orphaned: Vec<Hash32> = self
                .speculative
                .iter()
                .filter(|(_, block)| {
                    let parent = block.proposal.block.header.parent_hash;
                    parent != tip.hash && !self.speculative.contains_key(&parent)
                })
                .map(|(hash, _)| *hash)
                .collect();
            if orphaned.is_empty() {
                break;
            }
            for hash in orphaned {
                self.speculative.remove(&hash);
            }
        }
    }

    /// Blocks executed but not final.
    pub fn speculative_len(&self) -> usize {
        self.speculative.len()
    }

    /// Finalizes a block that [`Ledger::execute`] accepted.
    pub fn finalize(
        &mut self,
        proposal: &Proposal,
        executed: &ExecutedBlock,
    ) -> Result<(), AletheiaError> {
        self.finalize_with_proof(proposal, executed, None)
    }

    /// Finalizes and, under consensus, commits the block's finality proof with it.
    fn finalize_with_proof(
        &mut self,
        proposal: &Proposal,
        executed: &ExecutedBlock,
        proof: Option<&FinalityProof>,
    ) -> Result<(), AletheiaError> {
        let header = &proposal.block.header;
        if header.height != self.tip.height.next()? {
            return Err(fail_stop(
                ErrorCode::FinalizeOutOfOrder,
                format!(
                    "finalize height {} after {}",
                    header.height, self.tip.height
                ),
            ));
        }
        if header.parent_hash != self.tip.hash {
            return Err(fail_stop(
                ErrorCode::FinalizeParentMismatch,
                format!("block {} does not extend {}", header.height, self.tip.hash),
            ));
        }
        let hash = header.block_hash(&self.network);
        self.wal.append(
            RecordType::FinalizeBegin,
            &finalize_payload(header.height, &hash),
        )?;
        #[cfg(feature = "fault-injection")]
        self.maybe_crash(CrashPoint::AfterFinalizeBegin)?;
        let location = self.archive.append(proposal)?;
        #[cfg(feature = "fault-injection")]
        self.maybe_crash(CrashPoint::AfterArchiveAppend)?;
        self.commit(proposal, executed, location, proof)
    }

    fn commit(
        &mut self,
        proposal: &Proposal,
        executed: &ExecutedBlock,
        location: aletheia_storage::archive::ArchiveLocation,
        proof: Option<&FinalityProof>,
    ) -> Result<(), AletheiaError> {
        let header = &proposal.block.header;
        let hash = header.block_hash(&self.network);
        let mut batch = self.store.batch();
        if let Some(proof) = proof {
            batch.put(
                ColumnFamily::FinalityProofs,
                &header.height.get().to_be_bytes(),
                &proof.to_ace_bytes(),
            );
        }
        let state_root = JellyfishMerkleTree::new(&self.store, self.network).apply(
            Some(self.tip.height.get()),
            header.height.get(),
            &executed.changes,
            &mut batch,
        )?;
        if state_root != header.state_root {
            return Err(fail_stop(
                ErrorCode::FinalizeStateDiverged,
                format!(
                    "height {}: computed state root {state_root}, header {}",
                    header.height, header.state_root
                ),
            ));
        }
        for (index, receipt) in (0u32..).zip(&executed.receipts) {
            batch.put(
                ColumnFamily::Receipts,
                &receipt_key(header.height, index),
                &receipt.to_ace_bytes(),
            );
            let mut position = header.height.to_ace_bytes();
            position.extend_from_slice(&index.to_le_bytes());
            batch.put(ColumnFamily::TxIndex, receipt.tx_id.as_bytes(), &position);
        }
        index_entries(&mut batch, header.height, &hash, location);
        index_accounts(&mut batch, &self.network, proposal);
        index_events(&mut batch, header.height, &executed.receipts);
        let tip = LastFinalized {
            height: header.height,
            hash,
            state_root,
        };
        batch.put(ColumnFamily::Meta, META_LAST_FINALIZED, &tip.to_ace_bytes());
        self.store.write_sync(batch)?;
        #[cfg(feature = "fault-injection")]
        self.maybe_crash(CrashPoint::AfterKvCommit)?;
        self.wal.append(
            RecordType::FinalizeCommitted,
            &finalize_payload(header.height, &hash),
        )?;
        self.tip = tip;
        if self.wal.segment_seq() != self.compacted_at_segment {
            self.compact_wal()?;
        }
        Ok(())
    }

    /// Keeps the WAL to the few segments recovery can need (ADR-077). The tip is durable in the
    /// state database, so a checkpoint at it is valid; the current safety data is written again
    /// after the checkpoint, so it is never among the records pruned. Segments whose records
    /// all precede the checkpoint are deleted, keeping at least two. Runs at start-up and once
    /// each time the WAL moves to a new segment.
    fn compact_wal(&mut self) -> Result<(), AletheiaError> {
        let checkpoint = self.wal.append(
            RecordType::Checkpoint,
            &finalize_payload(self.tip.height, &self.tip.hash),
        )?;
        if let Some(safety) = self.safety {
            self.wal
                .append(RecordType::SafetyData, &safety.to_ace_bytes())?;
        }
        self.wal.sync()?;
        self.wal.prune_before(checkpoint)?;
        self.compacted_at_segment = self.wal.segment_seq();
        Ok(())
    }

    fn tip_view(&self) -> VersionView<'_> {
        VersionView {
            tree: JellyfishMerkleTree::new(&self.store, self.network),
            version: self.tip.height.get(),
        }
    }

    /// Start-up step 6 (Section 46A.2): this binary must support the protocol version the
    /// schedule assigns to `tip + 1`, or the node stops cleanly with exit status 75.
    pub fn check_next_height_supported(&self) -> Result<(), AletheiaError> {
        let records = Records::new(self.network);
        rules_for_height(&records, &self.tip_view(), self.tip.height.next()?).map(|_| ())
    }

    /// A finalized block by height, read and verified from the archive (block sync serves
    /// these to peers).
    pub fn read_block(&self, height: Height) -> Result<Option<Proposal>, AletheiaError> {
        if height > self.tip.height {
            return Ok(None);
        }
        let Some(bytes) = self.store.get(
            ColumnFamily::BlockIndex,
            &aletheia_storage::archive::height_key(height),
        )?
        else {
            return Ok(None);
        };
        let location =
            aletheia_storage::archive::ArchiveLocation::from_ace_bytes(&bytes).map_err(|e| {
                fail_stop(
                    ErrorCode::StoCorrupt,
                    format!("block index entry at {height}: {}", e.detail()),
                )
            })?;
        self.archive.read(location, height).map(Some)
    }

    /// Mempool admission (Section 21): stateless validation under the rules of the next height,
    /// then the sender's next nonce from the tip so the mempool can tell ready from future.
    pub fn admit(&self, bytes: &[u8]) -> Result<(VerifiedTransaction, u64), AletheiaError> {
        let records = Records::new(self.network);
        let view = self.tip_view();
        let (rules, entry) = rules_for_height(&records, &view, self.tip.height.next()?)?;
        let verified = StatelessValidator::new(self.network, rules).validate(bytes)?;
        let body = &verified.transaction().body;
        if entry.protocol_version < WIDE_CONSTANTS_VERSION {
            refuse_wide_constants(&records, &view, &body.payload)?;
        }
        refuse_vault_resets(&body.payload)?;
        let next_nonce = records
            .account(&view, &body.sender)?
            .map_or(0, |account| account.next_nonce);
        if body.nonce < next_nonce {
            return Err(AletheiaError::new(
                ErrorCode::TxNonceTooLow,
                format!("nonce {} is below next nonce {next_nonce}", body.nonce),
            ));
        }
        Ok((verified, next_nonce))
    }

    /// The sender's next nonce at the tip.
    pub fn next_nonce(&self, sender: &aletheia_core::Address) -> Result<u64, AletheiaError> {
        Ok(Records::new(self.network)
            .account(&self.tip_view(), sender)?
            .map_or(0, |account| account.next_nonce))
    }

    /// Builds a block on the tip at `slot` from candidate transactions, for the single-node
    /// devnet producer: genesis QC, proposer 0, zero signature.
    pub fn propose(
        &self,
        candidates: Vec<VerifiedTransaction>,
        slot: aletheia_core::Slot,
    ) -> Result<(Proposal, ExecutedBlock), AletheiaError> {
        let params = BuildParams {
            slot,
            epoch: aletheia_core::Epoch::new(0),
            proposer: aletheia_core::ValidatorIndex::new(0),
            parent_qc: aletheia_core::block::QuorumCertificate::genesis(),
            timeout_cert: None,
        };
        let parent = Parent {
            height: self.tip.height,
            hash: self.tip.hash,
        };
        self.build_on(&self.store, parent, candidates, params)
    }

    /// Builds an unsigned block for consensus on `params.parent_qc.block_hash`, which may be
    /// speculative. Consensus signs it and hands it back for execution like any proposal.
    pub fn build(
        &self,
        candidates: Vec<VerifiedTransaction>,
        params: BuildParams,
    ) -> Result<Proposal, AletheiaError> {
        let parent_hash = params.parent_qc.block_hash;
        let (parent, chain) = self.lineage(&parent_hash).ok_or_else(|| {
            AletheiaError::new(
                ErrorCode::BlkParentMismatch,
                format!("cannot build on {parent_hash}: this node has not executed it"),
            )
        })?;
        let layered = LayeredStore::new(&self.store, chain.iter().map(|b| &b.nodes).collect());
        self.build_on(&layered, parent, candidates, params)
            .map(|(proposal, _)| proposal)
    }

    fn build_on(
        &self,
        store: &dyn KvStore,
        parent: Parent,
        candidates: Vec<VerifiedTransaction>,
        params: BuildParams,
    ) -> Result<(Proposal, ExecutedBlock), AletheiaError> {
        let records = Records::new(self.network);
        let view = VersionView {
            tree: JellyfishMerkleTree::new(store, self.network),
            version: parent.height.get(),
        };
        let height = parent.height.next()?;
        let (rules, entry) = rules_for_height(&records, &view, height)?;
        let timing = records.chain_timing(&view)?;
        let ctx = BlockContext {
            height,
            slot: params.slot,
            epoch: params.epoch,
            protocol_time_ms: timing.protocol_time_ms(params.slot)?,
            proposer: params.proposer,
            parent_hash: parent.hash,
            protocol_version: aletheia_core::ProtocolVersion::new(entry.protocol_version),
            parent_signers: aletheia_execution::context::Signers::from_bitmap(
                &params.parent_qc.signers,
            ),
        };
        // A suffix block certifies the epoch's closing block and carries nothing (ADR-069).
        let suffix = rules.has_validator_epochs()
            && aletheia_execution::rules::v2::validators::position(
                &records,
                &view,
                params.epoch.get(),
            )? == aletheia_execution::rules::v2::validators::EpochPosition::Suffix;
        let candidates = if suffix { Vec::new() } else { candidates };
        let included =
            aletheia_execution::builder::select(rules, &records, &view, &ctx, candidates)?;
        let executed = execute_block(rules, &records, &view, &ctx, &included)?;
        let mut scratch = WriteBatch::new();
        let state_root = JellyfishMerkleTree::new(store, self.network).apply(
            Some(parent.height.get()),
            height.get(),
            &executed.changes,
            &mut scratch,
        )?;
        let set_hash = self.validator_set_hash(&view, params.epoch)?;
        let next_hash = self.next_set_hash(params.epoch, set_hash, &executed)?;
        let header = aletheia_core::block::BlockHeader {
            version: ctx.protocol_version,
            chain_id: self.network.chain_id(),
            height,
            epoch: ctx.epoch,
            slot: params.slot,
            protocol_time_ms: ctx.protocol_time_ms,
            proposer: ctx.proposer,
            parent_hash: parent.hash,
            parent_qc: params.parent_qc,
            timeout_cert: params.timeout_cert,
            tx_root: executed.tx_root,
            receipt_root: executed.receipt_root,
            state_root,
            event_root: executed.event_root,
            validator_set_hash: set_hash,
            next_validator_set_hash: next_hash,
            monetary_root: Hash32::ZERO,
            eu_used: executed.eu_used,
            tx_count: executed.tx_count,
            extensions: Vec::new(),
        };
        let body = aletheia_core::block::BlockBody {
            transactions: included.iter().map(|tx| tx.transaction().clone()).collect(),
        };
        Ok((
            Proposal {
                block: aletheia_core::block::Block { header, body },
                proposer_signature: [0; 96],
            },
            executed,
        ))
    }

    /// Validates and finalizes in one step (single-node operation until consensus exists).
    pub fn apply(&mut self, proposal: &Proposal) -> Result<ExecutedBlock, AletheiaError> {
        self.apply_with_proof(proposal, None)
    }

    /// Block sync under consensus: a block proven final by a peer, re-executed on the tip.
    pub fn apply_with_proof(
        &mut self,
        proposal: &Proposal,
        proof: Option<&FinalityProof>,
    ) -> Result<ExecutedBlock, AletheiaError> {
        let executed = self.execute(proposal)?;
        self.finalize_with_proof(proposal, &executed, proof)?;
        self.prune_speculative();
        Ok(executed)
    }

    /// Makes consensus safety data durable (synced) before what it authorizes is sent.
    pub fn persist_safety(&mut self, safety: &SafetyData) -> Result<(), AletheiaError> {
        self.wal
            .append(RecordType::SafetyData, &safety.to_ace_bytes())?;
        self.wal.sync()?;
        self.safety = Some(*safety);
        Ok(())
    }

    /// The safety data restored at start-up or last persisted.
    pub fn safety(&self) -> Option<SafetyData> {
        self.safety
    }

    /// The round (slot) of the finalized tip block, where consensus resumes.
    pub fn tip_round(&self) -> Result<aletheia_core::Slot, AletheiaError> {
        let block = self.read_block(self.tip.height)?.ok_or_else(|| {
            fail_stop(
                ErrorCode::StoCorrupt,
                format!("finalized tip {} is not in the archive", self.tip.height),
            )
        })?;
        Ok(block.block.header.slot)
    }

    /// The validator epoch the engine runs at the finalized tip (ADR-069): when the tip closed
    /// its epoch, the next one, rooted on the tip one round later and seeded by its hash;
    /// otherwise the open epoch, seeded by the block that closed the one before (genesis_id in
    /// epoch 0).
    pub fn engine_epoch(&self) -> Result<EngineEpoch, AletheiaError> {
        let records = Records::new(self.network);
        let view = self.tip_view();
        let state =
            aletheia_execution::validator_model::Validators::new(&records).epoch_state(&view)?;
        let tip_round = self.tip_round()?;
        let (epoch, seed_hash, root_round) = if state.closed {
            let next = state.epoch.checked_add(1).ok_or_else(|| {
                fail_stop(
                    ErrorCode::ArithmeticOverflow,
                    "validator epoch overflows".to_owned(),
                )
            })?;
            (next, self.tip.hash, tip_round.next()?)
        } else if state.opened_after == Hash32::ZERO {
            (state.epoch, self.network.genesis_id(), tip_round)
        } else {
            (state.epoch, state.opened_after, tip_round)
        };
        Ok(EngineEpoch {
            epoch: aletheia_core::Epoch::new(epoch),
            records: records.validator_set(&view, epoch)?,
            seed_hash,
            root: aletheia_consensus::FinalizedTip {
                hash: self.tip.hash,
                height: self.tip.height,
                round: root_round,
            },
        })
    }

    /// Registrations of `node_keys` and the reward state at the finalized tip (ADR-069).
    pub fn registry_view(
        &self,
        node_keys: &[[u8; 32]],
    ) -> Result<aletheia_rpc::RegistryView, AletheiaError> {
        use aletheia_execution::rules::v2::rewards;
        let records = Records::new(self.network);
        let view = self.tip_view();
        let validators = aletheia_execution::validator_model::Validators::new(&records);
        let registrations = node_keys
            .iter()
            .map(|key| validators.registration(&view, key))
            .collect::<Result<Vec<_>, _>>()?;
        let balance = |address: &aletheia_core::Address, asset: aletheia_core::AssetId| {
            records.balance(&view, address, asset).map(|b| b.available)
        };
        let rewards = aletheia_rpc::RewardView {
            policy: rewards::policy(&records, &view)?,
            ledger: rewards::ledger(&records, &view)?,
            pool_alnt: balance(&rewards::REWARD_POOL, aletheia_core::AssetId::ALNT)?,
            fees_alnt: balance(
                &aletheia_execution::model::FEE_POOL,
                aletheia_core::AssetId::ALNT,
            )?,
            fees_aey: balance(
                &aletheia_execution::model::FEE_POOL,
                aletheia_core::AssetId::AEY,
            )?,
            tip_height: self.tip.height.get(),
            tip_slot: self.tip_round()?.get(),
        };
        Ok(aletheia_rpc::RegistryView {
            registrations,
            rewards: Some(rewards),
        })
    }

    /// The certificates each of `node_keys` may present at the tip: its registered one and,
    /// during a rotation's grace, its previous one (ADR-074). Empty for a genesis validator.
    pub fn validator_pins(
        &self,
        node_keys: &[[u8; 32]],
    ) -> Result<Vec<Vec<Hash32>>, AletheiaError> {
        let records = Records::new(self.network);
        let view = self.tip_view();
        let validators = aletheia_execution::validator_model::Validators::new(&records);
        let slot = self.tip_round()?.get();
        node_keys
            .iter()
            .map(|key| validators.accepted_cert_hashes(&view, key, slot))
            .collect()
    }

    /// The validator set of `epoch` as of the finalized tip.
    pub fn validator_records(
        &self,
        epoch: u64,
    ) -> Result<Option<Vec<ValidatorRecord>>, AletheiaError> {
        Records::new(self.network).validator_set(&self.tip_view(), epoch)
    }

    /// A finalized block by hash (fetches from peers that lag behind).
    pub fn read_block_by_hash(&self, hash: &Hash32) -> Result<Option<Proposal>, AletheiaError> {
        let Some(bytes) = self.store.get(
            ColumnFamily::BlockIndex,
            &aletheia_storage::archive::hash_key(hash),
        )?
        else {
            return Ok(None);
        };
        let height = Height::from_ace_bytes(&bytes).map_err(|e| {
            fail_stop(
                ErrorCode::StoCorrupt,
                format!("block index entry for {hash}: {}", e.detail()),
            )
        })?;
        self.read_block(height)
    }

    /// The stored finality proof for the block at `height`, if consensus finalized a run
    /// ending there.
    pub fn finality_proof(&self, height: Height) -> Result<Option<FinalityProof>, AletheiaError> {
        self.store
            .get(ColumnFamily::FinalityProofs, &height.get().to_be_bytes())?
            .map(|bytes| {
                FinalityProof::from_ace_bytes(&bytes).map_err(|e| {
                    fail_stop(
                        ErrorCode::StoCorrupt,
                        format!("finality proof at {height}: {}", e.detail()),
                    )
                })
            })
            .transpose()
    }

    // ---- reads for the public RPC (Section 37): finalized data only ----

    /// Finalized transactions touching `address`, newest first: `(height, index, tx id)`.
    /// `before` is an exclusive cursor from a previous page. Reads at most
    /// [`ACCOUNT_HISTORY_SCAN`] entries per call.
    pub fn account_history(
        &self,
        address: &aletheia_core::Address,
        before: Option<(u64, u32)>,
        limit: usize,
    ) -> Result<Vec<(Height, u32, Hash32)>, AletheiaError> {
        let from = account_key(address, Height::new(0), 0);
        let to = match before {
            Some((height, index)) => account_key(address, Height::new(height), index).to_vec(),
            None => {
                let mut end = account_key(address, Height::new(u64::MAX), u32::MAX).to_vec();
                end.push(0);
                end
            }
        };
        let pairs = self
            .store
            .range(ColumnFamily::TxIndex, &from, &to, ACCOUNT_HISTORY_SCAN)?;
        let mut out = Vec::new();
        for (key, value) in pairs.iter().rev() {
            if key.len() != ACCOUNT_KEY_LEN || key.first() != Some(&ACCOUNT_INDEX_TAG) {
                continue;
            }
            let height = key
                .get(21..29)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map(u64::from_be_bytes);
            let index = key
                .get(29..33)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_be_bytes);
            let tx_id = <[u8; 32]>::try_from(value.as_slice())
                .ok()
                .map(Hash32::from_bytes);
            match (height, index, tx_id) {
                (Some(height), Some(index), Some(tx_id)) => {
                    out.push((Height::new(height), index, tx_id))
                }
                _ => {
                    return Err(fail_stop(
                        ErrorCode::StoCorrupt,
                        "account index entry".to_owned(),
                    ));
                }
            }
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    /// Event positions `(height, tx index, event index)` under one index subject, newest
    /// first, strictly before `before`; at most `max` (ADR-067).
    pub fn event_positions(
        &self,
        tag: u8,
        subject: &[u8],
        before: Option<(u64, u32, u16)>,
        max: usize,
    ) -> Result<Vec<(Height, u32, u16)>, AletheiaError> {
        let from = event_key(tag, subject, Height::new(0), 0, 0);
        let to = match before {
            Some((height, index, event)) => {
                event_key(tag, subject, Height::new(height), index, event)
            }
            None => {
                let mut end = event_key(tag, subject, Height::new(u64::MAX), u32::MAX, u16::MAX);
                end.push(0);
                end
            }
        };
        let tail = subject.len().saturating_add(1);
        let pairs = self.store.range(ColumnFamily::Events, &from, &to, max)?;
        let mut out = Vec::with_capacity(pairs.len());
        for (key, _) in pairs.iter().rev() {
            let rest = key.get(tail..).filter(|rest| rest.len() == 14);
            let height = rest
                .and_then(|r| r.get(..8))
                .and_then(|b| <[u8; 8]>::try_from(b).ok());
            let index = rest
                .and_then(|r| r.get(8..12))
                .and_then(|b| <[u8; 4]>::try_from(b).ok());
            let event = rest
                .and_then(|r| r.get(12..))
                .and_then(|b| <[u8; 2]>::try_from(b).ok());
            let position = match (height, index, event) {
                (Some(h), Some(i), Some(e)) => Some((
                    Height::new(u64::from_be_bytes(h)),
                    u32::from_be_bytes(i),
                    u16::from_be_bytes(e),
                )),
                _ => None,
            };
            match position {
                Some(p) if key.first() == Some(&tag) => out.push(p),
                _ => {
                    return Err(fail_stop(
                        ErrorCode::StoCorrupt,
                        "event index entry".to_owned(),
                    ));
                }
            }
        }
        Ok(out)
    }

    /// Where a finalized transaction is: its height and index in the block.
    pub fn tx_position(&self, tx_id: &Hash32) -> Result<Option<(Height, u32)>, AletheiaError> {
        let Some(bytes) = self.store.get(ColumnFamily::TxIndex, tx_id.as_bytes())? else {
            return Ok(None);
        };
        let corrupt = || {
            fail_stop(
                ErrorCode::StoCorrupt,
                format!("transaction index entry for {tx_id}"),
            )
        };
        let height =
            Height::from_ace_bytes(bytes.get(..8).ok_or_else(corrupt)?).map_err(|_| corrupt())?;
        let index = bytes
            .get(8..12)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(corrupt)?;
        Ok(Some((height, index)))
    }

    /// The receipt of the transaction at `(height, index)`.
    pub fn receipt_at(
        &self,
        height: Height,
        index: u32,
    ) -> Result<Option<aletheia_execution::Receipt>, AletheiaError> {
        self.store
            .get(ColumnFamily::Receipts, &receipt_key(height, index))?
            .map(|bytes| {
                aletheia_execution::Receipt::from_ace_bytes(&bytes).map_err(|e| {
                    fail_stop(
                        ErrorCode::StoCorrupt,
                        format!("receipt at {height}/{index}: {}", e.detail()),
                    )
                })
            })
            .transpose()
    }

    /// The account record at the tip.
    pub fn account_at_tip(
        &self,
        address: &aletheia_core::Address,
    ) -> Result<Option<aletheia_execution::model::Account>, AletheiaError> {
        Records::new(self.network).account(&self.tip_view(), address)
    }

    pub fn balance_at_tip(
        &self,
        address: &aletheia_core::Address,
        asset: aletheia_core::AssetId,
    ) -> Result<aletheia_execution::model::Balance, AletheiaError> {
        Records::new(self.network).balance(&self.tip_view(), address, asset)
    }

    pub fn asset_at_tip(
        &self,
        asset: aletheia_core::AssetId,
    ) -> Result<Option<aletheia_execution::model::AssetConfig>, AletheiaError> {
        Records::new(self.network).asset(&self.tip_view(), asset)
    }

    pub fn supply_at_tip(
        &self,
        asset: aletheia_core::AssetId,
    ) -> Result<Option<aletheia_monetary::SupplyLedger>, AletheiaError> {
        Records::new(self.network).supply_ledger(&self.tip_view(), asset)
    }

    /// The validator set recorded for `epoch`, read at the tip.
    pub fn validators_at_tip(
        &self,
        epoch: u64,
    ) -> Result<Option<Vec<aletheia_execution::model::ValidatorRecord>>, AletheiaError> {
        Records::new(self.network).validator_set(&self.tip_view(), epoch)
    }

    /// `key` at the tip and its proof against the tip's state root (`getStateProof`).
    pub fn state_read_at_tip(
        &self,
        key: &StateKey,
    ) -> Result<aletheia_rpc::StateRead, AletheiaError> {
        let view = self.tip_view();
        Ok(aletheia_rpc::StateRead {
            height: self.tip.height.get(),
            block_hash: self.tip.hash,
            state_root: self.tip.state_root,
            value: view.tree.get(key, view.version)?,
            proof: view.tree.prove(key, view.version)?,
        })
    }

    /// The protocol version in force at the tip.
    pub fn tip_version(&self) -> Result<u16, AletheiaError> {
        let records = Records::new(self.network);
        let (_, entry) = rules_for_height(&records, &self.tip_view(), self.tip.height.next()?)?;
        Ok(entry.protocol_version)
    }

    /// Executes a transaction as the first transaction of the next block, against the tip,
    /// without committing anything (`simulateTransaction`). A transaction whose authorization
    /// carries keys but no signatures is simulated as a preview (ADR-064): every check runs
    /// except signature verification, so a wallet can price a transfer before signing it.
    pub fn simulate(&self, bytes: &[u8]) -> Result<aletheia_execution::Receipt, AletheiaError> {
        let records = Records::new(self.network);
        let view = self.tip_view();
        let height = self.tip.height.next()?;
        let (rules, entry) = rules_for_height(&records, &view, height)?;
        let validator = StatelessValidator::new(self.network, rules);
        let unsigned = aletheia_core::tx::SignedTransaction::from_ace_bytes(bytes)
            .is_ok_and(|tx| tx.authorization.signatures.is_empty());
        let verified = if unsigned {
            validator.validate_preview(bytes)?
        } else {
            validator.validate(bytes)?
        };
        let (slot, epoch) = match self.read_block(self.tip.height)? {
            Some(tip) => (
                tip.block.header.slot.get().saturating_add(1),
                tip.block.header.epoch,
            ),
            None => (1, aletheia_core::Epoch::new(0)),
        };
        let slot = aletheia_core::Slot::new(slot);
        let timing = records.chain_timing(&view)?;
        let ctx = BlockContext {
            height,
            slot,
            epoch,
            protocol_time_ms: timing.protocol_time_ms(slot)?,
            proposer: aletheia_core::ValidatorIndex::new(0),
            parent_hash: self.tip.hash,
            protocol_version: aletheia_core::ProtocolVersion::new(entry.protocol_version),
            parent_signers: aletheia_execution::context::Signers::NONE,
        };
        let mut overlay = aletheia_state::StateOverlay::new(&view);
        rules
            .apply_transaction(&records, &mut overlay, &verified, &ctx, 0)
            .map(|(receipt, _)| receipt)
    }

    /// Clean shutdown: a checkpoint at the tip and the tip recorded in DATADIR (Section 44.5).
    pub fn shutdown(mut self) -> Result<(), AletheiaError> {
        self.wal.append(
            RecordType::Checkpoint,
            &finalize_payload(self.tip.height, &self.tip.hash),
        )?;
        if let Some(safety) = self.safety {
            self.wal
                .append(RecordType::SafetyData, &safety.to_ace_bytes())?;
        }
        self.wal.sync()?;
        let mut manifest = self.datadir.manifest().clone();
        manifest.last_finalized = Some(self.tip);
        manifest.last_writer_release = RELEASE.to_owned();
        self.datadir.write_manifest(manifest)
    }
}

/// The serving side of a snapshot's epoch chain (ADR-072): past headers, proofs and sets.
impl<S: KvStore> crate::bootstrap::History for Ledger<S> {
    fn header_by_hash(
        &self,
        hash: &Hash32,
    ) -> Result<Option<aletheia_core::block::BlockHeader>, AletheiaError> {
        Ok(self.read_block_by_hash(hash)?.map(|p| p.block.header))
    }

    fn finality_proof_at(&self, height: u64) -> Result<Option<FinalityProof>, AletheiaError> {
        self.finality_proof(Height::new(height))
    }

    fn opened_after(&self, version: u64) -> Result<Hash32, AletheiaError> {
        let records = Records::new(self.network);
        let view = VersionView {
            tree: JellyfishMerkleTree::new(&self.store, self.network),
            version,
        };
        Ok(
            aletheia_execution::validator_model::Validators::new(&records)
                .epoch_state(&view)?
                .opened_after,
        )
    }

    fn set_at(
        &self,
        version: u64,
        epoch: u64,
    ) -> Result<Option<Vec<ValidatorRecord>>, AletheiaError> {
        let view = VersionView {
            tree: JellyfishMerkleTree::new(&self.store, self.network),
            version,
        };
        Records::new(self.network).validator_set(&view, epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::{Ledger, refuse_vault_resets, refuse_wide_constants};
    use aletheia_core::monetary::{ContractCall, ContractDeploy};
    use aletheia_core::{ErrorCode, Payload};
    use aletheia_execution::ReceiptStatus;
    use aletheia_storage::MemoryKvStore;
    use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
    use aletheia_vm::{Constant, Instr, Op, Package};

    const SOURCE: &str = "contract P { version 0.1;
uses Auth;
private UInt128 v;
        constructor(Signer caller) changes storage { v = 0; }
        public function F(Signer caller) changes storage {
          v = 170141183460469231731687303715884105727;
} }";

    /// The test contract, with its one large constant replaced by `value`.
    fn package(value: u128) -> Vec<u8> {
        let file = aletheia_arno::SourceFile::new("p.arno", SOURCE);
        let mut p = Package::from_bytes(&aletheia_arno::compile(&file).unwrap()).unwrap();
        for c in &mut p.constants {
            if let Constant::Int(v) = c
                && *v == u128::MAX >> 1
            {
                *v = value;
            }
        }
        p.to_bytes()
    }

    fn deploy(bytes: Vec<u8>) -> Payload {
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package: bytes,
            args: Vec::new(),
            attach: None,
        }))
    }

    fn call(contract: aletheia_core::Address) -> Payload {
        Payload::ContractCall(Box::new(ContractCall {
            contract,
            routine: "F".to_owned(),
            args: Vec::new(),
            attach: None,
        }))
    }

    /// Deploys `bytes` straight into a block, as a node without this policy could.
    fn deployed(net: &mut Devnet, bytes: Vec<u8>) -> aletheia_core::Address {
        let nonce = net.next_nonce(0);
        let mut body = net.body(0, nonce, deploy(bytes.clone()));
        body.fee.eu_limit = 20_000_000;
        body.fee.max_fee = 20_000_000;
        let tx = net.sign(0, body);
        let (_, executed) = net.produce(vec![tx]).unwrap();
        assert_eq!(executed.receipts[0].status, ReceiptStatus::Success);
        let code_hash = Package::from_bytes(&bytes).unwrap().code_hash();
        aletheia_crypto::address::contract_account(&net.network, &net.address(0), nonce, &code_hash)
    }

    /// The compiler refuses the source, so the package is compiled without the reset and the
    /// reset is then written over an instruction, as a hand-built package would hold it.
    fn vault_package(reset: bool) -> Vec<u8> {
        let source = "contract V { version 0.1;
uses Auth, Coins;
private Vault of AEY safe;
private UInt64 n;
        constructor(Signer caller) changes storage { safe = Vault.Empty; }
        public function F(Signer caller) changes storage { n = 1; }
}";
        let file = aletheia_arno::SourceFile::new("v.arno", source);
        let mut p = Package::from_bytes(&aletheia_arno::compile(&file).unwrap()).unwrap();
        if reset {
            let store = p
                .code
                .chunks_exact_mut(4)
                .find(|w| Instr::decode((&**w).try_into().unwrap()).unwrap().op == Op::SStore)
                .unwrap();
            store.copy_from_slice(&Instr::abx(Op::VEmpty, 0, 0).encode());
        }
        p.to_bytes()
    }

    #[test]
    fn no_contract_that_resets_a_vault_is_admitted_but_one_on_chain_still_runs() {
        let bad = vault_package(true);
        let refused = refuse_vault_resets(&deploy(bad.clone())).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::VmVerifyFailed);
        assert!(!refused.is_fail_stop());
        assert!(refuse_vault_resets(&deploy(vault_package(false))).is_ok());
        assert!(refuse_vault_resets(&deploy(vec![1, 2, 3])).is_ok());
        let mut net = Devnet::new(2, 100 * ONE_AEY, 1_000_000_000 * ONE_ALNT);
        let dir = std::env::temp_dir().join(format!("aletheia-vaults-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = std::sync::Arc::new(MemoryKvStore::new());
        let ledger = Ledger::init(&dir, &net.genesis, store).unwrap();
        let admit = |package: Vec<u8>| {
            let mut body = net.body(0, 0, deploy(package));
            body.fee.eu_limit = 20_000_000;
            body.fee.max_fee = 20_000_000;
            ledger
                .admit(&aletheia_core::AceEncode::to_ace_bytes(&net.sign(0, body)))
                .map(|_| ())
        };
        assert!(admit(vault_package(false)).is_ok());
        let refused = admit(bad.clone()).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::VmVerifyFailed);
        assert!(
            refused.detail().contains("outside the constructor"),
            "{refused}"
        );
        drop(ledger);
        let _ = std::fs::remove_dir_all(&dir);

        // Blocks are judged as before: one holding such a deploy is valid, and the contract is
        // callable afterwards.
        let at = deployed(&mut net, bad);
        assert!(refuse_vault_resets(&call(at)).is_ok());
        let mut body = net.body(0, net.next_nonce(0), call(at));
        body.fee.eu_limit = 20_000_000;
        body.fee.max_fee = 20_000_000;
        let tx = net.sign(0, body);
        let (_, executed) = net.produce(vec![tx]).unwrap();
        assert_eq!(executed.receipts[0].status, ReceiptStatus::Success);
    }

    #[test]
    fn before_version_4_no_contract_with_a_constant_of_2_pow_127_or_more_is_admitted() {
        let mut net = Devnet::new(2, 100 * ONE_AEY, 1_000_000_000 * ONE_ALNT);
        let records = net.records();
        for wide in [1u128 << 127, u128::MAX] {
            let refused =
                refuse_wide_constants(&records, &net.view(), &deploy(package(wide))).unwrap_err();
            assert_eq!(refused.code(), ErrorCode::VmVerifyFailed);
            assert!(!refused.is_fail_stop());
        }
        let narrow = package(u128::MAX >> 1);
        assert!(refuse_wide_constants(&records, &net.view(), &deploy(narrow.clone())).is_ok());
        // Undecodable packages are the verifier's to refuse, with its own error.
        assert!(refuse_wide_constants(&records, &net.view(), &deploy(vec![1, 2, 3])).is_ok());

        // A contract already on chain: calls to it are refused, calls to others are not.
        let wide_at = deployed(&mut net, package(1 << 127));
        let narrow_at = deployed(&mut net, narrow);
        let refused = refuse_wide_constants(&records, &net.view(), &call(wide_at)).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::VmVerifyFailed);
        assert!(refuse_wide_constants(&records, &net.view(), &call(narrow_at)).is_ok());
        assert!(refuse_wide_constants(&records, &net.view(), &call(net.address(1))).is_ok());
    }
}
