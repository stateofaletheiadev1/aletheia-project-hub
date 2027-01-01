//! Vaults are set up once (ADR-084): `VEMPTY` writes a zero balance over whatever a vault
//! holds, and the coins it held stay at the contract's address where no instruction can reach
//! them. So it belongs in the constructor, before anything can be in the vault.
//!
//! This is not part of [`crate::verify_with`]. Deployment under protocol versions 1 to 4
//! accepts packages that break it, and the worker verifies every deployed package again before
//! running it: refusing one there would be a fail-stop on a contract that is already on chain.
//! The compiler, the command line and node admission ask here instead.

use std::collections::BTreeSet;

use aletheia_core::{AletheiaError, ErrorCode};

use crate::opcode::{Instr, Op};
use crate::package::{FLAG_CONSTRUCTOR, FLAG_REENTRANT, FunctionDef, Package};

fn refuse(package: &Package, slot: u16, why: &str) -> AletheiaError {
    let vault = package
        .storage
        .get(usize::from(slot))
        .and_then(|s| package.text(s.name))
        .unwrap_or("?");
    AletheiaError::new(
        ErrorCode::VmVerifyFailed,
        format!("vault '{vault}' is set to empty {why}: coins in it would be lost"),
    )
}

/// The function's instructions. Words that do not decode are left to the verifier.
fn instructions<'a>(package: &'a Package, f: &FunctionDef) -> impl Iterator<Item = Instr> + 'a {
    let start = usize::try_from(f.code_offset).unwrap_or(usize::MAX);
    let len = usize::try_from(f.code_len).unwrap_or(usize::MAX);
    package
        .code
        .get(start..start.saturating_add(len))
        .unwrap_or_default()
        .chunks_exact(4)
        .filter_map(|word| Instr::decode(word.try_into().ok()?))
}

/// What may have been paid into by the current instruction of the constructor.
struct Reached<'a> {
    package: &'a Package,
    vaults: BTreeSet<u16>,
    functions: BTreeSet<u8>,
}

impl Reached<'_> {
    /// Adds every vault the function, or anything it calls, pays into. Each function is read
    /// once, whatever the package says.
    fn call(&mut self, function: u8) {
        let mut pending = vec![function];
        while let Some(index) = pending.pop() {
            if !self.functions.insert(index) {
                continue;
            }
            let Some(f) = self.package.functions.get(usize::from(index)) else {
                continue;
            };
            for instr in instructions(self.package, f) {
                match instr.op {
                    Op::VDeposit => {
                        self.vaults.insert(u16::from(instr.b));
                    }
                    Op::Call => pending.push(instr.b),
                    Op::XCall | Op::XTry => pending.extend(self.reentrant()),
                    _ => {}
                }
            }
        }
    }

    /// Another contract can call back into these while the constructor waits for it.
    fn reentrant(&self) -> Vec<u8> {
        (0u8..=u8::MAX)
            .zip(&self.package.functions)
            .filter(|(_, f)| f.flags & FLAG_REENTRANT != 0)
            .map(|(index, _)| index)
            .collect()
    }
}

/// Refuses a package that could set a vault to empty while it holds coins: outside the
/// constructor, inside a loop, or after something may have been paid into that vault. Jumps go
/// forward and only `LOOP` goes back, so reading the constructor once from top to bottom sees
/// every deposit that can come first.
///
/// Expects a package the verifier accepts; on any other it returns without panicking.
pub fn vaults_start_empty(package: &Package) -> Result<(), AletheiaError> {
    for f in &package.functions {
        let instrs: Vec<Instr> = instructions(package, f).collect();
        if f.flags & FLAG_CONSTRUCTOR == 0 {
            if let Some(reset) = instrs.iter().find(|i| i.op == Op::VEmpty) {
                return Err(refuse(package, reset.bx(), "outside the constructor"));
            }
            continue;
        }
        // The last loop end whose body begins at or before each instruction, read backwards.
        let mut loop_from = usize::MAX;
        let mut in_loop: BTreeSet<usize> = BTreeSet::new();
        for (pc, instr) in instrs.iter().enumerate().rev() {
            if instr.op == Op::Loop {
                loop_from = loop_from.min(usize::from(instr.bx()));
            }
            if instr.op == Op::VEmpty && pc >= loop_from {
                in_loop.insert(pc);
            }
        }
        let mut reached = Reached {
            package,
            vaults: BTreeSet::new(),
            functions: BTreeSet::new(),
        };
        for (pc, instr) in instrs.iter().enumerate() {
            match instr.op {
                Op::VDeposit => {
                    reached.vaults.insert(u16::from(instr.b));
                }
                Op::Call => reached.call(instr.b),
                Op::XCall | Op::XTry => {
                    for function in reached.reentrant() {
                        reached.call(function);
                    }
                }
                Op::VEmpty if in_loop.contains(&pc) => {
                    return Err(refuse(package, instr.bx(), "inside a loop"));
                }
                Op::VEmpty if reached.vaults.contains(&instr.bx()) => {
                    return Err(refuse(package, instr.bx(), "after coins may be in it"));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
