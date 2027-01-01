//! Vaults are set up once (ADR-084): hand-built packages the verifier accepts, and whether the
//! vault rule lets them through.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use aletheia_core::{ErrorCode, Hash32};
use aletheia_vm::package::{
    EFFECT_CHANGES_STORAGE, EFFECT_RECEIVES_COINS, FLAG_CONSTRUCTOR, FLAG_ENTRY, FORMAT_VERSION,
    StorageSlot,
};
use aletheia_vm::{
    Constant, FunctionDef, Instr, Op, Package, TypeDef, vaults_start_empty, verify, verify_bytes,
};

const SIGNER: u16 = 0;
const COINS: u16 = 1;
const VAULT: u16 = 2;
const COUNT: u16 = 3;

const EMPTY: Instr = Instr::abx(Op::VEmpty, 0, 0);
const EMPTY_OTHER: Instr = Instr::abx(Op::VEmpty, 0, 1);
const DEPOSIT: Instr = Instr::abc(Op::VDeposit, 1, 0, 0);
const DONE: Instr = Instr::abc(Op::RetV, 0, 0, 0);

/// Functions of `(Signer, Coins)` with a counter register, over two vaults.
fn package(functions: &[(u8, &[Instr])]) -> Package {
    let mut code = Vec::new();
    let mut defs = Vec::new();
    for (flags, instrs) in functions {
        let bytes: Vec<u8> = instrs.iter().flat_map(|i| i.encode()).collect();
        let private = *flags == 0;
        defs.push(FunctionDef {
            name: 0,
            params: if private { 1 } else { 2 },
            returns: None,
            flags: *flags,
            effects: EFFECT_CHANGES_STORAGE | EFFECT_RECEIVES_COINS,
            registers: if private {
                vec![COINS, COINS, COUNT]
            } else {
                vec![SIGNER, COINS, COUNT]
            },
            code_offset: u32::try_from(code.len()).unwrap(),
            code_len: u32::try_from(bytes.len()).unwrap(),
        });
        code.extend(bytes);
    }
    Package {
        format: FORMAT_VERSION,
        arno_version: 1,
        compiler: "test".to_owned(),
        source_hash: Hash32::ZERO,
        name: 0,
        constants: vec![Constant::Text(b"safe".to_vec())],
        types: vec![
            TypeDef::Signer,
            TypeDef::Coins { asset: 1 },
            TypeDef::Vault { asset: 1 },
            TypeDef::U64,
        ],
        functions: defs,
        storage: vec![StorageSlot { name: 0, ty: VAULT }; 2],
        errors: Vec::new(),
        events: Vec::new(),
        calls: Vec::new(),
        code,
    }
}

fn accepted(functions: &[(u8, &[Instr])]) {
    let p = package(functions);
    verify(&p).unwrap();
    vaults_start_empty(&p).unwrap();
}

/// The verifier must accept it: it is the vault rule that refuses, not another one.
fn refused(functions: &[(u8, &[Instr])], why: &str) {
    let p = package(functions);
    verify(&p).unwrap();
    verify_bytes(&p.to_bytes()).unwrap();
    let error = vaults_start_empty(&p).unwrap_err();
    assert_eq!(error.code(), ErrorCode::VmVerifyFailed);
    assert!(!error.is_fail_stop());
    assert!(error.detail().contains(why), "{error}");
}

#[test]
fn a_constructor_sets_vaults_up_and_then_fills_them() {
    accepted(&[(FLAG_CONSTRUCTOR, &[EMPTY, DEPOSIT, EMPTY_OTHER, DONE])]);
}

#[test]
fn an_entry_or_private_function_never_resets_a_vault() {
    let why = "'safe' is set to empty outside the constructor";
    refused(&[(FLAG_ENTRY, &[DEPOSIT, EMPTY, DONE])], why);
    let take = Instr::abc(Op::VDeposit, 0, 0, 0);
    refused(&[(0, &[take, EMPTY, DONE])], why);
}

#[test]
fn a_constructor_does_not_reset_a_vault_it_has_paid_into() {
    let why = "after coins may be in it";
    refused(&[(FLAG_CONSTRUCTOR, &[DEPOSIT, EMPTY, DONE])], why);
    // Through a function it calls, which calls another.
    let take = Instr::abc(Op::VDeposit, 0, 0, 0);
    let pass_on = Instr::abc(Op::Call, 0, 2, 0);
    let pay = Instr::abc(Op::Call, 1, 1, 0);
    let helpers: [(u8, &[Instr]); 2] = [(0, &[pass_on, DONE]), (0, &[take, DONE])];
    let with = |body: &[Instr]| {
        let p = package(&[(FLAG_CONSTRUCTOR, body), helpers[0], helpers[1]]);
        verify(&p).unwrap();
        vaults_start_empty(&p)
    };
    assert!(with(&[EMPTY, pay, EMPTY_OTHER, DONE]).is_ok());
    assert!(
        with(&[pay, EMPTY, DONE])
            .unwrap_err()
            .detail()
            .contains(why)
    );
}

#[test]
fn a_constructor_does_not_reset_a_vault_in_a_loop() {
    let limit = Instr::abx(Op::LoadI, 2, 3);
    let back = Instr::abx(Op::Loop, 2, 1);
    refused(
        &[(FLAG_CONSTRUCTOR, &[limit, EMPTY, back, DEPOSIT, DONE])],
        "inside a loop",
    );
    accepted(&[(
        FLAG_CONSTRUCTOR,
        &[
            limit,
            EMPTY_OTHER,
            EMPTY,
            Instr::abx(Op::Loop, 2, 3),
            DEPOSIT,
            DONE,
        ],
    )]);
}

#[test]
fn a_package_that_was_never_verified_does_not_panic() {
    let mut p = package(&[(FLAG_CONSTRUCTOR, &[Instr::abc(Op::Call, 0, 0, 0), DONE])]);
    vaults_start_empty(&p).unwrap(); // calls itself
    p.functions[0].code_offset = u32::MAX;
    vaults_start_empty(&p).unwrap();
    p.functions.clear();
    vaults_start_empty(&p).unwrap();
}
