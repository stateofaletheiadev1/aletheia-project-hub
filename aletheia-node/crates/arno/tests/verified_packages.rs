//! A package the verifier accepts never raises an internal error when it runs under protocol
//! version 4 rules (ADR-082).
//!
//! Execution treats `Trap::Internal` as a fault in the VM itself and stops the node rather than
//! fail the transaction, so it must be unreachable from any verified package, however it was
//! built. Every reference and ABS contract is compiled, then mutated many times over, the
//! way a hand-built package could differ from compiler output: constants of every size and
//! kind, instruction bytes, register types. Each mutant that still verifies runs every one of
//! its functions on an in-memory host, and no run may end in `Trap::Internal`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aletheia_arno::{SourceFile, compile};
use aletheia_vm::interp::{CallFailure, CallRequest, CallReturn};
use aletheia_vm::{
    ChainInfo, Constant, Host, Package, Trap, TypeDef, Value, run, value, verify_bytes_with,
};

/// Mutants tried per contract.
const MUTANTS: u32 = 200;
const EU: u64 = 2_000_000;
const LATEST_FORMAT: u16 = 2;
/// Integer edges: type boundaries and the signed 128-bit boundary.
const EDGES: [u128; 8] = [
    0,
    1,
    1 << 16,
    (1 << 64) - 1,
    1 << 64,
    u128::MAX >> 1,
    1 << 127,
    u128::MAX,
];

/// The host of a version 4 call: wide constants load (ADR-082).
#[derive(Default)]
struct MemoryHost {
    storage: BTreeMap<(u16, Vec<u8>), Vec<u8>>,
    /// Set for a host of versions 1 to 3.
    before_version_4: bool,
}

impl Host for MemoryHost {
    fn chain(&self) -> ChainInfo {
        ChainInfo {
            height: 10,
            slot: 10,
            epoch: 0,
            protocol_time_ms: 1_000,
            tx_id: [7; 32],
            chain_id: 7770,
            contract: [0x22; 20],
            wide_constants: !self.before_version_4,
        }
    }
    fn storage_contains(&mut self, slot: u16, key: &[u8]) -> Result<bool, Trap> {
        Ok(self.storage.contains_key(&(slot, key.to_vec())))
    }
    fn storage_read(&mut self, slot: u16, key: &[u8]) -> Result<Option<Vec<u8>>, Trap> {
        Ok(self.storage.get(&(slot, key.to_vec())).cloned())
    }
    fn storage_write(&mut self, slot: u16, key: &[u8], value: Option<&[u8]>) -> Result<(), Trap> {
        match value {
            Some(v) => self.storage.insert((slot, key.to_vec()), v.to_vec()),
            None => self.storage.remove(&(slot, key.to_vec())),
        };
        Ok(())
    }
    fn transfer(&mut self, _: u32, _: u128, _: &[u8; 20]) -> Result<(), Trap> {
        Ok(())
    }
    fn emit(&mut self, _: u16, _: Vec<[u8; 32]>, _: Vec<u8>) -> Result<(), Trap> {
        Ok(())
    }
    fn verify_ed25519(&self, _: &[u8; 32], _: &[u8; 32], _: &[u8; 64]) -> bool {
        false
    }
    /// As the node does for a call it cannot make: the callee is unknown.
    fn call_contract(&mut self, request: CallRequest) -> Result<CallReturn, CallFailure> {
        Err(CallFailure {
            trap: Trap::Host(aletheia_core::ErrorCode::VmCallTargetUnknown),
            eu_used: 0,
            tx_memory: request.tx_memory,
        })
    }
    fn code_hash_of(&mut self, _: &[u8; 20]) -> Result<Option<[u8; 32]>, Trap> {
        Ok(None)
    }
}

/// xorshift64*, seeded per contract: the same mutants on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n.max(1)).unwrap()).unwrap()
    }
    fn wide(&mut self) -> u128 {
        if self.next().is_multiple_of(2) {
            EDGES[self.below(EDGES.len())]
        } else {
            (u128::from(self.next()) << 64) | u128::from(self.next())
        }
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(root().join("examples/arno"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    for dir in std::fs::read_dir(root().join("abs/contracts/standards")).unwrap() {
        for file in std::fs::read_dir(dir.unwrap().path()).unwrap() {
            all.push(file.unwrap().path());
        }
    }
    all.retain(|p| p.extension().is_some_and(|e| e == "arno"));
    all.sort();
    all
}

fn compiled(path: &Path) -> Package {
    let file = SourceFile::new(
        path.file_name().unwrap().to_string_lossy().into_owned(),
        std::fs::read_to_string(path).unwrap(),
    );
    let bytes = compile(&file).unwrap_or_else(|_| panic!("{} compiles", path.display()));
    Package::from_bytes(&bytes).unwrap()
}

fn mutate(p: &mut Package, rng: &mut Rng) {
    match rng.below(5) {
        0 | 1 if !p.constants.is_empty() => {
            let i = rng.below(p.constants.len());
            p.constants[i] = match rng.below(4) {
                0 | 1 => Constant::Int(rng.wide()),
                2 => Constant::Bytes(vec![0x5A; rng.below(40)]),
                _ => Constant::Text(vec![b'a'; rng.below(40)]),
            };
        }
        2 if !p.functions.is_empty() => {
            let f = rng.below(p.functions.len());
            let types = u16::try_from(p.types.len()).unwrap();
            if let Some(r) = p.functions[f]
                .registers
                .get_mut(rng.below(usize::from(u8::MAX)))
            {
                *r = u16::try_from(rng.below(usize::from(types))).unwrap();
            }
        }
        _ if !p.code.is_empty() => {
            let i = rng.below(p.code.len());
            p.code[i] = u8::try_from(rng.below(256)).unwrap();
        }
        _ => {}
    }
}

/// Runs every function of `p` on fresh storage; panics on an internal error.
fn run_all(p: &Package, origin: &str) -> u32 {
    let mut runs = 0;
    for (index, f) in p.functions.iter().enumerate() {
        let Ok(function) = u8::try_from(index) else {
            continue;
        };
        // Arguments as the node passes them: a signer for a Signer, coins for Coins, the zero
        // value of anything else.
        let args: Result<Vec<_>, _> = f.registers[..usize::from(f.params)]
            .iter()
            .map(|t| match p.types.get(usize::from(*t)) {
                Some(TypeDef::Signer) => Ok(Value::Signer([0x11; 20])),
                Some(TypeDef::Coins { asset }) => Ok(Value::Coins {
                    asset: *asset,
                    amount: 5,
                }),
                _ => value::zero(p, *t),
            })
            .collect();
        let Ok(args) = args else { continue };
        if let Err(failure) = run(p, function, args, &mut MemoryHost::default(), EU) {
            assert!(
                !matches!(failure.trap, Trap::Internal(_)),
                "{origin}, function {index}: {:?}",
                failure.trap
            );
        }
        runs += 1;
    }
    runs
}

#[test]
fn no_verified_package_reaches_an_internal_error() {
    let mut verified = 0u32;
    let mut runs = 0u32;
    for path in sources() {
        let original = compiled(&path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        runs += run_all(&original, &name);
        // Every integer constant at every edge value, one at a time.
        for i in 0..original.constants.len() {
            if !matches!(original.constants[i], Constant::Int(_)) {
                continue;
            }
            for edge in EDGES {
                let mut mutant = original.clone();
                mutant.constants[i] = Constant::Int(edge);
                if let Ok(checked) = verify_bytes_with(&mutant.to_bytes(), LATEST_FORMAT) {
                    verified += 1;
                    runs += run_all(&checked, &format!("{name} constant {i} = {edge}"));
                }
            }
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ u64::try_from(original.code.len()).unwrap());
        for n in 0..MUTANTS {
            let mut mutant = original.clone();
            for _ in 0..=rng.below(3) {
                mutate(&mut mutant, &mut rng);
            }
            let Ok(checked) = verify_bytes_with(&mutant.to_bytes(), LATEST_FORMAT) else {
                continue;
            };
            verified += 1;
            runs += run_all(&checked, &format!("{name} mutant {n}"));
        }
    }
    // The search must actually exercise the interpreter, not only the verifier.
    assert!(verified > 1_000, "only {verified} mutants verified");
    assert!(runs > 10_000, "only {runs} runs");
}

#[test]
fn a_uint128_constant_of_2_pow_127_or_more_loads_as_itself_from_version_4() {
    let source = "contract T { version 0.1;\npublic view function F() returns UInt128 {\n  return 170141183460469231731687303715884105727;\n} }";
    let file = SourceFile::new("t.arno", source);
    let mut p = Package::from_bytes(&compile(&file).unwrap()).unwrap();
    for wanted in [1u128 << 127, u128::MAX, (1 << 127) + 12_345] {
        for c in &mut p.constants {
            if let Constant::Int(v) = c {
                *v = wanted;
            }
        }
        let checked = verify_bytes_with(&p.to_bytes(), LATEST_FORMAT).unwrap();
        let out = run(&checked, 0, Vec::new(), &mut MemoryHost::default(), EU).unwrap();
        assert_eq!(out.returned, Some(Value::U128(wanted)));
        // Versions 1 to 3 keep the old loading, so their history replays unchanged; nodes
        // keep such packages out of their blocks by admission policy instead.
        let mut old = MemoryHost {
            before_version_4: true,
            ..MemoryHost::default()
        };
        let failure = run(&checked, 0, Vec::new(), &mut old, EU).unwrap_err();
        assert_eq!(failure.trap, Trap::Internal("constant too large"));
    }
}
