//! ABS-030 cross-contract communication, off chain (docs/abs/standards/ABS-030.md).
//!
//! Contracts call each other with the protocol version 4 call model (ADR-079). ABS-030 names
//! the parts of that model and adds what the VM leaves to the contracts. This module gives
//! tools the same view the chain has: the operation id of a routine, the correlation id of
//! an operation, and which contract refused a call with which of its declared errors
//! (ADR-081).

use aletheia_vm::{Package, signature};

use crate::conventions;
use crate::digest::{Encoder, hash_of};

/// The operation id of `routine` in `package`: the call signature hash both sides of a call
/// compute (ADR-079 decision 4). `None` when there is no such public routine, or when a type
/// in its signature cannot cross a call.
pub fn operation_id(package: &Package, routine: &str) -> Option<[u8; 32]> {
    let f = package
        .functions
        .iter()
        .find(|f| package.text(f.name) == Some(routine))?;
    signature::of_function(package, f)
        .ok()
        .map(|hash| *hash.as_bytes())
}

/// The correlation id of the `seq`-th value-moving operation the contract at `origin` starts on
/// chain `chain`: `hashOf(Correlation { "abs030.correlation", chain, origin, seq })`.
pub fn correlation_id(chain: u32, origin: &[u8; 20], seq: u64) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text("abs030.correlation")
        .u32(chain)
        .address(origin)
        .u64(seq);
    hash_of(&e.finish())
}

/// A refused call: the contract that executed `ABORT`, at any depth of the call tree, and the
/// index of the error in that contract's package (ADR-081 decision 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub contract: [u8; 20],
    pub error_index: u16,
}

/// A declared error a refusal resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredError {
    pub name: String,
    /// The ABS code from the error's message; `None` for a contract outside ABS.
    pub code: Option<u32>,
    pub message: String,
}

impl Refusal {
    /// Reads a receipt's return data after `VM_CONTRACT_ABORTED` or `VM_CALL_FAILED`. Any
    /// other length (a success, or a failure that was not an abort) is not a refusal.
    pub fn decode(return_data: &[u8]) -> Option<Refusal> {
        let (contract, index) = return_data.split_first_chunk::<20>()?;
        let index: [u8; 2] = index.try_into().ok()?;
        Some(Refusal {
            contract: *contract,
            error_index: u16::from_le_bytes(index),
        })
    }

    /// The error in the refusing contract's package, which the caller reads from chain by the
    /// contract's code hash.
    pub fn error(&self, package: &Package) -> Option<DeclaredError> {
        let error = package.errors.get(usize::from(self.error_index))?;
        let message = package.text(error.message)?.to_owned();
        Some(DeclaredError {
            name: package.text(error.name)?.to_owned(),
            code: conventions::error_code(&message),
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_exactly_an_address_and_an_index() {
        let mut data = vec![7u8; 20];
        data.extend_from_slice(&300u16.to_le_bytes());
        assert_eq!(
            Refusal::decode(&data),
            Some(Refusal {
                contract: [7; 20],
                error_index: 300
            })
        );
        for len in [0usize, 20, 21, 23, 64] {
            assert_eq!(Refusal::decode(&vec![1; len]), None, "{len}");
        }
    }

    #[test]
    fn correlation_ids_bind_chain_origin_and_sequence() {
        let a = correlation_id(7771, &[1; 20], 1);
        assert_ne!(a, correlation_id(7770, &[1; 20], 1));
        assert_ne!(a, correlation_id(7771, &[2; 20], 1));
        assert_ne!(a, correlation_id(7771, &[1; 20], 2));
        assert_eq!(a, correlation_id(7771, &[1; 20], 1));
    }
}
