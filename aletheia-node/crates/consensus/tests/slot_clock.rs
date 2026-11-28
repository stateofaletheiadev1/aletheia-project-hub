//! Catching up with the slot clock (ADR-078). After downtime the round is far behind the
//! slot the clock shows; the validators move to a common later round, time it out together,
//! and the timeout certificate lets the next leader propose at the current slot. Finality then
//! continues from there.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::as_conversions
)]

use std::collections::{BTreeMap, VecDeque};

use aletheia_consensus::schedule::LeaderSchedule;
use aletheia_consensus::{
    ConsensusMessage, ConsensusSigner, Engine, FinalizedTip, Input, Output, SafetyData,
    ValidatorInfo, ValidatorSet,
};
use aletheia_core::block::{Block, BlockBody, BlockHeader, Proposal};
use aletheia_core::{
    AletheiaError, ChainId, Epoch, Hash32, Height, NetworkIdentity, NetworkKind, ProtocolVersion,
    Slot, ValidatorIndex,
};
use aletheia_crypto::{BlsSecretKey, Secret};

fn network() -> NetworkIdentity {
    NetworkIdentity::new(
        ChainId::new(7770),
        NetworkKind::Mainnet,
        Hash32::from_bytes([4; 32]),
    )
}

const GENESIS: Hash32 = Hash32::from_bytes([9; 32]);

struct KeySigner(BlsSecretKey);

impl ConsensusSigner for KeySigner {
    fn sign_proposal(&mut self, _: Slot, digest: &Hash32) -> Result<[u8; 96], AletheiaError> {
        Ok(self.0.sign(digest).to_bytes())
    }
    fn sign_vote(
        &mut self,
        _: Slot,
        _: &Hash32,
        digest: &Hash32,
    ) -> Result<[u8; 96], AletheiaError> {
        Ok(self.0.sign(digest).to_bytes())
    }
    fn sign_timeout(&mut self, _: Slot, digest: &Hash32) -> Result<[u8; 96], AletheiaError> {
        Ok(self.0.sign(digest).to_bytes())
    }
}

fn key(i: u8) -> BlsSecretKey {
    BlsSecretKey::from_key_material(&Secret::new([i + 1; 32])).unwrap()
}

fn engines(n: u8) -> Vec<Engine<KeySigner>> {
    let members: Vec<ValidatorInfo> = (0..n)
        .map(|i| {
            let k = key(i);
            ValidatorInfo {
                consensus_key: k
                    .public_key()
                    .prove_possession(&network(), &k.prove_possession(&network()))
                    .unwrap(),
                node_key: [i; 32],
                voting_power: 1,
            }
        })
        .collect();
    let set = ValidatorSet::new(Epoch::new(0), members).unwrap();
    (0..n)
        .map(|i| {
            Engine::new(
                network(),
                set.clone(),
                LeaderSchedule::new(Epoch::new(0), &Hash32::ZERO, u16::from(n)),
                Some(ValidatorIndex::new(u16::from(i))),
                KeySigner(key(i)),
                SafetyData::genesis(Epoch::new(0)),
                FinalizedTip {
                    hash: GENESIS,
                    height: Height::GENESIS,
                    round: Slot::new(0),
                },
            )
        })
        .collect()
}

/// Validators on a lossless in-memory network: every broadcast reaches every other engine and
/// executions answer at once. Builds are held until the next step, as the node paces them, so
/// each step makes at most one block; timers fire in steps where nothing was built.
struct Net {
    engines: Vec<Engine<KeySigner>>,
    heights: BTreeMap<Hash32, Height>,
    queue: VecDeque<(usize, Input)>,
    builds: Vec<(usize, Proposal)>,
    /// The slot of the newest block each engine finalized.
    finalized_slot: Vec<Slot>,
    finalized: Vec<usize>,
}

impl Net {
    fn new(n: u8) -> Net {
        let mut heights = BTreeMap::new();
        heights.insert(GENESIS, Height::GENESIS);
        let engines = engines(n);
        let count = engines.len();
        Net {
            engines,
            heights,
            queue: VecDeque::new(),
            builds: Vec::new(),
            finalized_slot: vec![Slot::new(0); count],
            finalized: vec![0; count],
        }
    }

    fn header(&self, round: Slot, proposer: ValidatorIndex, parent: Hash32) -> BlockHeader {
        BlockHeader {
            version: ProtocolVersion::new(1),
            chain_id: network().chain_id(),
            height: self.heights[&parent].next().unwrap(),
            epoch: Epoch::new(0),
            slot: round,
            protocol_time_ms: round.get() * 500,
            proposer,
            parent_hash: parent,
            parent_qc: aletheia_core::block::QuorumCertificate::genesis(),
            timeout_cert: None,
            tx_root: Hash32::ZERO,
            receipt_root: Hash32::ZERO,
            state_root: Hash32::from_bytes([(round.get() % 251) as u8; 32]),
            event_root: Hash32::ZERO,
            validator_set_hash: Hash32::ZERO,
            next_validator_set_hash: Hash32::ZERO,
            monetary_root: Hash32::ZERO,
            eu_used: 0,
            tx_count: 0,
            extensions: Vec::new(),
        }
    }

    fn run(&mut self) {
        while let Some((at, input)) = self.queue.pop_front() {
            let outputs = self.engines[at].handle(input).unwrap();
            for output in outputs {
                match output {
                    Output::Broadcast(message) => self.broadcast(at, message),
                    Output::BuildProposal {
                        round,
                        parent_qc,
                        timeout_cert,
                        ..
                    } => {
                        let mut header = self.header(
                            round,
                            ValidatorIndex::new(at as u16),
                            parent_qc.block_hash,
                        );
                        header.parent_qc = *parent_qc;
                        header.timeout_cert = timeout_cert.map(|tc| *tc);
                        let proposal = Proposal {
                            block: Block {
                                header,
                                body: BlockBody {
                                    transactions: Vec::new(),
                                },
                            },
                            proposer_signature: [0; 96],
                        };
                        self.builds.push((at, proposal));
                    }
                    Output::Execute(proposal) => {
                        let header = &proposal.block.header;
                        let hash = header.block_hash(&network());
                        self.heights.insert(hash, header.height);
                        self.queue.push_back((
                            at,
                            Input::Executed {
                                block_hash: hash,
                                valid: true,
                                reason: String::new(),
                            },
                        ));
                    }
                    Output::Finalize { blocks, .. } => {
                        self.finalized[at] += blocks.len();
                        if let Some(last) = blocks.last() {
                            self.finalized_slot[at] = last.block.header.slot;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn broadcast(&mut self, from: usize, message: ConsensusMessage) {
        for to in 0..self.engines.len() {
            if to != from {
                self.queue.push_back((to, Input::Message(message.clone())));
            }
        }
    }

    /// Delivers everything; then hands the leaders their held builds, or, if none, fires each
    /// engine's current round timer. `steps` times.
    fn steps(&mut self, steps: usize) {
        for _ in 0..steps {
            self.run();
            if self.builds.is_empty() {
                for at in 0..self.engines.len() {
                    let round = self.engines[at].round();
                    self.queue.push_back((at, Input::RoundTimer(round)));
                }
            } else {
                for (at, proposal) in std::mem::take(&mut self.builds) {
                    self.queue.push_back((at, Input::Built(Box::new(proposal))));
                }
            }
        }
        self.run();
    }

    fn start(&mut self) {
        for at in 0..self.engines.len() {
            self.queue.push_back((at, Input::Start));
        }
        self.run();
    }
}

#[test]
fn validators_catch_up_with_the_slot_clock_and_keep_finalizing() {
    let mut net = Net::new(4);
    net.start();
    net.steps(12);
    let before = net.finalized[0];
    assert!(before > 3, "finalizes before the catch-up ({before})");
    let round = net.engines[0].round();

    // Three of four (2f + 1) see the slot clock far ahead; the fourth is left behind.
    let target = Slot::new(round.get() + 5_000);
    for at in 0..3 {
        net.queue.push_back((at, Input::CatchUp(target)));
    }
    net.run();
    net.steps(12);

    for at in 0..4 {
        assert!(
            net.engines[at].round() > target,
            "validator {at} moved past the catch-up round (at {})",
            net.engines[at].round()
        );
        assert!(
            net.finalized_slot[at] > target,
            "validator {at} finalized at the new slots (newest final slot {})",
            net.finalized_slot[at]
        );
    }
    assert!(net.finalized[0] > before + 3, "finality continued");
}

#[test]
fn a_single_validator_catches_up_on_its_own() {
    let mut net = Net::new(1);
    net.start();
    net.steps(12);
    let target = Slot::new(net.engines[0].round().get() + 1_000_000);
    net.queue.push_back((0, Input::CatchUp(target)));
    net.run();
    net.steps(12);
    assert!(net.finalized_slot[0] > target);
}

#[test]
fn a_catch_up_to_a_round_not_ahead_does_nothing() {
    let mut net = Net::new(1);
    net.start();
    net.steps(12);
    let round = net.engines[0].round();
    for target in [Slot::new(0), round] {
        let outputs = net.engines[0].handle(Input::CatchUp(target)).unwrap();
        assert!(outputs.is_empty(), "catch-up to {target} at round {round}");
        assert_eq!(net.engines[0].round(), round);
    }
}

#[test]
fn an_observer_never_catches_up() {
    let mut engine = engines(1).pop().unwrap();
    let set = ValidatorSet::new(
        Epoch::new(0),
        vec![ValidatorInfo {
            consensus_key: key(0)
                .public_key()
                .prove_possession(&network(), &key(0).prove_possession(&network()))
                .unwrap(),
            node_key: [0; 32],
            voting_power: 1,
        }],
    )
    .unwrap();
    let mut observer = Engine::new(
        network(),
        set,
        LeaderSchedule::new(Epoch::new(0), &Hash32::ZERO, 1),
        None,
        KeySigner(key(7)),
        SafetyData::genesis(Epoch::new(0)),
        FinalizedTip {
            hash: GENESIS,
            height: Height::GENESIS,
            round: Slot::new(0),
        },
    );
    let round = observer.round();
    assert!(
        observer
            .handle(Input::CatchUp(Slot::new(10_000)))
            .unwrap()
            .is_empty()
    );
    assert_eq!(observer.round(), round);
    // The validator does move.
    assert!(
        !engine
            .handle(Input::CatchUp(Slot::new(10_000)))
            .unwrap()
            .is_empty()
    );
}
