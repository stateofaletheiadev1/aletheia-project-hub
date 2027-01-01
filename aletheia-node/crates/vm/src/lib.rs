//! The Arno VM (spec Sections 27-29): the bytecode format, the deploy-time verifier (which
//! the compiler also runs on everything it emits), and the metered interpreter.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod cost;
pub mod interp;
pub mod opcode;
pub mod package;
pub mod signature;
pub mod trap;
pub mod value;
pub mod vaults;
pub mod verifier;
pub mod wire;
pub mod worker;

pub use interp::{
    CallFailure, CallRequest, CallReturn, ChainInfo, Failure, Host, Outcome, run, run_with,
};
pub use opcode::{HostFn, Instr, Op};
pub use package::{CallSig, Constant, FunctionDef, Package, TypeDef};
pub use trap::Trap;
pub use value::Value;
pub use vaults::vaults_start_empty;
pub use verifier::{verify, verify_bytes, verify_bytes_with, verify_with};

/// The BLAKE3 derive-key context of `hashOf` (ADR-080). Off-chain signers reproduce a
/// contract's digest with this context over the value's canonical (ACE) encoding.
pub const HASH_OF_CONTEXT: &str = "ALETHEIA/ARNO-HASH/v1";

/// The `hashOf` digest of an already encoded value.
pub fn hash_of_encoding(encoding: &[u8]) -> [u8; 32] {
    blake3::derive_key(HASH_OF_CONTEXT, encoding)
}
