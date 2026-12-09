//! The node's side of the public RPC (spec Section 37): reads answered on the chain thread from
//! finalized data, and submissions through the same admission path as gossip.

use aletheia_core::block::Proposal;
use aletheia_core::tx::SignedTransaction;
use aletheia_core::{
    AceDecode, AceEncode, Address, AletheiaError, AssetId, ErrorCode, Hash32, Height,
    NetworkIdentity,
};
use aletheia_execution::Receipt;
use aletheia_execution::model::{Account, AssetConfig, Balance, ValidatorRecord};
use aletheia_monetary::SupplyLedger;
use aletheia_rpc::{
    Backend, BlockRef, EventFilter, EventPage, FoundEvent, Located, NodeStatus, StateRead,
};
use aletheia_state::StateKey;
use aletheia_storage::KvStore;
use tokio::sync::{mpsc, oneshot};

use crate::chain::ChainHandle;
use crate::ledger::Ledger;
use crate::sync::Submission;

/// One read, answered on the chain thread.
#[derive(Debug)]
pub(crate) enum RpcQuery {
    Status,
    Block(BlockRef),
    FinalityProof(u64),
    Transaction(Hash32),
    Receipt(Hash32),
    Account(Address),
    Balance(Address, AssetId),
    Assets,
    Supply(AssetId),
    Validators(u64),
    Registry(Vec<[u8; 32]>),
    AccountHistory(Address, Option<(u64, u32)>, usize),
    StateProof(StateKey),
    Events(EventFilter, Option<(u64, u32, u16)>, usize),
    Simulate(Vec<u8>),
}

#[derive(Debug)]
pub(crate) enum RpcAnswer {
    Status(NodeStatus),
    Block(Option<Box<Proposal>>),
    Proof(Option<Vec<u8>>),
    Transaction(Option<Box<Located<SignedTransaction>>>),
    Receipt(Option<Box<Located<Receipt>>>),
    Account(Option<Account>),
    Balance(Balance),
    Assets(Vec<(AssetId, AssetConfig)>),
    Supply(Option<Box<SupplyLedger>>),
    Validators(Option<Vec<ValidatorRecord>>),
    Registry(Box<aletheia_rpc::RegistryView>),
    History(Vec<(u64, u32, Hash32)>),
    State(Box<StateRead>),
    Events(EventPage),
    Simulated(Box<Receipt>),
}

/// The assets a node knows: the natives, then any others in the asset registry.
const KNOWN_ASSETS: [AssetId; 2] = [AssetId::AEY, AssetId::ALNT];

fn located<S: KvStore, T>(
    ledger: &Ledger<S>,
    tx_id: &Hash32,
    pick: impl FnOnce(&Proposal, u32) -> Result<Option<T>, AletheiaError>,
) -> Result<Option<Located<T>>, AletheiaError> {
    let Some((height, index)) = ledger.tx_position(tx_id)? else {
        return Ok(None);
    };
    let Some(block) = ledger.read_block(height)? else {
        return Ok(None);
    };
    let header = &block.block.header;
    let hash = header.block_hash(ledger.network());
    let slot = header.slot.get();
    Ok(pick(&block, index)?.map(|value| Located {
        value,
        height: height.get(),
        index,
        block_hash: hash,
        slot,
    }))
}

/// Events from the index (ADR-067): positions under the most selective subject given, then
/// each event read from its receipt and checked against every filter field. One read examines at
/// most `EVENT_SCAN` positions; `next` resumes after the last one examined.
fn events<S: KvStore>(
    ledger: &Ledger<S>,
    filter: EventFilter,
    before: Option<(u64, u32, u16)>,
    limit: usize,
) -> Result<EventPage, AletheiaError> {
    use crate::ledger::{EVENT_BY_EMITTER, EVENT_BY_TOPIC, EVENT_BY_TYPE, EVENT_SCAN};
    let (tag, subject): (u8, Vec<u8>) = match (filter.topic, filter.event_type, filter.emitter) {
        (Some(topic), _, _) => (EVENT_BY_TOPIC, topic.as_bytes().to_vec()),
        (None, Some(kind), _) => (EVENT_BY_TYPE, kind.as_bytes().to_vec()),
        (None, None, Some(emitter)) => (EVENT_BY_EMITTER, emitter.as_bytes().to_vec()),
        (None, None, None) => return Ok(EventPage::default()),
    };
    let positions = ledger.event_positions(tag, &subject, before, EVENT_SCAN)?;
    let mut page = EventPage::default();
    let mut receipt: Option<(Height, u32, Receipt)> = None;
    for (n, (height, index, event_index)) in positions.iter().copied().enumerate() {
        if receipt
            .as_ref()
            .is_none_or(|(h, i, _)| (*h, *i) != (height, index))
        {
            let found = ledger.receipt_at(height, index)?.ok_or_else(|| {
                AletheiaError::new(
                    aletheia_core::ErrorCode::StoCorrupt,
                    format!("event index names a missing receipt at {height}/{index}"),
                )
            })?;
            receipt = Some((height, index, found));
        }
        let Some((_, _, current)) = receipt.as_ref() else {
            continue;
        };
        let event = current
            .events
            .get(usize::from(event_index))
            .ok_or_else(|| {
                AletheiaError::new(
                    aletheia_core::ErrorCode::StoCorrupt,
                    format!("event index names a missing event at {height}/{index}/{event_index}"),
                )
            })?;
        if filter.matches(event) {
            page.events.push(FoundEvent {
                height: height.get(),
                index,
                event_index,
                tx_id: current.tx_id,
                event: event.clone(),
            });
        }
        let examined_all = n.saturating_add(1) == positions.len();
        if page.events.len() == limit {
            if !examined_all || positions.len() == EVENT_SCAN {
                page.next = Some((height.get(), index, event_index));
            }
            return Ok(page);
        }
        if examined_all && positions.len() == EVENT_SCAN {
            page.next = Some((height.get(), index, event_index));
        }
    }
    Ok(page)
}

/// Answers one query against the ledger (on the chain thread).
pub(crate) fn answer<S: KvStore>(
    ledger: &Ledger<S>,
    query: RpcQuery,
) -> Result<RpcAnswer, AletheiaError> {
    Ok(match query {
        RpcQuery::Status => {
            let tip = ledger.tip();
            RpcAnswer::Status(NodeStatus {
                finalized_height: tip.height.get(),
                finalized_hash: tip.hash,
                protocol_version: ledger.tip_version()?,
                // Filled in by NodeBackend::status from the sync task's peer view.
                peers: None,
                syncing: false,
            })
        }
        RpcQuery::Block(BlockRef::Height(h)) => {
            RpcAnswer::Block(ledger.read_block(Height::new(h))?.map(Box::new))
        }
        RpcQuery::Block(BlockRef::Hash(hash)) => {
            RpcAnswer::Block(ledger.read_block_by_hash(&hash)?.map(Box::new))
        }
        RpcQuery::FinalityProof(h) => RpcAnswer::Proof(
            ledger
                .finality_proof(Height::new(h))?
                .map(|p| p.to_ace_bytes()),
        ),
        RpcQuery::Transaction(tx_id) => RpcAnswer::Transaction(
            located(ledger, &tx_id, |block, index| {
                Ok(block
                    .block
                    .body
                    .transactions
                    .get(usize::try_from(index).unwrap_or(usize::MAX))
                    .cloned())
            })?
            .map(Box::new),
        ),
        RpcQuery::Receipt(tx_id) => RpcAnswer::Receipt(
            located(ledger, &tx_id, |block, index| {
                ledger.receipt_at(block.block.header.height, index)
            })?
            .map(Box::new),
        ),
        RpcQuery::Account(address) => RpcAnswer::Account(ledger.account_at_tip(&address)?),
        RpcQuery::Balance(address, asset) => {
            RpcAnswer::Balance(ledger.balance_at_tip(&address, asset)?)
        }
        RpcQuery::Assets => {
            let mut out = Vec::new();
            for asset in KNOWN_ASSETS {
                if let Some(config) = ledger.asset_at_tip(asset)? {
                    out.push((asset, config));
                }
            }
            RpcAnswer::Assets(out)
        }
        RpcQuery::Supply(asset) => RpcAnswer::Supply(ledger.supply_at_tip(asset)?.map(Box::new)),
        RpcQuery::Validators(epoch) => RpcAnswer::Validators(ledger.validators_at_tip(epoch)?),
        RpcQuery::Registry(keys) => RpcAnswer::Registry(Box::new(ledger.registry_view(&keys)?)),
        RpcQuery::AccountHistory(address, before, limit) => RpcAnswer::History(
            ledger
                .account_history(&address, before, limit)?
                .into_iter()
                .map(|(height, index, tx_id)| (height.get(), index, tx_id))
                .collect(),
        ),
        RpcQuery::StateProof(key) => RpcAnswer::State(Box::new(ledger.state_read_at_tip(&key)?)),
        RpcQuery::Events(filter, before, limit) => {
            RpcAnswer::Events(events(ledger, filter, before, limit)?)
        }
        RpcQuery::Simulate(bytes) => {
            RpcAnswer::Simulated(Box::new(ledger.simulate(&bytes).map_err(simulation_fault)?))
        }
    })
}

/// A simulation runs on a throwaway overlay, so a VM fault in it ends the simulation, not
/// the node (ADR-082): `VmInternal` is fail-stop for blocks, and a fail-stop answer would end
/// the chain thread. Storage faults met outside the VM keep their codes; one met inside it
/// surfaces here as `VmInternal`, and the next block to read that state stops the node.
fn simulation_fault(error: AletheiaError) -> AletheiaError {
    if error.code() == ErrorCode::VmInternal {
        return AletheiaError::new(
            ErrorCode::BlkInvalidTransaction,
            format!("the simulation stopped in the VM: {}", error.detail()),
        );
    }
    error
}

/// The RPC backend of a running node.
#[derive(Debug, Clone)]
pub struct NodeBackend {
    pub(crate) chain: ChainHandle,
    pub(crate) submissions: mpsc::Sender<Submission>,
    pub(crate) network: NetworkIdentity,
    pub(crate) peers: tokio::sync::watch::Receiver<crate::sync::PeerView>,
}

fn unexpected() -> AletheiaError {
    AletheiaError::new(
        aletheia_core::ErrorCode::StoIo,
        "the chain thread answered another query".to_owned(),
    )
}

impl NodeBackend {
    async fn ask(&self, query: RpcQuery) -> Result<RpcAnswer, AletheiaError> {
        self.chain.rpc(query).await
    }
}

impl Backend for NodeBackend {
    fn network(&self) -> NetworkIdentity {
        self.network
    }

    async fn status(&self) -> Result<NodeStatus, AletheiaError> {
        match self.ask(RpcQuery::Status).await? {
            RpcAnswer::Status(mut s) => {
                let peers = *self.peers.borrow();
                s.peers = Some(peers.connected);
                s.syncing = peers.syncing(s.finalized_height);
                Ok(s)
            }
            _ => Err(unexpected()),
        }
    }

    async fn block(&self, at: BlockRef) -> Result<Option<Proposal>, AletheiaError> {
        match self.ask(RpcQuery::Block(at)).await? {
            RpcAnswer::Block(b) => Ok(b.map(|b| *b)),
            _ => Err(unexpected()),
        }
    }

    async fn finality_proof(&self, height: u64) -> Result<Option<Vec<u8>>, AletheiaError> {
        match self.ask(RpcQuery::FinalityProof(height)).await? {
            RpcAnswer::Proof(p) => Ok(p),
            _ => Err(unexpected()),
        }
    }

    async fn transaction(
        &self,
        tx_id: Hash32,
    ) -> Result<Option<Located<SignedTransaction>>, AletheiaError> {
        match self.ask(RpcQuery::Transaction(tx_id)).await? {
            RpcAnswer::Transaction(t) => Ok(t.map(|t| *t)),
            _ => Err(unexpected()),
        }
    }

    async fn receipt(&self, tx_id: Hash32) -> Result<Option<Located<Receipt>>, AletheiaError> {
        match self.ask(RpcQuery::Receipt(tx_id)).await? {
            RpcAnswer::Receipt(r) => Ok(r.map(|r| *r)),
            _ => Err(unexpected()),
        }
    }

    async fn account(&self, address: Address) -> Result<Option<Account>, AletheiaError> {
        match self.ask(RpcQuery::Account(address)).await? {
            RpcAnswer::Account(a) => Ok(a),
            _ => Err(unexpected()),
        }
    }

    async fn balance(&self, address: Address, asset: AssetId) -> Result<Balance, AletheiaError> {
        match self.ask(RpcQuery::Balance(address, asset)).await? {
            RpcAnswer::Balance(b) => Ok(b),
            _ => Err(unexpected()),
        }
    }

    async fn assets(&self) -> Result<Vec<(AssetId, AssetConfig)>, AletheiaError> {
        match self.ask(RpcQuery::Assets).await? {
            RpcAnswer::Assets(a) => Ok(a),
            _ => Err(unexpected()),
        }
    }

    async fn supply(&self, asset: AssetId) -> Result<Option<SupplyLedger>, AletheiaError> {
        match self.ask(RpcQuery::Supply(asset)).await? {
            RpcAnswer::Supply(s) => Ok(s.map(|s| *s)),
            _ => Err(unexpected()),
        }
    }

    async fn validators(&self, epoch: u64) -> Result<Option<Vec<ValidatorRecord>>, AletheiaError> {
        match self.ask(RpcQuery::Validators(epoch)).await? {
            RpcAnswer::Validators(v) => Ok(v),
            _ => Err(unexpected()),
        }
    }

    async fn registry(
        &self,
        node_keys: Vec<[u8; 32]>,
    ) -> Result<aletheia_rpc::RegistryView, AletheiaError> {
        match self.ask(RpcQuery::Registry(node_keys)).await? {
            RpcAnswer::Registry(view) => Ok(*view),
            _ => Err(unexpected()),
        }
    }

    async fn account_history(
        &self,
        address: Address,
        before: Option<(u64, u32)>,
        limit: usize,
    ) -> Result<Vec<(u64, u32, Hash32)>, AletheiaError> {
        match self
            .ask(RpcQuery::AccountHistory(address, before, limit))
            .await?
        {
            RpcAnswer::History(h) => Ok(h),
            _ => Err(unexpected()),
        }
    }

    async fn state_proof(&self, key: StateKey) -> Result<StateRead, AletheiaError> {
        match self.ask(RpcQuery::StateProof(key)).await? {
            RpcAnswer::State(read) => Ok(*read),
            _ => Err(unexpected()),
        }
    }

    async fn events(
        &self,
        filter: EventFilter,
        before: Option<(u64, u32, u16)>,
        limit: usize,
    ) -> Result<EventPage, AletheiaError> {
        match self.ask(RpcQuery::Events(filter, before, limit)).await? {
            RpcAnswer::Events(page) => Ok(page),
            _ => Err(unexpected()),
        }
    }

    async fn submit(&self, bytes: Vec<u8>) -> Result<Hash32, AletheiaError> {
        let transaction = SignedTransaction::from_ace_bytes(&bytes)?;
        let (reply, response) = oneshot::channel();
        self.submissions
            .try_send(Submission { transaction, reply })
            .map_err(|_| {
                AletheiaError::new(
                    aletheia_core::ErrorCode::TxFieldOutOfRange,
                    "submission queue is full; retry".to_owned(),
                )
            })?;
        response.await.map_err(|_| {
            AletheiaError::new(
                aletheia_core::ErrorCode::StoIo,
                "the node stopped".to_owned(),
            )
        })?
    }

    async fn simulate(&self, bytes: Vec<u8>) -> Result<Receipt, AletheiaError> {
        match self.ask(RpcQuery::Simulate(bytes)).await? {
            RpcAnswer::Simulated(r) => Ok(*r),
            _ => Err(unexpected()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::simulation_fault;
    use aletheia_core::{AletheiaError, ErrorCode};

    #[test]
    fn a_vm_fault_in_a_simulation_does_not_stop_the_node() {
        let vm = AletheiaError::new(ErrorCode::VmInternal, "constant too large".to_owned());
        assert!(vm.is_fail_stop());
        let answered = simulation_fault(vm);
        assert_eq!(answered.code(), ErrorCode::BlkInvalidTransaction);
        assert!(!answered.is_fail_stop());
        // Storage faults outside the VM still stop it.
        let disk = AletheiaError::new(ErrorCode::StoCorrupt, "bad page".to_owned());
        assert_eq!(simulation_fault(disk).code(), ErrorCode::StoCorrupt);
        let ordinary = AletheiaError::new(ErrorCode::TxNonceTooLow, "nonce".to_owned());
        assert_eq!(simulation_fault(ordinary).code(), ErrorCode::TxNonceTooLow);
    }
}
