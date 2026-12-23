//! Accepting a check-in: signature, licence, freshness, and the block it names checked against
//! a node the State runs itself (ADR-084).

use std::future::Future;

use crate::message::{CheckIn, MessageError};
use crate::register::{LicenceFile, UptimeRegister};

/// The State's own view of the chain, from a node it trusts.
pub(crate) trait ChainView: Send + Sync {
    /// The trusted node's finalized height.
    fn finalized_height(&self) -> impl Future<Output = Result<u64, String>> + Send;
    /// The id of the finalized block at `height`, or `None` if the node does not hold it.
    fn block_id_at(
        &self,
        height: u64,
    ) -> impl Future<Output = Result<Option<String>, String>> + Send;
}

/// Acceptance limits.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// How far the node's clock may differ from the collector's.
    pub(crate) max_clock_skew_ms: u64,
    /// How far behind the trusted node's finalized tip a node may be and still count.
    pub(crate) max_lag_blocks: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_clock_skew_ms: 120_000,
            // One minute of 500 ms slots.
            max_lag_blocks: 120,
        }
    }
}

/// Why a check-in was refused. Each is reported to the sender as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    Message(MessageError),
    WrongChain { got: u32, want: u32 },
    NotLicensed,
    WrongLicence,
    ClockSkew { skew_ms: u64 },
    Replayed,
    Behind { lag: u64 },
    Ahead,
    BlockUnknown,
    WrongBlock,
    ChainUnavailable(String),
}

impl core::fmt::Display for Refusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Refusal::Message(e) => e.fmt(f),
            Refusal::WrongChain { got, want } => {
                write!(
                    f,
                    "check-in is for chain {got}; this register counts chain {want}"
                )
            }
            Refusal::NotLicensed => f.write_str("this node key holds no licence in the register"),
            Refusal::WrongLicence => {
                f.write_str("the licence named does not belong to this node key")
            }
            Refusal::ClockSkew { skew_ms } => write!(
                f,
                "the node's clock is {skew_ms} ms away from the collector's; set up NTP"
            ),
            Refusal::Replayed => f.write_str("not newer than this node's last accepted check-in"),
            Refusal::Behind { lag } => write!(
                f,
                "the node's finalized tip is {lag} blocks behind the State's node; it is not in sync"
            ),
            Refusal::Ahead => f.write_str(
                "the node reports a height the State's node has not finalized yet; retry shortly",
            ),
            Refusal::BlockUnknown => {
                f.write_str("the State's node holds no block at that height to compare")
            }
            Refusal::WrongBlock => f.write_str(
                "the block id at that height differs from the State's node: wrong chain or fork",
            ),
            Refusal::ChainUnavailable(e) => write!(f, "the State's node did not answer: {e}"),
        }
    }
}

/// What an accepted check-in proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Accepted {
    pub(crate) licence: String,
    pub(crate) lag: u64,
}

/// Checks `check_in` and, if it holds, records it in `register`.
pub(crate) async fn accept<C: ChainView>(
    check_in: &CheckIn,
    now_ms: u64,
    licences: &LicenceFile,
    register: &mut UptimeRegister,
    chain: &C,
    limits: Limits,
) -> Result<Accepted, Refusal> {
    check_in.verify().map_err(Refusal::Message)?;
    if check_in.chain_id != licences.chain_id {
        return Err(Refusal::WrongChain {
            got: check_in.chain_id,
            want: licences.chain_id,
        });
    }
    let licence = licences
        .by_node_key(&check_in.node_key)
        .ok_or(Refusal::NotLicensed)?;
    if licence.id != check_in.licence {
        return Err(Refusal::WrongLicence);
    }
    let skew_ms = now_ms.abs_diff(check_in.sent_at_ms);
    if skew_ms > limits.max_clock_skew_ms {
        return Err(Refusal::ClockSkew { skew_ms });
    }
    if let Some(record) = register.nodes.get(&check_in.node_key)
        && check_in.sent_at_ms <= record.last_sent_at_ms
    {
        return Err(Refusal::Replayed);
    }
    let tip = chain
        .finalized_height()
        .await
        .map_err(Refusal::ChainUnavailable)?;
    if check_in.height > tip {
        return Err(Refusal::Ahead);
    }
    let lag = tip.saturating_sub(check_in.height);
    if lag > limits.max_lag_blocks {
        return Err(Refusal::Behind { lag });
    }
    match chain
        .block_id_at(check_in.height)
        .await
        .map_err(Refusal::ChainUnavailable)?
    {
        None => return Err(Refusal::BlockUnknown),
        Some(id) if id != check_in.block_id => return Err(Refusal::WrongBlock),
        Some(_) => {}
    }
    register.record(
        &check_in.node_key,
        &licence.id,
        check_in.sent_at_ms,
        now_ms,
        check_in.height,
        &check_in.block_id,
    );
    Ok(Accepted {
        licence: licence.id.clone(),
        lag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aletheia_core::base16;
    use aletheia_crypto::{Ed25519SigningKey, Secret};

    /// NON-PRODUCTION: a fixed chain of 1,000 blocks with ids `alt:B<height>`.
    struct FixedChain {
        tip: u64,
        up: bool,
    }

    impl ChainView for FixedChain {
        async fn finalized_height(&self) -> Result<u64, String> {
            if self.up {
                Ok(self.tip)
            } else {
                Err("connection refused".to_owned())
            }
        }
        async fn block_id_at(&self, height: u64) -> Result<Option<String>, String> {
            Ok((height <= self.tip && height > 10).then(|| format!("alt:B{height}")))
        }
    }

    fn key(seed: u8) -> Ed25519SigningKey {
        Ed25519SigningKey::from_seed(&Secret::new([seed; 32]))
    }

    fn licences() -> LicenceFile {
        let text = format!(
            "chain_id = 7771\n[[licence]]\nid = \"T-1\"\nnode_key = \"{}\"\nlabel = \"Test 1\"\n",
            base16::encode(&key(1).public_key().to_bytes())
        );
        LicenceFile::parse(&text).unwrap()
    }

    fn check_in(seed: u8, height: u64, block: &str, sent: u64, licence: &str) -> CheckIn {
        CheckIn::signed(
            &key(seed),
            7771,
            height,
            block.to_owned(),
            sent,
            licence.to_owned(),
        )
    }

    const NOW: u64 = 1_000_000;

    async fn run(
        c: &CheckIn,
        register: &mut UptimeRegister,
        chain: &FixedChain,
    ) -> Result<Accepted, Refusal> {
        accept(c, NOW, &licences(), register, chain, Limits::default()).await
    }

    fn block_on<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn an_in_sync_licensed_node_is_recorded() {
        block_on(async {
            let chain = FixedChain {
                tip: 1_000,
                up: true,
            };
            let mut reg = UptimeRegister::new(300_000);
            let got = run(&check_in(1, 990, "alt:B990", NOW, "T-1"), &mut reg, &chain).await;
            assert_eq!(
                got,
                Ok(Accepted {
                    licence: "T-1".to_owned(),
                    lag: 10
                })
            );
            assert_eq!(reg.nodes.values().next().unwrap().last_height, 990);
        });
    }

    #[test]
    fn every_refusal() {
        block_on(async {
            let chain = FixedChain {
                tip: 1_000,
                up: true,
            };
            let mut reg = UptimeRegister::new(300_000);
            let cases: Vec<(CheckIn, Refusal)> = vec![
                (
                    check_in(2, 990, "alt:B990", NOW, "T-1"),
                    Refusal::NotLicensed,
                ),
                (
                    check_in(1, 990, "alt:B990", NOW, "T-9"),
                    Refusal::WrongLicence,
                ),
                (
                    check_in(1, 990, "alt:B990", NOW - 200_000, "T-1"),
                    Refusal::ClockSkew { skew_ms: 200_000 },
                ),
                (check_in(1, 1_001, "alt:B1001", NOW, "T-1"), Refusal::Ahead),
                (
                    check_in(1, 800, "alt:B800", NOW, "T-1"),
                    Refusal::Behind { lag: 200 },
                ),
                (
                    check_in(1, 990, "alt:B991", NOW, "T-1"),
                    Refusal::WrongBlock,
                ),
            ];
            for (c, want) in cases {
                assert_eq!(run(&c, &mut reg, &chain).await, Err(want));
            }
            let mut other = check_in(1, 990, "alt:B990", NOW, "T-1");
            other.chain_id = 7770;
            assert!(matches!(
                run(&other, &mut reg, &chain).await,
                Err(Refusal::Message(_))
            ));
            assert!(reg.nodes.is_empty(), "nothing refused is recorded");
        });
    }

    #[test]
    fn wrong_chain_is_refused_when_correctly_signed() {
        block_on(async {
            let chain = FixedChain {
                tip: 1_000,
                up: true,
            };
            let mut reg = UptimeRegister::new(300_000);
            let c = CheckIn::signed(
                &key(1),
                7770,
                990,
                "alt:B990".to_owned(),
                NOW,
                "T-1".to_owned(),
            );
            assert_eq!(
                run(&c, &mut reg, &chain).await,
                Err(Refusal::WrongChain {
                    got: 7770,
                    want: 7771
                })
            );
        });
    }

    #[test]
    fn a_replay_and_an_older_message_are_refused() {
        block_on(async {
            let chain = FixedChain {
                tip: 1_000,
                up: true,
            };
            let mut reg = UptimeRegister::new(300_000);
            let c = check_in(1, 990, "alt:B990", NOW, "T-1");
            assert!(run(&c, &mut reg, &chain).await.is_ok());
            assert_eq!(run(&c, &mut reg, &chain).await, Err(Refusal::Replayed));
            let older = check_in(1, 990, "alt:B990", NOW - 1, "T-1");
            assert_eq!(run(&older, &mut reg, &chain).await, Err(Refusal::Replayed));
        });
    }

    #[test]
    fn unknown_block_and_unreachable_chain() {
        block_on(async {
            let mut reg = UptimeRegister::new(300_000);
            let chain = FixedChain { tip: 50, up: true };
            let c = check_in(1, 5, "alt:B5", NOW, "T-1");
            assert_eq!(run(&c, &mut reg, &chain).await, Err(Refusal::BlockUnknown));
            let down = FixedChain { tip: 50, up: false };
            let c = check_in(1, 45, "alt:B45", NOW, "T-1");
            assert!(matches!(
                run(&c, &mut reg, &down).await,
                Err(Refusal::ChainUnavailable(_))
            ));
        });
    }
}
