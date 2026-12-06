//! ABS-014 Institutional Registry, end to end: `Abs014InstitutionalRegistry.arno` compiled by
//! the real compiler, deployed and driven by signed transactions on a devnet running protocol
//! version 4. Reads go through `/transactions/simulate` semantics (`Devnet::simulate`) and the
//! receipt's return data (ADR-081); refusals are identified by the contract error the receipt
//! names. Test names map to the conformance requirements in docs/abs/standards/ABS-014.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{abs_dir, conventions, interface, registry::Registry as Codes};
use aletheia_core::monetary::{ContractCall, ContractDeploy};
use aletheia_core::{AceEncode, Address, ErrorCode, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
use aletheia_vm::Package;

const DEPLOYER: usize = 0;
const R1: usize = 1;
const R2: usize = 2;
const R3: usize = 3;
const OUTSIDER: usize = 4;
const ADMIN_A: usize = 5;
const ADMIN_B: usize = 6;
const ADMIN_C: usize = 7;
const CLERK: usize = 8;
const ACCOUNTS: usize = 9;

const WINDOW: u64 = 20;
const DELAY: u64 = 12;
const EU: u64 = 20_000_000;

const ACTIVE: u16 = 0;
const SUSPENDED: u16 = 1;
const DISSOLVED: u16 = 2;
const MINISTRY: u16 = 0;
const AGENCY: u16 = 5;

fn source() -> String {
    std::fs::read_to_string(
        abs_dir()
            .join("contracts/standards/abs-014-institutional-registry")
            .join("Abs014InstitutionalRegistry.arno"),
    )
    .unwrap()
}

fn key_role() -> [u8; 32] {
    blake3_text("abs.role.institution.keys")
}

fn signing_role() -> [u8; 32] {
    blake3_text("abs.role.institution.sign")
}

// ---------------------------------------------------------------- encodings

#[derive(Clone)]
struct Reference {
    digest: [u8; 32],
    uri: String,
    schema: String,
}

fn basis(n: u8) -> Reference {
    Reference {
        digest: [n; 32],
        uri: format!("https://laws.example/act/{n}"),
        schema: "abs.act/v1".to_owned(),
    }
}

impl Reference {
    fn encode(&self, e: &mut Encoder) {
        e.hash(&self.digest).text(&self.uri).text(&self.schema);
    }
}

#[derive(Clone)]
struct Rep {
    account: [u8; 20],
    role: [u8; 32],
    from: u64,
    to: Option<u64>,
}

impl Rep {
    fn encode(&self, e: &mut Encoder) {
        e.address(&self.account).hash(&self.role).u64(self.from);
        match self.to {
            Some(to) => e.some().u64(to),
            None => e.nothing(),
        };
    }
}

#[derive(Clone)]
struct Registration {
    legal_name: String,
    short_code: String,
    category: u16,
    parent: Option<[u8; 32]>,
    act: Reference,
    keys: Vec<[u8; 32]>,
    rotation_threshold: u8,
    reps: Vec<Rep>,
}

impl Registration {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(&self.legal_name)
            .text(&self.short_code)
            .variant(self.category);
        match self.parent {
            Some(p) => e.some().hash(&p),
            None => e.nothing(),
        };
        self.act.encode(&mut e);
        e.count(self.keys.len());
        for k in &self.keys {
            e.fixed(k);
        }
        e.u8(self.rotation_threshold).count(self.reps.len());
        for r in &self.reps {
            r.encode(&mut e);
        }
        e.finish()
    }
}

fn rep_change(institution: &[u8; 32], rep: &Rep, basis: &Reference) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(institution);
    rep.encode(&mut e);
    basis.encode(&mut e);
    e.finish()
}

fn rep_removal(institution: &[u8; 32], account: &[u8; 20], role: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(institution).address(account).hash(role);
    basis(40).encode(&mut e);
    e.finish()
}

fn status_change(institution: &[u8; 32], basis: &Reference) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(institution);
    basis.encode(&mut e);
    e.finish()
}

fn registrar_change(registrars: &[[u8; 20]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(registrars.len());
    for r in registrars {
        e.address(r);
    }
    e.u8(threshold);
    basis(50).encode(&mut e);
    e.finish()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

// ---------------------------------------------------------------- the chain

struct World {
    net: Devnet,
    registry: Address,
    package: Package,
    reference: u8,
}

fn upgraded() -> Devnet {
    let mut net = Devnet::new(ACCOUNTS, 100 * ONE_AEY, 1_000_000_000 * ONE_ALNT);
    net.schedule_upgrade(2, 2);
    net.schedule_upgrade(3, 2);
    net.schedule_upgrade(4, 2);
    let to = net.address(1);
    let first = net.transfer(DEPLOYER, 0, to, aletheia_core::AssetId::AEY, 1);
    net.produce(vec![first]).unwrap();
    net
}

fn submit(net: &mut Devnet, from: usize, payload: Payload) -> Receipt {
    let nonce = net.next_nonce(from);
    let mut body = net.body(from, nonce, payload);
    body.fee.eu_limit = EU;
    body.fee.max_fee = u128::from(EU);
    let tx = net.sign(from, body);
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    executed.receipts[0].clone()
}

fn constructor_args(registrars: &[[u8; 20]], threshold: u8, window: u64, delay: u64) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(registrars.len());
    for r in registrars {
        e.address(r);
    }
    e.u8(threshold).u64(window).u64(delay);
    e.finish()
}

fn deploy_with(net: &mut Devnet, args: Vec<u8>) -> Result<(Address, Package), Box<Receipt>> {
    let bytes = aletheia_abs::compile("Abs014InstitutionalRegistry.arno", &source()).unwrap();
    let package = Package::from_bytes(&bytes).unwrap();
    let nonce = net.next_nonce(DEPLOYER);
    let r = submit(
        net,
        DEPLOYER,
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package: bytes,
            args,
            attach: None,
        })),
    );
    if r.status != ReceiptStatus::Success {
        return Err(Box::new(r));
    }
    let at = aletheia_crypto::address::contract_account(
        &net.network,
        &net.address(DEPLOYER),
        nonce,
        &package.code_hash(),
    );
    Ok((at, package))
}

fn world() -> World {
    let mut net = upgraded();
    let registrars: Vec<[u8; 20]> = [R1, R2, R3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let (registry, package) =
        deploy_with(&mut net, constructor_args(&registrars, 2, WINDOW, DELAY)).unwrap();
    World {
        net,
        registry,
        package,
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let registry = self.registry;
        submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: registry,
                routine: routine.to_owned(),
                args,
                attach: None,
            })),
        )
    }

    /// A view's result, read without committing anything.
    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        let nonce = self.net.next_nonce(DEPLOYER);
        let mut body = self.net.body(
            DEPLOYER,
            nonce,
            Payload::ContractCall(Box::new(ContractCall {
                contract: self.registry,
                routine: routine.to_owned(),
                args,
                attach: None,
            })),
        );
        body.fee.eu_limit = EU;
        body.fee.max_fee = u128::from(EU);
        let tx = self.net.sign(DEPLOYER, body);
        let r = self.net.simulate(&tx).unwrap();
        assert_eq!(r.status, ReceiptStatus::Success, "view {routine}: {r:?}");
        r.return_data
    }

    fn view_bool(&self, routine: &str, args: Vec<u8>) -> bool {
        let out = self.view(routine, args);
        assert_eq!(out.len(), 1);
        out[0] == 1
    }

    fn view_u64(&self, routine: &str, args: Vec<u8>) -> u64 {
        u64::from_le_bytes(self.view(routine, args).try_into().unwrap())
    }

    fn view_hash(&self, routine: &str, args: Vec<u8>) -> [u8; 32] {
        self.view(routine, args).try_into().unwrap()
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn epoch(&self) -> u64 {
        self.view_u64("registrarEpoch", Vec::new())
    }

    /// The action hash, computed off chain exactly as the contract does.
    fn action(&self, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(kind)
            .u32(7771)
            .address(&self.registry.to_bytes())
            .u64(self.epoch())
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn approve(&mut self, who: usize, action: &[u8; 32]) -> Receipt {
        self.call(who, "approve", action.to_vec())
    }

    /// Approves `params` for `kind` by R1 and R2, then has `executor` carry it out.
    fn authorised(&mut self, kind: &str, routine: &str, params: &[u8], executor: usize) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, params, &reference);
        for who in [R1, R2] {
            let r = self.approve(who, &action);
            assert_eq!(r.status, ReceiptStatus::Success, "approve: {r:?}");
        }
        self.call(executor, routine, cat(&[params, &reference]))
    }

    fn id(&self, code: &str) -> [u8; 32] {
        self.view_hash("institutionId", Encoder::new().text(code).finish())
    }

    fn registration(&self, code: &str) -> Registration {
        Registration {
            legal_name: format!("Ministry of {code}"),
            short_code: code.to_owned(),
            category: MINISTRY,
            parent: None,
            act: basis(1),
            keys: vec![[7; 32], [8; 32]],
            rotation_threshold: 2,
            reps: vec![
                Rep {
                    account: self.addr(ADMIN_A),
                    role: key_role(),
                    from: 0,
                    to: None,
                },
                Rep {
                    account: self.addr(ADMIN_B),
                    role: key_role(),
                    from: 0,
                    to: None,
                },
                Rep {
                    account: self.addr(ADMIN_C),
                    role: key_role(),
                    from: 0,
                    to: None,
                },
                Rep {
                    account: self.addr(CLERK),
                    role: signing_role(),
                    from: 0,
                    to: None,
                },
            ],
        }
    }

    fn register(&mut self, reg: &Registration) -> Receipt {
        self.authorised("abs014.register", "register", &reg.encode(), R3)
    }

    fn registered(&mut self, code: &str) -> [u8; 32] {
        let reg = self.registration(code);
        let r = self.register(&reg);
        assert_eq!(r.status, ReceiptStatus::Success, "register: {r:?}");
        self.id(code)
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        // Institution: id, legalName, shortCode, category, parent, act, keys, threshold,
        // representatives, status, registeredHeight. The status sits 10 bytes from the end.
        let out = self.view("get", id.to_vec());
        u16::from_le_bytes([out[out.len() - 10], out[out.len() - 9]])
    }

    fn is_rep(&self, id: &[u8; 32], who: usize, role: &[u8; 32]) -> bool {
        self.view_bool("isRepresentative", cat(&[id, &self.addr(who), role]))
    }

    fn has_key(&self, id: &[u8; 32], key: &[u8; 32]) -> bool {
        self.view_bool("hasKey", cat(&[id, key]))
    }

    fn history_head(&self) -> [u8; 32] {
        self.view_hash("historyHeadHash", Vec::new())
    }

    fn skip(&mut self, blocks: u64) {
        for _ in 0..blocks {
            self.net.produce(Vec::new()).unwrap();
        }
    }

    /// The contract error a receipt names (ADR-081), as declared.
    fn error_of(&self, r: &Receipt) -> String {
        assert_eq!(r.error(), Some(ErrorCode::VmContractAborted), "{r:?}");
        assert_eq!(r.return_data.len(), 22, "{r:?}");
        assert_eq!(&r.return_data[..20], &self.registry.to_bytes());
        let index = u16::from_le_bytes([r.return_data[20], r.return_data[21]]);
        let error = &self.package.errors[usize::from(index)];
        self.package.text(error.name).unwrap().to_owned()
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(self.error_of(r), error, "{r:?}");
    }
}

// ---------------------------------------------------------------- deployment, discovery

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    let codes = Codes::load().unwrap();
    assert!(conventions::check(&w.package, 14, &codes).is_empty());

    let set = w.view("registrarSet", Vec::new());
    let expected = {
        let mut e = Encoder::new();
        e.count(3);
        for i in [R1, R2, R3] {
            e.address(&w.addr(i));
        }
        e.finish()
    };
    assert_eq!(set, expected);
    assert_eq!(w.view("registrarThreshold", Vec::new()), vec![2]);
    assert_eq!(w.view_u64("registrarEpoch", Vec::new()), 1);
    assert_eq!(w.view_u64("approvalWindowBlocks", Vec::new()), WINDOW);
    assert_eq!(w.view_u64("keyDelayBlocks", Vec::new()), DELAY);
    assert_eq!(w.view_u64("historySize", Vec::new()), 0);
    assert_eq!(w.history_head(), [0; 32]);

    // The InterfaceIds the contract computed in its constructor are the ones its compiled
    // routines give: it cannot claim an interface it does not have.
    let core = interface::core_id();
    let own = interface::standard_id(&w.package, 14, 1).unwrap();
    let mut info = Encoder::new();
    info.u16(14)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&core)
        .hash(&own);
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert!(w.view_bool("supportsInterface", core.to_vec()));
    assert!(w.view_bool("supportsInterface", own.to_vec()));
    assert!(!w.view_bool("supportsInterface", [9; 32].to_vec()));
}

#[test]
fn c02_the_constructor_refuses_a_bad_registrar_set_or_settings() {
    let mut net = upgraded();
    let a = net.address(R1).to_bytes();
    let b = net.address(R2).to_bytes();
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (constructor_args(&[], 1, WINDOW, DELAY), "InvalidInput"),
        (constructor_args(&[a, b], 0, WINDOW, DELAY), "InvalidInput"),
        (constructor_args(&[a, b], 3, WINDOW, DELAY), "InvalidInput"),
        (constructor_args(&[a, a], 1, WINDOW, DELAY), "AlreadyExists"),
        (
            constructor_args(&[a, [0; 20]], 1, WINDOW, DELAY),
            "ZeroAddress",
        ),
        (constructor_args(&[a, b], 1, 9, DELAY), "InvalidInput"),
        (constructor_args(&[a, b], 1, WINDOW, 9), "InvalidInput"),
    ];
    let bytes = aletheia_abs::compile("x.arno", &source()).unwrap();
    let package = Package::from_bytes(&bytes).unwrap();
    for (args, wanted) in cases {
        let r = deploy_with(&mut net, args).unwrap_err();
        assert_eq!(r.error(), Some(ErrorCode::VmContractAborted), "{r:?}");
        let index = u16::from_le_bytes([r.return_data[20], r.return_data[21]]);
        let name = package
            .text(package.errors[usize::from(index)].name)
            .unwrap();
        assert_eq!(name, wanted);
    }
    deploy_with(&mut net, constructor_args(&[a, b], 2, 10, 10)).unwrap();
}

// ---------------------------------------------------------------- registrar approvals

#[test]
fn c03_the_action_hash_is_the_off_chain_digest_and_binds_the_registry() {
    let mut w = world();
    let params = w.registration("FIN").encode();
    let reference = [3; 32];
    let on_chain = w.view_hash(
        "actionHash",
        cat(&[
            &Encoder::new().text("abs014.register").finish(),
            &hash_of(&params),
            &reference,
        ]),
    );
    assert_eq!(on_chain, w.action("abs014.register", &params, &reference));

    // A second registry gives another hash for the same change: approvals cannot cross.
    let registrars = vec![w.addr(R1), w.addr(R2)];
    let (other, _) =
        deploy_with(&mut w.net, constructor_args(&registrars, 2, WINDOW, DELAY)).unwrap();
    let mine = w.registry;
    w.registry = other;
    assert_ne!(w.action("abs014.register", &params, &reference), on_chain);
    w.registry = mine;
}

#[test]
fn c04_a_change_needs_the_threshold_runs_once_and_only_by_a_registrar() {
    let mut w = world();
    let reg = w.registration("FIN");
    let params = reg.encode();
    let reference = w.next_reference();
    let action = w.action("abs014.register", &params, &reference);
    let args = cat(&[&params, &reference]);

    let r = w.call(R3, "register", args.clone());
    w.refused(&r, "ThresholdNotMet");
    w.approve(R1, &action);
    assert_eq!(w.view("approvalOf", action.to_vec())[0], 1);
    let r = w.call(R3, "register", args.clone());
    w.refused(&r, "ThresholdNotMet");
    w.approve(R2, &action);
    let r = w.call(OUTSIDER, "register", args.clone());
    w.refused(&r, "Unauthorized");

    let r = w.call(R3, "register", args.clone());
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(w.view_bool("isExecuted", action.to_vec()));
    let r = w.call(R3, "register", args);
    w.refused(&r, "Replay");
    let r = w.approve(R3, &action);
    w.refused(&r, "Replay");
}

#[test]
fn c05_approvals_can_be_revoked_and_expire() {
    let mut w = world();
    let params = w.registration("FIN").encode();
    let reference = w.next_reference();
    let action = w.action("abs014.register", &params, &reference);

    let r = w.approve(OUTSIDER, &action);
    w.refused(&r, "Unauthorized");
    assert_eq!(w.approve(R1, &action).status, ReceiptStatus::Success);
    let r = w.approve(R1, &action);
    w.refused(&r, "AlreadyExists");
    let r = w.call(R1, "revokeApproval", action.to_vec());
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.call(R1, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    let r = w.call(OUTSIDER, "revokeApproval", action.to_vec());
    w.refused(&r, "Unauthorized");
    assert_eq!(w.view("approvalOf", action.to_vec()), vec![0; 9]);

    // The window runs from the first approval; a late second approval is refused.
    w.approve(R1, &action);
    w.skip(WINDOW + 1);
    let r = w.approve(R2, &action);
    w.refused(&r, "Expired");
    // A fresh reference starts a fresh window.
    let reference = w.next_reference();
    let action = w.action("abs014.register", &params, &reference);
    w.approve(R1, &action);
    w.approve(R2, &action);
    w.skip(WINDOW + 1);
    let r = w.call(R3, "register", cat(&[&params, &reference]));
    w.refused(&r, "Expired");
}

#[test]
fn c06_replacing_the_registrars_voids_approvals_given_before() {
    let mut w = world();
    let params = w.registration("FIN").encode();
    let reference = w.next_reference();
    let stale = w.action("abs014.register", &params, &reference);
    w.approve(R1, &stale);
    w.approve(R2, &stale);

    let set = vec![w.addr(R1), w.addr(R2), w.addr(OUTSIDER)];
    let r = w.authorised(
        "abs014.replaceRegistrars",
        "replaceRegistrars",
        &registrar_change(&set, 3),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.view_u64("registrarEpoch", Vec::new()), 2);
    assert!(w.view_bool("isRegistrar", w.addr(OUTSIDER).to_vec()));
    assert!(!w.view_bool("isRegistrar", w.addr(R3).to_vec()));

    // The old approvals were for epoch 1: the same change now needs fresh ones, from three.
    let r = w.call(R1, "register", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    let fresh = w.action("abs014.register", &params, &reference);
    assert_ne!(fresh, stale);
    for who in [R1, R2, OUTSIDER] {
        w.approve(who, &fresh);
    }
    let r = w.call(OUTSIDER, "register", cat(&[&params, &reference]));
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.approve(R3, &w.action("abs014.register", &params, &[99; 32]));
    w.refused(&r, "Unauthorized");

    // A registrar set the constructor would refuse is refused here too.
    let params = registrar_change(&[w.addr(R1)], 2);
    let reference = w.next_reference();
    let action = w.action("abs014.replaceRegistrars", &params, &reference);
    for who in [R1, R2, OUTSIDER] {
        w.approve(who, &action);
    }
    let r = w.call(R1, "replaceRegistrars", cat(&[&params, &reference]));
    w.refused(&r, "InvalidInput");
}

// ---------------------------------------------------------------- registration and reads

#[test]
fn c07_registration_stores_the_institution_and_its_history() {
    let mut w = world();
    let reg = w.registration("FIN");
    let r = w.register(&reg);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let height = r.height;
    let id = w.id("FIN");

    let mut seed = Encoder::new();
    seed.text("abs014.institution")
        .u32(7771)
        .address(&w.registry.to_bytes())
        .text("FIN");
    assert_eq!(
        id,
        hash_of(&seed.finish()),
        "the id is the documented digest"
    );
    assert!(w.view_bool("isRegistered", id.to_vec()));
    assert!(!w.view_bool("isRegistered", w.id("ENV").to_vec()));

    let mut e = Encoder::new();
    e.hash(&id)
        .text(&reg.legal_name)
        .text("FIN")
        .variant(MINISTRY)
        .nothing();
    reg.act.encode(&mut e);
    e.count(2)
        .fixed(&[7; 32])
        .fixed(&[8; 32])
        .u8(2)
        .count(reg.reps.len());
    for rep in &reg.reps {
        rep.encode(&mut e);
    }
    e.variant(ACTIVE).u64(height);
    assert_eq!(w.view("get", id.to_vec()), e.finish());

    // The event: envelope, then short code, class and basis.
    let event = r.events.last().unwrap();
    assert_eq!(event.emitter, w.registry);
    let mut data = Encoder::new();
    data.u16(14)
        .u64(1 << 32)
        .hash(&id)
        .address(&w.addr(R3))
        .u64(3)
        .text("FIN")
        .variant(MINISTRY)
        .hash(&reg.act.digest);
    assert_eq!(event.data, data.finish());

    // History entry 1, chained to nothing.
    assert_eq!(w.view_u64("historySize", Vec::new()), 1);
    let entry = w.view("historyEntry", 1u64.to_ace_bytes());
    let mut want = Encoder::new();
    want.u64(1)
        .u64(height)
        .address(&w.addr(R3))
        .u16(1)
        .hash(&id)
        .hash(&reg.act.digest)
        .hash(&[0; 32]);
    let want = want.finish();
    assert_eq!(entry, want);
    assert_eq!(w.history_head(), hash_of(&want));

    assert!(w.is_rep(&id, ADMIN_A, &key_role()));
    assert!(w.is_rep(&id, CLERK, &signing_role()));
    assert!(!w.is_rep(&id, CLERK, &key_role()));
    assert!(!w.is_rep(&id, OUTSIDER, &signing_role()));
    assert!(!w.is_rep(&w.id("ENV"), ADMIN_A, &key_role()));

    let r = w.call(OUTSIDER, "historyEntry", 2u64.to_ace_bytes());
    w.refused(&r, "NotFound");
    let r = w.call(OUTSIDER, "get", w.id("ENV").to_vec());
    w.refused(&r, "NotFound");
}

#[test]
fn c08_malformed_registrations_are_refused() {
    let mut w = world();
    let parent = w.registered("FIN");
    let base = w.registration("ENV");
    let zero_rep = Rep {
        account: [0; 20],
        role: key_role(),
        from: 0,
        to: None,
    };
    let backwards = Rep {
        account: w.addr(OUTSIDER),
        role: signing_role(),
        from: 10,
        to: Some(10),
    };
    type Edit = Box<dyn Fn(&mut Registration)>;
    let cases: Vec<(Edit, &str)> = vec![
        (Box::new(|r| r.legal_name.clear()), "InvalidInput"),
        (Box::new(|r| r.short_code.clear()), "InvalidInput"),
        (Box::new(|r| r.act.uri.clear()), "InvalidInput"),
        (Box::new(|r| r.keys.clear()), "InvalidInput"),
        (Box::new(|r| r.keys[1] = [0; 32]), "InvalidInput"),
        (Box::new(|r| r.keys[1] = r.keys[0]), "AlreadyExists"),
        (Box::new(|r| r.rotation_threshold = 0), "InvalidInput"),
        (
            Box::new(|r| r.rotation_threshold = 4),
            "LastKeyAdministrator",
        ),
        (
            Box::new(move |r| r.reps.push(zero_rep.clone())),
            "ZeroAddress",
        ),
        (
            Box::new(move |r| r.reps.push(backwards.clone())),
            "InvalidInput",
        ),
        (
            Box::new(|r| r.reps.push(r.reps[0].clone())),
            "AlreadyExists",
        ),
        (Box::new(|r| r.parent = Some([5; 32])), "NotFound"),
        (
            Box::new(|r| r.short_code = "FIN".to_owned()),
            "ShortCodeTaken",
        ),
    ];
    for (edit, wanted) in cases {
        let mut reg = base.clone();
        edit(&mut reg);
        let r = w.register(&reg);
        w.refused(&r, wanted);
    }

    // A child of a suspended parent is refused; of an active one, accepted.
    let mut child = base.clone();
    child.parent = Some(parent);
    child.category = AGENCY;
    let r = w.authorised(
        "abs014.suspend",
        "suspend",
        &status_change(&parent, &basis(9)),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.register(&child);
    w.refused(&r, "ParentNotActive");
    w.authorised(
        "abs014.reinstate",
        "reinstate",
        &status_change(&parent, &basis(9)),
        R1,
    );
    let r = w.register(&child);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

// ---------------------------------------------------------------- representatives

#[test]
fn c09_representatives_are_added_removed_and_bounded_by_their_window() {
    let mut w = world();
    let id = w.registered("FIN");
    // A view called by a transaction tells the height it ran at.
    let height = w.call(OUTSIDER, "historySize", Vec::new()).height;

    // From 5 blocks ahead, for 10 blocks.
    let later = Rep {
        account: w.addr(OUTSIDER),
        role: signing_role(),
        from: height + 5,
        to: Some(height + 15),
    };
    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &later, &basis(11)),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(
        !w.is_rep(&id, OUTSIDER, &signing_role()),
        "not yet in force"
    );
    w.skip(6);
    assert!(w.is_rep(&id, OUTSIDER, &signing_role()));
    w.skip(10);
    assert!(!w.is_rep(&id, OUTSIDER, &signing_role()), "lapsed");

    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &later, &basis(11)),
        R1,
    );
    w.refused(&r, "AlreadyExists");

    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(OUTSIDER), &signing_role()),
        R2,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(OUTSIDER), &signing_role()),
        R2,
    );
    w.refused(&r, "NotFound");
    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&[4; 32], &later, &basis(11)),
        R1,
    );
    w.refused(&r, "NotFound");
}

#[test]
fn c10_the_last_key_administrators_cannot_be_removed() {
    let mut w = world();
    let id = w.registered("FIN");
    // Threshold 2 with three key administrators: one may go, the second may not.
    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(ADMIN_C), &key_role()),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(ADMIN_B), &key_role()),
        R1,
    );
    w.refused(&r, "LastKeyAdministrator");
    // With a replacement first, the removal goes through.
    let replacement = Rep {
        account: w.addr(OUTSIDER),
        role: key_role(),
        from: 0,
        to: None,
    };
    w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &replacement, &basis(12)),
        R1,
    );
    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(ADMIN_B), &key_role()),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

// ---------------------------------------------------------------- status machine

#[test]
fn c11_status_transitions_follow_the_allow_list_and_dissolution_is_final() {
    let mut w = world();
    let id = w.registered("FIN");
    let change = |n| status_change(&id, &basis(n));
    let step = |w: &mut World, kind: &str, n: u8| {
        let routine = kind.strip_prefix("abs014.").unwrap().to_owned();
        w.authorised(kind, &routine, &change(n), R1)
    };

    let r = step(&mut w, "abs014.reinstate", 20);
    w.refused(&r, "InvalidState");
    assert!(w.has_key(&id, &[7; 32]) && w.has_key(&id, &[8; 32]));
    assert!(!w.has_key(&id, &[9; 32]) && !w.has_key(&[1; 32], &[7; 32]));
    let r = step(&mut w, "abs014.suspend", 21);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.status(&id), SUSPENDED);
    assert!(
        !w.is_rep(&id, ADMIN_A, &key_role()),
        "suspended: no one represents it"
    );
    assert!(
        !w.has_key(&id, &[7; 32]),
        "suspended: its keys do not count"
    );
    let r = step(&mut w, "abs014.suspend", 22);
    w.refused(&r, "InvalidState");
    let r = step(&mut w, "abs014.reinstate", 23);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.status(&id), ACTIVE);
    assert!(w.is_rep(&id, ADMIN_A, &key_role()));
    assert!(w.has_key(&id, &[7; 32]));

    let r = step(&mut w, "abs014.dissolve", 24);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.status(&id), DISSOLVED);
    for kind in ["abs014.suspend", "abs014.reinstate", "abs014.dissolve"] {
        let r = step(&mut w, kind, 25);
        w.refused(&r, "InvalidState");
    }
    let rep = Rep {
        account: w.addr(OUTSIDER),
        role: signing_role(),
        from: 0,
        to: None,
    };
    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &rep, &basis(26)),
        R1,
    );
    w.refused(&r, "InvalidState");
    let r = w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(CLERK), &signing_role()),
        R1,
    );
    w.refused(&r, "InvalidState");
    let r = w.call(ADMIN_A, "proposeKeys", propose_args(&id, &[[1; 32]], 1));
    w.refused(&r, "InvalidState");
    // Its short code stays taken.
    let again = w.registration("FIN");
    let r = w.register(&again);
    w.refused(&r, "ShortCodeTaken");
    assert!(!w.is_rep(&id, ADMIN_A, &key_role()));
    assert!(!w.has_key(&id, &[7; 32]));
}

// ---------------------------------------------------------------- key rotation

fn propose_args(id: &[u8; 32], keys: &[[u8; 32]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(id).count(keys.len());
    for k in keys {
        e.fixed(k);
    }
    e.u8(threshold);
    basis(30).encode(&mut e);
    e.finish()
}

#[test]
fn c12_keys_rotate_after_the_delay_with_the_institutions_threshold() {
    let mut w = world();
    let id = w.registered("FIN");
    let keys = [[0xA1; 32], [0xA2; 32], [0xA3; 32]];

    let r = w.call(CLERK, "proposeKeys", propose_args(&id, &keys, 2));
    w.refused(&r, "RoleMissing");
    let r = w.call(ADMIN_A, "proposeKeys", propose_args(&id, &keys, 4));
    w.refused(&r, "LastKeyAdministrator");
    let r = w.call(ADMIN_A, "proposeKeys", propose_args(&id, &keys, 2));
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let proposed = r.height;
    let r = w.call(ADMIN_B, "proposeKeys", propose_args(&id, &keys, 2));
    w.refused(&r, "RotationPending");

    // One approval of two: refused even after the delay; before it, the timelock speaks.
    let r = w.call(ADMIN_A, "executeKeys", id.to_vec());
    w.refused(&r, "TimelockActive");
    let r = w.call(ADMIN_A, "approveKeys", id.to_vec());
    w.refused(&r, "AlreadyExists");
    let r = w.call(OUTSIDER, "approveKeys", id.to_vec());
    w.refused(&r, "RoleMissing");
    let r = w.call(ADMIN_B, "approveKeys", id.to_vec());
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = w.call(ADMIN_C, "executeKeys", id.to_vec());
    w.refused(&r, "TimelockActive");

    let pending = w.view("pendingRotation", id.to_vec());
    assert_eq!(pending[0], 1, "some(rotation)");
    let tail = &pending[pending.len() - 8..];
    assert_eq!(
        u64::from_le_bytes(tail.try_into().unwrap()),
        proposed + DELAY
    );

    w.skip(DELAY);
    let r = w.call(ADMIN_C, "executeKeys", id.to_vec());
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.view("pendingRotation", id.to_vec()), vec![0]);
    let r = w.call(ADMIN_C, "executeKeys", id.to_vec());
    w.refused(&r, "NotFound");

    let mut e = Encoder::new();
    e.count(3);
    for k in &keys {
        e.fixed(k);
    }
    let encoded_keys = e.finish();
    let institution = w.view("get", id.to_vec());
    assert!(
        institution
            .windows(encoded_keys.len())
            .any(|window| window == encoded_keys.as_slice()),
        "the new keys are stored"
    );
}

#[test]
fn c13_only_approvers_still_in_office_count() {
    let mut w = world();
    let id = w.registered("FIN");
    w.call(ADMIN_A, "proposeKeys", propose_args(&id, &[[0xB1; 32]], 2));
    w.call(ADMIN_B, "approveKeys", id.to_vec());
    // ADMIN_B leaves before execution; ADMIN_A's approval alone is below the threshold.
    w.authorised(
        "abs014.removeRepresentative",
        "removeRepresentative",
        &rep_removal(&id, &w.addr(ADMIN_B), &key_role()),
        R1,
    );
    w.skip(DELAY);
    let r = w.call(ADMIN_A, "executeKeys", id.to_vec());
    w.refused(&r, "ThresholdNotMet");
    w.call(ADMIN_C, "approveKeys", id.to_vec());
    let r = w.call(ADMIN_A, "executeKeys", id.to_vec());
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

#[test]
fn c14_a_rotation_can_be_withdrawn_or_stopped_by_the_registrars() {
    let mut w = world();
    let id = w.registered("FIN");
    let cancel = {
        let mut e = Encoder::new();
        e.hash(&id);
        basis(31).encode(&mut e);
        e.finish()
    };
    let r = w.call(ADMIN_A, "cancelKeys", cancel.clone());
    w.refused(&r, "NotFound");
    w.call(ADMIN_A, "proposeKeys", propose_args(&id, &[[0xC1; 32]], 2));
    let r = w.call(CLERK, "cancelKeys", cancel.clone());
    w.refused(&r, "RoleMissing");
    let r = w.call(ADMIN_B, "cancelKeys", cancel);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.view("pendingRotation", id.to_vec()), vec![0]);

    // A rotation proposed with a stolen key: the registrars stop it.
    w.call(ADMIN_A, "proposeKeys", propose_args(&id, &[[0xC2; 32]], 2));
    let r = w.authorised(
        "abs014.cancelKeys",
        "cancelKeysByRegistrars",
        &status_change(&id, &basis(32)),
        R2,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(w.view("pendingRotation", id.to_vec()), vec![0]);
    let r = w.authorised(
        "abs014.cancelKeys",
        "cancelKeysByRegistrars",
        &status_change(&id, &basis(33)),
        R2,
    );
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- permissions

#[test]
fn c15_every_privileged_routine_refuses_an_outsider_and_changes_nothing() {
    let mut w = world();
    let id = w.registered("FIN");
    let head = w.history_head();
    let size = w.view_u64("historySize", Vec::new());
    let reference = [77; 32];
    let rep = Rep {
        account: w.addr(OUTSIDER),
        role: key_role(),
        from: 0,
        to: None,
    };
    let registrar_routines: Vec<(&str, Vec<u8>)> = vec![
        ("register", w.registration("ENV").encode()),
        ("addRepresentative", rep_change(&id, &rep, &basis(1))),
        (
            "removeRepresentative",
            rep_removal(&id, &w.addr(CLERK), &signing_role()),
        ),
        ("suspend", status_change(&id, &basis(1))),
        ("reinstate", status_change(&id, &basis(1))),
        ("dissolve", status_change(&id, &basis(1))),
        (
            "replaceRegistrars",
            registrar_change(&[w.addr(OUTSIDER)], 1),
        ),
        ("cancelKeysByRegistrars", status_change(&id, &basis(1))),
    ];
    for (routine, params) in registrar_routines {
        let r = w.call(OUTSIDER, routine, cat(&[&params, &reference]));
        w.refused(&r, "Unauthorized");
        // A key administrator of an institution is not a registrar either.
        let r = w.call(ADMIN_A, routine, cat(&[&params, &reference]));
        w.refused(&r, "Unauthorized");
    }
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(OUTSIDER, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    let mut cancel = Encoder::new();
    cancel.hash(&id);
    basis(1).encode(&mut cancel);
    let institution_routines: Vec<(&str, Vec<u8>)> = vec![
        ("proposeKeys", propose_args(&id, &[[1; 32]], 1)),
        ("approveKeys", id.to_vec()),
        ("executeKeys", id.to_vec()),
        ("cancelKeys", cancel.finish()),
    ];
    for (routine, args) in institution_routines {
        for who in [OUTSIDER, R1, CLERK] {
            let r = w.call(who, routine, args.clone());
            w.refused(&r, "RoleMissing");
        }
    }
    assert_eq!(w.history_head(), head);
    assert_eq!(w.view_u64("historySize", Vec::new()), size);
    assert_eq!(w.status(&id), ACTIVE);
}

// ---------------------------------------------------------------- invariants

/// Recomputes the hash chain from the stored entries and checks it ends at the head.
fn history_is_chained(w: &World) -> bool {
    let size = w.view_u64("historySize", Vec::new());
    let mut previous = [0u8; 32];
    for seq in 1..=size {
        let entry = w.view("historyEntry", seq.to_ace_bytes());
        if entry[..8] != seq.to_le_bytes() || entry[entry.len() - 32..] != previous {
            return false;
        }
        previous = hash_of(&entry);
    }
    previous == w.history_head()
}

#[test]
fn c16_random_operation_sequences_keep_the_invariants() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    // Seed recorded for reproduction (Part 10.1).
    let mut runner = TestRunner::new(Config {
        cases: 6,
        rng_seed: RngSeed::Fixed(14_014),
        failure_persistence: None,
        ..Config::default()
    });
    let op = (0u8..9, 0usize..3);
    runner
        .run(&proptest::collection::vec(op, 4..10), |ops| {
            let mut w = world();
            let codes = ["FIN", "ENV", "JUS"];
            let mut dissolved: Vec<[u8; 32]> = Vec::new();
            let mut changes = 0u64;
            for (kind, target) in ops {
                let code = codes[target];
                let id = w.id(code);
                let registered = w.view_bool("isRegistered", id.to_vec());
                let before = registered.then(|| w.view("get", id.to_vec()));
                let r = match kind {
                    0 | 1 => {
                        let reg = w.registration(code);
                        w.register(&reg)
                    }
                    2 => w.authorised(
                        "abs014.suspend",
                        "suspend",
                        &status_change(&id, &basis(2)),
                        R1,
                    ),
                    3 => w.authorised(
                        "abs014.reinstate",
                        "reinstate",
                        &status_change(&id, &basis(3)),
                        R1,
                    ),
                    4 => w.authorised(
                        "abs014.dissolve",
                        "dissolve",
                        &status_change(&id, &basis(4)),
                        R1,
                    ),
                    5 => {
                        let rep = Rep {
                            account: w.addr(OUTSIDER),
                            role: signing_role(),
                            from: 0,
                            to: None,
                        };
                        w.authorised(
                            "abs014.addRepresentative",
                            "addRepresentative",
                            &rep_change(&id, &rep, &basis(5)),
                            R2,
                        )
                    }
                    6 => w.authorised(
                        "abs014.removeRepresentative",
                        "removeRepresentative",
                        &rep_removal(&id, &w.addr(ADMIN_C), &key_role()),
                        R2,
                    ),
                    7 => w.call(ADMIN_A, "proposeKeys", propose_args(&id, &[[9; 32]], 2)),
                    _ => w.call(
                        OUTSIDER,
                        "suspend",
                        cat(&[&status_change(&id, &basis(8)), &[1; 32]]),
                    ),
                };
                let ok = r.status == ReceiptStatus::Success;
                if ok && kind != 7 {
                    changes += 1;
                }
                if !ok {
                    // A refusal names a declared error and changes nothing.
                    let _ = w.error_of(&r);
                    if let Some(before) = &before {
                        prop_assert_eq!(&w.view("get", id.to_vec()), before);
                    }
                }
                if kind == 8 {
                    prop_assert!(!ok, "an outsider changed the registry");
                }
                // Dissolution is final.
                for gone in &dissolved {
                    prop_assert_eq!(w.status(gone), DISSOLVED);
                    prop_assert!(!w.is_rep(gone, ADMIN_A, &key_role()));
                }
                if ok && kind == 4 {
                    dissolved.push(id);
                }
                prop_assert_eq!(w.view_u64("historySize", Vec::new()), changes);
                prop_assert!(history_is_chained(&w));
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

/// Worst-case costs stay inside the bounds documented in docs/abs/standards/ABS-014.md.
#[test]
fn c17_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut reg = w.registration("FIN");
    reg.legal_name = "M".repeat(128);
    reg.keys = (1..=8u8).map(|n| [n; 32]).collect();
    reg.reps = (0..31u8)
        .map(|n| Rep {
            account: [n + 1; 20],
            role: if n < 3 { key_role() } else { signing_role() },
            from: 0,
            to: Some(1_000_000),
        })
        .collect();
    let r = w.register(&reg);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let id = w.id("FIN");
    assert!(r.eu_used <= 250_000, "register: {}", r.eu_used);

    // The 32nd representative fills the list; a 33rd is refused.
    let last = Rep {
        account: [99; 20],
        role: signing_role(),
        from: 0,
        to: None,
    };
    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &last, &basis(13)),
        R1,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(
        r.eu_used <= 110_000,
        "addRepresentative at the bound: {}",
        r.eu_used
    );
    let extra = Rep {
        account: [100; 20],
        role: signing_role(),
        from: 0,
        to: None,
    };
    let r = w.authorised(
        "abs014.addRepresentative",
        "addRepresentative",
        &rep_change(&id, &extra, &basis(14)),
        R1,
    );
    w.refused(&r, "BoundExceeded");

    // The last representative is the one isRepresentative scans longest for.
    let nonce = w.net.next_nonce(DEPLOYER);
    let mut body = w.net.body(
        DEPLOYER,
        nonce,
        Payload::ContractCall(Box::new(ContractCall {
            contract: w.registry,
            routine: "isRepresentative".to_owned(),
            args: cat(&[&id, &[99; 20], &signing_role()]),
            attach: None,
        })),
    );
    body.fee.eu_limit = EU;
    body.fee.max_fee = u128::from(EU);
    let tx = w.net.sign(DEPLOYER, body);
    let read = w.net.simulate(&tx).unwrap();
    assert_eq!(read.return_data, vec![1]);
    assert!(read.eu_used <= 30_000, "isRepresentative: {}", read.eu_used);

    let r = w.approve(R1, &[5; 32]);
    assert!(r.eu_used <= 45_000, "approve: {}", r.eu_used);
}
