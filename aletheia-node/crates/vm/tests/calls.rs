//! Contract-to-contract calls in the VM (ADR-079): package format 2, its version gate, call
//! signature hashes, `XCALL`/`XTRY` semantics against a host, the new host functions, and the
//! worker protocol messages that carry calls. Also `hashOf` (ADR-080), the other format-2
//! host function contracts use to derive record ids and signed digests.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use aletheia_core::{ErrorCode, Hash32};
use aletheia_vm::cost;
use aletheia_vm::package::{
    EFFECT_CALLS_CONTRACTS, EFFECT_RECEIVES_COINS, EFFECT_SENDS_COINS, FORMAT_VERSION,
    FORMAT_VERSION_2, LATEST_FORMAT,
};
use aletheia_vm::wire::{HostReply, WorkerMessage, read_frame, write_frame};
use aletheia_vm::{
    CallFailure, CallRequest, CallReturn, CallSig, ChainInfo, Constant, FunctionDef, Host, HostFn,
    Instr, Op, Package, Trap, TypeDef, Value, run, signature, verify_bytes, verify_bytes_with,
    verify_with,
};

const T_U64: u16 = 0;
const T_BOOL: u16 = 1;
const T_ADDR: u16 = 2;
const T_OPT_U64: u16 = 3;
const T_U32: u16 = 4;
const T_HASH: u16 = 5;
const T_OPT_HASH: u16 = 6;
const T_COINS: u16 = 7;
const T_MAP: u16 = 8;

// Constant indices (texts).
const K_PACKAGE: u16 = 0;
const K_FN: u16 = 1;
const K_GET: u16 = 2;
const K_PING: u16 = 3;

const TARGET: [u8; 20] = [0x33; 20];
const SELF: [u8; 20] = [0x22; 20];

fn function(params: u8, registers: Vec<u16>, returns: Option<u16>, effects: u8) -> FunctionDef {
    FunctionDef {
        name: K_FN,
        params,
        returns,
        flags: 0,
        effects,
        registers,
        code_offset: 0,
        code_len: 0,
    }
}

fn types() -> Vec<TypeDef> {
    vec![
        TypeDef::U64,
        TypeDef::Bool,
        TypeDef::Address,
        TypeDef::Optional { elem: T_U64 },
        TypeDef::U32,
        TypeDef::Hash,
        TypeDef::Optional { elem: T_HASH },
        TypeDef::Coins { asset: 1 },
        TypeDef::Map {
            key: T_U64,
            value: T_U64,
        },
    ]
}

/// `get(UInt64) returns UInt64` and `ping()`.
fn calls() -> Vec<CallSig> {
    vec![
        CallSig {
            name: K_GET,
            signer: false,
            params: vec![T_U64],
            returns: Some(T_U64),
        },
        CallSig {
            name: K_PING,
            signer: false,
            params: vec![],
            returns: None,
        },
    ]
}

fn package(format: u16, functions: Vec<(FunctionDef, Vec<Instr>)>) -> Package {
    let mut code = Vec::new();
    let mut defs = Vec::new();
    for (mut f, instrs) in functions {
        let bytes: Vec<u8> = instrs.iter().flat_map(|i| i.encode()).collect();
        f.code_offset = u32::try_from(code.len()).unwrap();
        f.code_len = u32::try_from(bytes.len()).unwrap();
        code.extend(bytes);
        defs.push(f);
    }
    Package {
        format,
        arno_version: 0x0002,
        compiler: "test".to_owned(),
        source_hash: Hash32::ZERO,
        name: K_PACKAGE,
        constants: vec![
            Constant::Text(b"Caller".to_vec()),
            Constant::Text(b"f".to_vec()),
            Constant::Text(b"get".to_vec()),
            Constant::Text(b"ping".to_vec()),
        ],
        types: types(),
        functions: defs,
        storage: Vec::new(),
        errors: Vec::new(),
        events: Vec::new(),
        calls: if format >= FORMAT_VERSION_2 {
            calls()
        } else {
            Vec::new()
        },
        code,
    }
}

/// `f(Address target, UInt64 x) returns UInt64 { return target.get(x); }`
fn xcall() -> (FunctionDef, Vec<Instr>) {
    (
        function(
            2,
            vec![T_ADDR, T_U64, T_U64],
            Some(T_U64),
            EFFECT_CALLS_CONTRACTS,
        ),
        vec![Instr::abc(Op::XCall, 0, 0, 2), Instr::abc(Op::Ret, 2, 0, 0)],
    )
}

/// `f(Address target, UInt64 x) returns Optional of UInt64 { return try target.get(x); }`
fn xtry() -> (FunctionDef, Vec<Instr>) {
    (
        function(
            2,
            vec![T_ADDR, T_U64, T_OPT_U64],
            Some(T_OPT_U64),
            EFFECT_CALLS_CONTRACTS,
        ),
        vec![Instr::abc(Op::XTry, 0, 0, 2), Instr::abc(Op::Ret, 2, 0, 0)],
    )
}

/// `f(Address target) returns Boolean { return try target.ping(); }`
fn xtry_ping() -> (FunctionDef, Vec<Instr>) {
    (
        function(
            1,
            vec![T_ADDR, T_BOOL],
            Some(T_BOOL),
            EFFECT_CALLS_CONTRACTS,
        ),
        vec![Instr::abc(Op::XTry, 0, 1, 1), Instr::abc(Op::Ret, 1, 0, 0)],
    )
}

fn rejected(p: &Package) -> String {
    let error = verify_with(p, LATEST_FORMAT).expect_err("must be rejected");
    assert_eq!(error.code(), ErrorCode::VmVerifyFailed, "{error}");
    error.detail().to_owned()
}

/// What the host answers to the next contract call.
#[derive(Debug, Clone)]
enum Answer {
    Return(Option<Vec<u8>>, u64),
    Fail(Trap, u64),
}

#[derive(Debug)]
struct CallHost {
    answer: Answer,
    requests: Vec<CallRequest>,
    deployed: Option<[u8; 32]>,
}

impl CallHost {
    fn answering(answer: Answer) -> CallHost {
        CallHost {
            answer,
            requests: Vec::new(),
            deployed: None,
        }
    }
}

impl Host for CallHost {
    fn chain(&self) -> ChainInfo {
        ChainInfo {
            height: 1,
            slot: 1,
            epoch: 0,
            protocol_time_ms: 0,
            tx_id: [0; 32],
            chain_id: 7770,
            contract: SELF,
            wide_constants: true,
        }
    }
    fn storage_contains(&mut self, _: u16, _: &[u8]) -> Result<bool, Trap> {
        Ok(false)
    }
    fn storage_read(&mut self, _: u16, _: &[u8]) -> Result<Option<Vec<u8>>, Trap> {
        Ok(None)
    }
    fn storage_write(&mut self, _: u16, _: &[u8], _: Option<&[u8]>) -> Result<(), Trap> {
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
    fn call_contract(&mut self, request: CallRequest) -> Result<CallReturn, CallFailure> {
        let tx_memory = request.tx_memory;
        self.requests.push(request);
        match self.answer.clone() {
            Answer::Return(returned, eu_used) => Ok(CallReturn {
                returned,
                eu_used,
                tx_memory,
            }),
            Answer::Fail(trap, eu_used) => Err(CallFailure {
                trap,
                eu_used,
                tx_memory,
            }),
        }
    }
    fn code_hash_of(&mut self, address: &[u8; 20]) -> Result<Option<[u8; 32]>, Trap> {
        Ok(self.deployed.filter(|_| *address == TARGET))
    }
}

fn u64_bytes(p: &Package, v: u64) -> Vec<u8> {
    aletheia_vm::value::to_bytes(p, T_U64, &Value::U64(v)).unwrap()
}

#[test]
fn format_2_round_trips_and_only_the_new_level_accepts_it() {
    let p = package(FORMAT_VERSION_2, vec![xcall(), xtry()]);
    let bytes = p.to_bytes();
    assert_eq!(verify_bytes_with(&bytes, LATEST_FORMAT).unwrap(), p);
    // Protocol versions 1 to 3 verify at format 1: the package is refused, not misread.
    let error = verify_bytes(&bytes).unwrap_err();
    assert_eq!(error.code(), ErrorCode::VmVerifyFailed);
    assert!(error.detail().contains("format"), "{}", error.detail());
}

#[test]
fn format_1_packages_keep_their_bytes() {
    let mut p = package(FORMAT_VERSION, vec![]);
    p.functions = Vec::new();
    p.code = Vec::new();
    let bytes = p.to_bytes();
    // A format-1 package has no call table in its encoding at all: adding the field to the
    // struct must not change one byte of what format 1 writes.
    let mut with_calls = p.clone();
    with_calls.format = FORMAT_VERSION_2;
    assert_ne!(with_calls.to_bytes(), bytes);
    assert_eq!(Package::from_bytes(&bytes).unwrap(), p);
}

#[test]
fn format_1_cannot_carry_calls_or_use_format_2_instructions() {
    let mut p = package(FORMAT_VERSION, vec![xcall()]);
    let detail = rejected(&p);
    assert!(detail.contains("XCALL needs package format 2"), "{detail}");
    p.calls = calls();
    let detail = rejected(&p);
    assert!(detail.contains("format"), "{detail}");

    let chain_id = (
        function(0, vec![T_U32], Some(T_U32), 0),
        vec![
            Instr::abx(Op::Host, 0, HostFn::ChainId.id()),
            Instr::abc(Op::Ret, 0, 0, 0),
        ],
    );
    let detail = rejected(&package(FORMAT_VERSION, vec![chain_id.clone()]));
    assert!(detail.contains("newer package format"), "{detail}");
    verify_with(&package(FORMAT_VERSION_2, vec![chain_id]), LATEST_FORMAT).unwrap();
}

#[test]
fn calls_need_the_calls_contracts_effect() {
    let (mut f, code) = xcall();
    f.effects = 0;
    let detail = rejected(&package(FORMAT_VERSION_2, vec![(f, code)]));
    assert!(detail.contains("contract call"), "{detail}");
}

#[test]
fn xcall_operands_must_match_the_signature() {
    let (mut f, code) = xcall();
    f.registers[1] = T_BOOL;
    let detail = rejected(&package(FORMAT_VERSION_2, vec![(f, code)]));
    assert!(detail.contains("call signature"), "{detail}");

    let (mut f, code) = xtry();
    f.registers[2] = T_U64;
    f.returns = Some(T_U64);
    let detail = rejected(&package(FORMAT_VERSION_2, vec![(f, code)]));
    assert!(detail.contains("optional"), "{detail}");

    let (f, mut code) = xcall();
    code[0] = Instr::abc(Op::XCall, 0, 9, 2);
    let detail = rejected(&package(FORMAT_VERSION_2, vec![(f, code)]));
    assert!(detail.contains("call signature 9"), "{detail}");
}

#[test]
fn coins_cross_only_by_xcall_and_only_with_sends_coins() {
    let mut p = package(
        FORMAT_VERSION_2,
        vec![(
            function(
                2,
                vec![T_ADDR, T_COINS],
                None,
                EFFECT_CALLS_CONTRACTS | EFFECT_SENDS_COINS | EFFECT_RECEIVES_COINS,
            ),
            vec![
                Instr::abc(Op::XCall, 0, 2, 0),
                Instr::abc(Op::RetV, 0, 0, 0),
            ],
        )],
    );
    p.calls.push(CallSig {
        name: K_GET,
        signer: false,
        params: vec![T_COINS],
        returns: None,
    });
    verify_with(&p, LATEST_FORMAT).unwrap();

    let mut no_effect = p.clone();
    no_effect.functions[0].effects = EFFECT_CALLS_CONTRACTS | EFFECT_RECEIVES_COINS;
    assert!(rejected(&no_effect).contains("passing coins"));

    let mut trying = p.clone();
    trying.functions[0].registers.push(T_BOOL);
    trying.code = [
        Instr::abc(Op::XTry, 0, 2, 2).encode(),
        Instr::abc(Op::RetV, 0, 0, 0).encode(),
    ]
    .concat();
    let detail = rejected(&trying);
    assert!(detail.contains("XTRY cannot pass coins"), "{detail}");
}

#[test]
fn types_that_cannot_cross_are_refused_in_call_signatures() {
    for params in [vec![T_MAP], vec![T_COINS, T_COINS]] {
        let mut p = package(FORMAT_VERSION_2, vec![]);
        p.calls.push(CallSig {
            name: K_GET,
            signer: false,
            params,
            returns: None,
        });
        let detail = rejected(&p);
        assert!(detail.contains("call signature 2"), "{detail}");
    }
    let mut p = package(FORMAT_VERSION_2, vec![]);
    p.calls.push(CallSig {
        name: K_GET,
        signer: false,
        params: vec![],
        returns: Some(T_COINS),
    });
    assert!(rejected(&p).contains("cannot cross"));
}

#[test]
fn signature_hashes_follow_structure_not_type_positions() {
    let a = package(FORMAT_VERSION_2, vec![]);
    let mut b = a.clone();
    // The same types in another order, with the call table renumbered to match.
    b.types.reverse();
    let last = u16::try_from(b.types.len() - 1).unwrap();
    for ty in &mut b.types {
        if let TypeDef::Optional { elem } | TypeDef::Map { key: elem, .. } = ty {
            *elem = last - *elem;
        }
        if let TypeDef::Map { value, .. } = ty {
            *value = last - *value;
        }
    }
    for sig in &mut b.calls {
        for p in &mut sig.params {
            *p = last - *p;
        }
        sig.returns = sig.returns.map(|r| last - r);
    }
    for k in 0..a.calls.len() {
        assert_eq!(
            signature::of_call(&a, &a.calls[k]).unwrap(),
            signature::of_call(&b, &b.calls[k]).unwrap()
        );
    }
    // Name, parameter types, result and the Signer flag each change the hash.
    let base = signature::of_call(&a, &a.calls[0]).unwrap();
    let mut changed = a.calls[0].clone();
    changed.name = K_PING;
    assert_ne!(signature::of_call(&a, &changed).unwrap(), base);
    let mut changed = a.calls[0].clone();
    changed.params = vec![T_U32];
    assert_ne!(signature::of_call(&a, &changed).unwrap(), base);
    let mut changed = a.calls[0].clone();
    changed.returns = None;
    assert_ne!(signature::of_call(&a, &changed).unwrap(), base);
    let mut changed = a.calls[0].clone();
    changed.signer = true;
    assert_ne!(signature::of_call(&a, &changed).unwrap(), base);
}

#[test]
fn a_callee_routine_hashes_like_the_callers_declaration() {
    // The callee: `get(Signer caller, UInt64 x) returns UInt64`. Its Signer is not part of
    // what the caller passes, only a flag.
    let mut callee = package(FORMAT_VERSION_2, vec![]);
    callee.types.push(TypeDef::Signer);
    let signer = u16::try_from(callee.types.len() - 1).unwrap();
    let routine = FunctionDef {
        name: K_GET,
        ..function(2, vec![signer, T_U64], Some(T_U64), 0)
    };
    let caller = package(FORMAT_VERSION_2, vec![]);
    let mut declared = caller.calls[0].clone();
    declared.signer = true;
    assert_eq!(
        signature::of_function(&callee, &routine).unwrap(),
        signature::of_call(&caller, &declared).unwrap()
    );
    assert_ne!(
        signature::of_function(&callee, &routine).unwrap(),
        signature::of_call(&caller, &caller.calls[0]).unwrap()
    );
}

#[test]
fn xcall_sends_the_request_and_decodes_the_result() {
    let p = package(FORMAT_VERSION_2, vec![xcall()]);
    verify_with(&p, LATEST_FORMAT).unwrap();
    let mut host = CallHost::answering(Answer::Return(Some(u64_bytes(&p, 43)), 700));
    let outcome = run(
        &p,
        0,
        vec![Value::Address(TARGET), Value::U64(42)],
        &mut host,
        100_000,
    )
    .unwrap();
    assert_eq!(outcome.returned, Some(Value::U64(43)));
    let request = &host.requests[0];
    assert_eq!(request.target, TARGET);
    assert_eq!(request.routine, "get");
    assert_eq!(request.args, u64_bytes(&p, 42));
    assert_eq!(request.coins, None);
    assert_eq!(
        request.signature,
        signature::of_call(&p, &p.calls[0]).unwrap().into_bytes()
    );
    // The callee ran on what the caller had left, and its EU is the caller's.
    assert!(request.eu_limit < 100_000 - cost::CONTRACT_CALL + 1);
    assert!(outcome.eu_used >= cost::CONTRACT_CALL + 700, "{outcome:?}");

    // The same call where the callee used nothing costs exactly 700 EU less.
    let mut cheap = CallHost::answering(Answer::Return(Some(u64_bytes(&p, 43)), 0));
    let cheaper = run(
        &p,
        0,
        vec![Value::Address(TARGET), Value::U64(42)],
        &mut cheap,
        100_000,
    )
    .unwrap();
    assert_eq!(outcome.eu_used - cheaper.eu_used, 700);
}

#[test]
fn a_failed_callee_fails_xcall_and_is_caught_by_xtry() {
    for trap in [
        Trap::Abort(0),
        Trap::Host(ErrorCode::VmCallTargetUnknown),
        Trap::Host(ErrorCode::VmCallSignatureMismatch),
        Trap::Host(ErrorCode::VmCallDepthExceeded),
        Trap::Host(ErrorCode::VmReentrancyRefused),
    ] {
        let p = package(FORMAT_VERSION_2, vec![xcall(), xtry()]);
        let args = || vec![Value::Address(TARGET), Value::U64(1)];

        let mut host = CallHost::answering(Answer::Fail(trap.clone(), 10));
        let failure = run(&p, 0, args(), &mut host, 100_000).unwrap_err();
        assert_eq!(
            failure.trap,
            Trap::Host(ErrorCode::VmCallFailed),
            "{trap:?}"
        );
        assert!(failure.eu_used >= cost::CONTRACT_CALL + 10);

        let mut host = CallHost::answering(Answer::Fail(trap.clone(), 10));
        let outcome = run(&p, 1, args(), &mut host, 100_000).unwrap();
        assert_eq!(outcome.returned, Some(Value::Optional(None)), "{trap:?}");
    }
}

#[test]
fn xtry_wraps_a_result_and_reports_a_routine_without_one_as_a_boolean() {
    let p = package(FORMAT_VERSION_2, vec![xtry(), xtry_ping()]);
    verify_with(&p, LATEST_FORMAT).unwrap();
    let mut host = CallHost::answering(Answer::Return(Some(u64_bytes(&p, 5)), 0));
    let outcome = run(
        &p,
        0,
        vec![Value::Address(TARGET), Value::U64(4)],
        &mut host,
        100_000,
    )
    .unwrap();
    assert_eq!(
        outcome.returned,
        Some(Value::Optional(Some(Box::new(Value::U64(5)))))
    );

    let mut host = CallHost::answering(Answer::Return(None, 0));
    let outcome = run(&p, 1, vec![Value::Address(TARGET)], &mut host, 100_000).unwrap();
    assert_eq!(outcome.returned, Some(Value::Bool(true)));
    let mut host = CallHost::answering(Answer::Fail(Trap::Abort(0), 0));
    let outcome = run(&p, 1, vec![Value::Address(TARGET)], &mut host, 100_000).unwrap();
    assert_eq!(outcome.returned, Some(Value::Bool(false)));
}

#[test]
fn running_out_of_eu_and_internal_errors_are_never_caught() {
    let p = package(FORMAT_VERSION_2, vec![xtry()]);
    let args = || vec![Value::Address(TARGET), Value::U64(1)];
    for trap in [Trap::OutOfEu, Trap::Internal("callee worker failed")] {
        let mut host = CallHost::answering(Answer::Fail(trap.clone(), 0));
        let failure = run(&p, 0, args(), &mut host, 100_000).unwrap_err();
        assert_eq!(failure.trap, trap);
    }
    // A callee claiming more EU than the caller had left exhausts the caller.
    let mut host = CallHost::answering(Answer::Return(Some(u64_bytes(&p, 1)), 1_000_000));
    let failure = run(&p, 0, args(), &mut host, 100_000).unwrap_err();
    assert_eq!(failure.trap, Trap::OutOfEu);
}

#[test]
fn a_result_that_does_not_decode_by_the_callers_type_is_a_signature_mismatch() {
    let p = package(FORMAT_VERSION_2, vec![xcall()]);
    let mut host = CallHost::answering(Answer::Return(Some(vec![1, 2]), 0));
    let failure = run(
        &p,
        0,
        vec![Value::Address(TARGET), Value::U64(1)],
        &mut host,
        100_000,
    )
    .unwrap_err();
    assert_eq!(failure.trap, Trap::Host(ErrorCode::VmCallSignatureMismatch));
    // A missing result is the same mismatch.
    let mut host = CallHost::answering(Answer::Return(None, 0));
    let failure = run(
        &p,
        0,
        vec![Value::Address(TARGET), Value::U64(1)],
        &mut host,
        100_000,
    )
    .unwrap_err();
    assert_eq!(failure.trap, Trap::Host(ErrorCode::VmCallSignatureMismatch));
}

#[test]
fn chain_id_own_address_and_code_hashes_come_from_the_host() {
    let host_fn = |f: HostFn, result: u16, registers: Vec<u16>, params: u8| {
        (
            function(params, registers, Some(result), 0),
            vec![
                Instr::abx(Op::Host, params, f.id()),
                Instr::abc(Op::Ret, params, 0, 0),
            ],
        )
    };
    let p = package(
        FORMAT_VERSION_2,
        vec![
            host_fn(HostFn::ChainId, T_U32, vec![T_U32], 0),
            host_fn(HostFn::ContractAddress, T_ADDR, vec![T_ADDR], 0),
            // R0 the address parameter; R1 the result, R2 its argument.
            (
                function(1, vec![T_ADDR, T_OPT_HASH, T_ADDR], Some(T_OPT_HASH), 0),
                vec![
                    Instr::abc(Op::Mov, 2, 0, 0),
                    Instr::abx(Op::Host, 1, HostFn::CodeHashOf.id()),
                    Instr::abc(Op::Ret, 1, 0, 0),
                ],
            ),
        ],
    );
    verify_with(&p, LATEST_FORMAT).unwrap();
    let mut host = CallHost::answering(Answer::Return(None, 0));
    host.deployed = Some([9; 32]);
    let returned = |f, args, host: &mut CallHost| run(&p, f, args, host, 100_000).unwrap().returned;
    assert_eq!(returned(0, vec![], &mut host), Some(Value::U32(7770)));
    assert_eq!(returned(1, vec![], &mut host), Some(Value::Address(SELF)));
    assert_eq!(
        returned(2, vec![Value::Address(TARGET)], &mut host),
        Some(Value::Optional(Some(Box::new(Value::Hash([9; 32])))))
    );
    assert_eq!(
        returned(2, vec![Value::Address(SELF)], &mut host),
        Some(Value::Optional(None))
    );
}

/// `f(T x) returns Hash { return hashOf(x); }` for a plain type `t`.
fn hash_of(t: u16) -> (FunctionDef, Vec<Instr>) {
    (
        function(1, vec![t, T_HASH, t], Some(T_HASH), 0),
        vec![
            Instr::abc(Op::Mov, 2, 0, 0),
            Instr::abx(Op::Host, 1, HostFn::HashOf.id()),
            Instr::abc(Op::Ret, 1, 0, 0),
        ],
    )
}

#[test]
fn hash_of_digests_the_canonical_encoding_under_its_own_context() {
    let p = package(FORMAT_VERSION_2, vec![hash_of(T_OPT_U64), hash_of(T_U64)]);
    verify_with(&p, LATEST_FORMAT).unwrap();
    let mut host = CallHost::answering(Answer::Return(None, 0));
    let mut digest =
        |f: u8, v: Value| match run(&p, f, vec![v], &mut host, 100_000).unwrap().returned {
            Some(Value::Hash(h)) => h,
            other => panic!("not a hash: {other:?}"),
        };
    let some = Value::Optional(Some(Box::new(Value::U64(5))));
    let encoding = aletheia_vm::value::to_bytes(&p, T_OPT_U64, &some).unwrap();
    assert_eq!(encoding, [1, 5, 0, 0, 0, 0, 0, 0, 0]);
    let expected = blake3::derive_key("ALETHEIA/ARNO-HASH/v1", &encoding);
    assert_eq!(digest(0, some), expected);
    assert_eq!(aletheia_vm::hash_of_encoding(&encoding), expected);
    // Domain-separated from plain BLAKE3, and the type shapes the bytes: Some(5) and the
    // bare 5 differ, as does Nothing.
    assert_ne!(expected, *blake3::hash(&encoding).as_bytes());
    assert_ne!(digest(1, Value::U64(5)), expected);
    assert_ne!(digest(0, Value::Optional(None)), expected);
}

#[test]
fn hash_of_is_format_2_metered_and_refuses_coins() {
    let detail = rejected(&package(FORMAT_VERSION, vec![hash_of(T_U64)]));
    assert!(detail.contains("newer package format"), "{detail}");

    // Coins have no canonical encoding to hash; even where the function may hold them, the
    // host function's type rule refuses them.
    let (mut f, code) = hash_of(T_COINS);
    f.effects = EFFECT_RECEIVES_COINS;
    rejected(&package(FORMAT_VERSION_2, vec![(f, code)]));

    let p = package(FORMAT_VERSION_2, vec![hash_of(T_U64)]);
    let mut host = CallHost::answering(Answer::Return(None, 0));
    let used = run(&p, 0, vec![Value::U64(1)], &mut host, 100_000)
        .unwrap()
        .eu_used;
    assert!(used >= cost::BLAKE3 + cost::BLAKE3_PER_64_BYTES, "{used}");
    let starved = run(&p, 0, vec![Value::U64(1)], &mut host, cost::BLAKE3).unwrap_err();
    assert_eq!(starved.trap, Trap::OutOfEu);
}

#[test]
fn call_messages_survive_the_worker_protocol() {
    let request = CallRequest {
        target: TARGET,
        routine: "get".to_owned(),
        signature: [5; 32],
        args: vec![1, 2, 3],
        coins: Some((1, u128::MAX)),
        eu_limit: 12_345,
        tx_memory: 678,
    };
    let messages = [
        WorkerMessage::Call(request.clone()),
        WorkerMessage::Call(CallRequest {
            coins: None,
            ..request
        }),
        WorkerMessage::CodeHash { address: TARGET },
        WorkerMessage::Done(Ok((Some(Value::U64(1)), 10, 20))),
        WorkerMessage::Done(Err((Trap::Host(ErrorCode::VmCallFailed), 10, 20))),
    ];
    for message in messages {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &message).unwrap();
        let back: WorkerMessage = read_frame(&mut buffer.as_slice()).unwrap().unwrap();
        assert_eq!(back, message);
    }
    let replies = [
        HostReply::Called(Ok(CallReturn {
            returned: Some(vec![4]),
            eu_used: 1,
            tx_memory: 2,
        })),
        HostReply::Called(Ok(CallReturn {
            returned: None,
            eu_used: 1,
            tx_memory: 2,
        })),
        HostReply::Called(Err(CallFailure {
            trap: Trap::Abort(3),
            eu_used: 4,
            tx_memory: 5,
        })),
        HostReply::Hash(Some([7; 32])),
        HostReply::Hash(None),
    ];
    for reply in replies {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &reply).unwrap();
        let back: HostReply = read_frame(&mut buffer.as_slice()).unwrap().unwrap();
        assert_eq!(back, reply);
    }
}
