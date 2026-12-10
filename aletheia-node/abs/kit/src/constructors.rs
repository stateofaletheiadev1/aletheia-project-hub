//! Constructor arguments of the ABS platform and service contracts, in the canonical encoding a
//! `ContractDeploy` carries (the arguments after the constructor's `Signer`).
//!
//! Each function follows its contract's constructor parameter by parameter; the deployment
//! tests deploy every contract with these exact bytes, so a constructor that changes without
//! its encoder fails there, not on a live chain.

use crate::digest::Encoder;

/// An address as the contracts take it: 20 bytes.
pub type Address = [u8; 20];

/// A governed contract's genesis governor set: the members, how many must approve an action,
/// and how many blocks an approval stays valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Governors {
    pub members: Vec<Address>,
    pub threshold: u8,
    pub window_blocks: u64,
}

fn addresses(e: &mut Encoder, list: &[Address]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn governors(e: &mut Encoder, g: &Governors) {
    addresses(e, &g.members);
    e.u8(g.threshold).u64(g.window_blocks);
}

/// ABS-014: `(registrars, threshold, window, delay)`; the key-rotation delay is in blocks.
pub fn institutional_registry(g: &Governors, key_delay_blocks: u64) -> Vec<u8> {
    let mut e = Encoder::new();
    governors(&mut e, g);
    e.u64(key_delay_blocks);
    e.finish()
}

/// ABS-013, ABS-015, ABS-016, ABS-017, ABS-021 and ABS-029:
/// `(governors, threshold, window, registryAddress)`, the registry being ABS-014.
pub fn governed_with_registry(g: &Governors, registry: &Address) -> Vec<u8> {
    let mut e = Encoder::new();
    governors(&mut e, g);
    e.address(registry);
    e.finish()
}

/// ABS-027: `(governors, threshold, window, publishers)`.
pub fn interface_registry(g: &Governors, publishers: &[Address]) -> Vec<u8> {
    let mut e = Encoder::new();
    governors(&mut e, g);
    addresses(&mut e, publishers);
    e.finish()
}

/// ABS-028: `(council, councilThreshold, pausers, pauserThreshold, window)`.
pub fn upgrade_register(
    council: &[Address],
    council_threshold: u8,
    pausers: &[Address],
    pauser_threshold: u8,
    window_blocks: u64,
) -> Vec<u8> {
    let mut e = Encoder::new();
    addresses(&mut e, council);
    e.u8(council_threshold);
    addresses(&mut e, pausers);
    e.u8(pauser_threshold).u64(window_blocks);
    e.finish()
}

/// ABS-018: `(registryAddress)`.
pub fn procurement(registry: &Address) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(registry);
    e.finish()
}

/// ABS-019: `(governors, threshold, window, registryAddress, treasuryContract,
/// approversNeeded)`, the treasury being ABS-017.
pub fn revenue(g: &Governors, registry: &Address, treasury: &Address, approvers: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    governors(&mut e, g);
    e.address(registry).address(treasury).u8(approvers);
    e.finish()
}

/// ABS-006: `Settings { serviceName, feeBps, feeCollector }`; with no fee the collector is
/// the zero address.
pub fn payments(service_name: &str, fee_bps: u16, fee_collector: &Address) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(service_name).u16(fee_bps).address(fee_collector);
    e.finish()
}

/// ABS-011: `Settings { serviceName, paymentContracts, resolvers }`: the ABS-006 contracts
/// whose payments may be refunded, and the accounts or contracts (such as ABS-021) that act on
/// resolutions.
pub fn refunds(
    service_name: &str,
    payment_contracts: &[Address],
    resolvers: &[Address],
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(service_name);
    addresses(&mut e, payment_contracts);
    addresses(&mut e, resolvers);
    e.finish()
}
