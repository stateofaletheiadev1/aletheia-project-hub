//! ABS-015 Authority and Permission, end to end: `Abs015AuthorityPermission.arno`, the ABS-014
//! registry institutional roles are held on, and a consumer contract that uses configured
//! approvals through a contract call, all compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-015.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use std::collections::HashMap;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{AceReader, Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const ADMIN: usize = 4;
const ALICE: usize = 5;
const BOB: usize = 6;
const CAROL: usize = 7;
const DAVE: usize = 8;
/// Sixteen accounts besides the deployer, for sixteen approvers in C17.
const ACCOUNTS: usize = 17;
const WINDOW: u64 = 20;

const INSTITUTIONAL: u16 = 0;
const ADMINISTRATIVE: u16 = 1;
const ANY: [u8; 32] = [0; 32];

const ENGINE_SOURCE: &str =
    "contracts/standards/abs-015-authority-permission/Abs015AuthorityPermission.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

/// A contract that carries out an action only once ABS-015 lets it consume the approvals.
/// NON-PRODUCTION: test fixture.
const SPENDER: &str = r#"
contract Spender {
    version 0.2;
    uses Auth, Contracts;

    interface Engine {
        function consumeApproval(Signer caller, Hash kind, Hash action, Hash resource);
    }

    event Spent(Hash action);

    public function spend(Signer caller, Address engine, Hash kind, Hash action, Hash resource)
        emits events, calls contracts
    {
        Engine(engine).consumeApproval(kind, action, resource);
        emit Spent(action);
    }
}
"#;

fn role(name: &str) -> [u8; 32] {
    blake3_text(name)
}

fn admin_role() -> [u8; 32] {
    role("abs.role.treasury.admin")
}

/// Delegable, with sub-delegation.
fn payer() -> [u8; 32] {
    role("abs.role.treasury.payer")
}

/// Delegable, without sub-delegation.
fn signer_role() -> [u8; 32] {
    role("abs.role.treasury.signer")
}

/// Not delegable.
fn auditor() -> [u8; 32] {
    role("abs.role.treasury.auditor")
}

fn approver() -> [u8; 32] {
    role("abs.role.treasury.approver")
}

fn hr_admin() -> [u8; 32] {
    role("abs.role.institution.hr-admin")
}

fn clerk() -> [u8; 32] {
    role("abs.role.institution.clerk")
}

fn r1() -> [u8; 32] {
    blake3_text("resource.budget-line.1")
}

fn r2() -> [u8; 32] {
    blake3_text("resource.budget-line.2")
}

fn spend_kind() -> [u8; 32] {
    blake3_text("abs.action.treasury.spend")
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

fn governor_args(
    governors: &[[u8; 20]],
    threshold: u8,
    window: u64,
    registry: &[u8; 20],
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(governors.len());
    for g in governors {
        e.address(g);
    }
    e.u8(threshold).u64(window).address(registry);
    e.finish()
}

struct RoleSpec {
    name: &'static str,
    namespace: u16,
    admin: [u8; 32],
    critical: bool,
    delegable: bool,
    sub: bool,
}

fn definition(s: &RoleSpec) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(s.name)
        .variant(s.namespace)
        .hash(&s.admin)
        .boolean(s.critical)
        .boolean(s.delegable)
        .boolean(s.sub);
    cite(&mut e, 90);
    e.finish()
}

fn grant_request(
    role: &[u8; 32],
    resource: &[u8; 32],
    holder: &[u8; 20],
    until: Option<u64>,
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(role).hash(resource).address(holder);
    match until {
        Some(t) => e.some().u64(t),
        None => e.nothing(),
    };
    e.finish()
}

fn revoke_request(role: &[u8; 32], resource: &[u8; 32], holder: &[u8; 20]) -> Vec<u8> {
    cat(&[role, resource, holder])
}

struct Delegate {
    role: [u8; 32],
    from: [u8; 32],
    resource: [u8; 32],
    to: [u8; 20],
    expires: u64,
    may: bool,
    via: Option<[u8; 32]>,
}

impl Delegate {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.role)
            .hash(&self.from)
            .hash(&self.resource)
            .address(&self.to)
            .u64(self.expires)
            .boolean(self.may);
        match self.via {
            Some(v) => e.some().hash(&v),
            None => e.nothing(),
        };
        e.finish()
    }
}

struct Grant {
    id: [u8; 32],
    until: Option<u64>,
    revoked: bool,
    granted_by: [u8; 20],
}

fn decode_grant(bytes: &[u8]) -> Grant {
    let mut r = AceReader::new(bytes);
    let id = r.array().unwrap();
    r.array::<32>().unwrap();
    r.array::<32>().unwrap();
    r.array::<20>().unwrap();
    let granted_by = r.array().unwrap();
    let until = (r.u8().unwrap() == 1).then(|| r.u64().unwrap());
    let revoked = r.u8().unwrap() == 1;
    r.u64().unwrap();
    r.finish().unwrap();
    Grant {
        id,
        until,
        revoked,
        granted_by,
    }
}

/// The subject field of the last event: the envelope's `Hash subject` after abs and
/// implVersion.
fn subject(r: &Receipt) -> [u8; 32] {
    r.events.last().unwrap().data[10..42].try_into().unwrap()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    engine: Address,
    package: Package,
    registry: Address,
    /// An ABS-014 institution, "MOF".
    mof: [u8; 32],
    reference: u8,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let mut registrars = Encoder::new();
    registrars.count(3);
    for g in &governors {
        registrars.address(g);
    }
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let (engine, package) = support::deploy(
        &mut net,
        &support::source(ENGINE_SOURCE),
        governor_args(&governors, 2, WINDOW, &registry.to_bytes()),
    )
    .unwrap();
    let mut w = World {
        net,
        engine,
        package,
        registry,
        mof: [0; 32],
        reference: 0,
    };
    w.mof = w.institution("MOF");
    let specs = [
        RoleSpec {
            name: "abs.role.treasury.admin",
            namespace: ADMINISTRATIVE,
            admin: ANY,
            critical: true,
            delegable: false,
            sub: false,
        },
        RoleSpec {
            name: "abs.role.treasury.payer",
            namespace: ADMINISTRATIVE,
            admin: admin_role(),
            critical: false,
            delegable: true,
            sub: true,
        },
        RoleSpec {
            name: "abs.role.treasury.signer",
            namespace: ADMINISTRATIVE,
            admin: admin_role(),
            critical: false,
            delegable: true,
            sub: false,
        },
        RoleSpec {
            name: "abs.role.treasury.auditor",
            namespace: ADMINISTRATIVE,
            admin: admin_role(),
            critical: false,
            delegable: false,
            sub: false,
        },
        RoleSpec {
            name: "abs.role.treasury.approver",
            namespace: ADMINISTRATIVE,
            admin: admin_role(),
            critical: false,
            delegable: false,
            sub: false,
        },
        RoleSpec {
            name: "abs.role.institution.hr-admin",
            namespace: INSTITUTIONAL,
            admin: ANY,
            critical: false,
            delegable: false,
            sub: false,
        },
        RoleSpec {
            name: "abs.role.institution.clerk",
            namespace: INSTITUTIONAL,
            admin: hr_admin(),
            critical: false,
            delegable: false,
            sub: false,
        },
    ];
    for s in &specs {
        World::ok(&w.governed("abs015.defineRole", "defineRole", &definition(s)));
    }
    let admin = w.addr(ADMIN);
    World::ok(&w.root_grant(&admin_role(), &ANY, &admin, None));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let engine = self.engine;
        support::call(&mut self.net, from, engine, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.engine, routine, args)
    }

    fn view_bool(&self, routine: &str, args: Vec<u8>) -> bool {
        match self.view(routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.engine), r),
            error,
            "{r:?}"
        );
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(self.view("governorEpoch", Vec::new()).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.engine.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// G1 and G2 approve; G3 carries it out.
    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, params, &reference);
        for who in [G1, G2] {
            World::ok(&self.call(who, "approve", action.to_vec()));
        }
        self.call(G3, routine, cat(&[params, &reference]))
    }

    fn institution(&mut self, code: &str) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {code}"))
            .text(code)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[7; 32]).u8(1).count(1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        let params = e.finish();
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text("abs014.register")
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
            .u64(1)
            .hash(&hash_of(&params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        let registry = self.registry;
        for who in [G1, G2] {
            World::ok(&support::call(
                &mut self.net,
                who,
                registry,
                "approve",
                action.to_vec(),
            ));
        }
        World::ok(&support::call(
            &mut self.net,
            G3,
            registry,
            "register",
            cat(&[&params, &reference]),
        ));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn root_grant(
        &mut self,
        role: &[u8; 32],
        resource: &[u8; 32],
        holder: &[u8; 20],
        until: Option<u64>,
    ) -> Receipt {
        let params = grant_request(role, resource, holder, until);
        self.governed("abs015.grant", "grantRoot", &params)
    }

    fn grant(
        &mut self,
        by: usize,
        role: &[u8; 32],
        resource: &[u8; 32],
        holder: usize,
        until: Option<u64>,
    ) -> Receipt {
        let holder = self.addr(holder);
        self.call(by, "grant", grant_request(role, resource, &holder, until))
    }

    fn revoke(
        &mut self,
        by: usize,
        role: &[u8; 32],
        resource: &[u8; 32],
        holder: usize,
    ) -> Receipt {
        let holder = self.addr(holder);
        self.call(by, "revoke", revoke_request(role, resource, &holder))
    }

    fn has(&self, who: usize, role: &[u8; 32], resource: &[u8; 32]) -> bool {
        self.view_bool("hasPermission", cat(&[&self.addr(who), role, resource]))
    }

    fn grant_of(&self, role: &[u8; 32], resource: &[u8; 32], who: usize) -> Grant {
        decode_grant(&self.view("grantOf", cat(&[role, resource, &self.addr(who)])))
    }

    fn delegate(&mut self, by: usize, d: &Delegate) -> Receipt {
        self.call(by, "delegateRole", d.encode())
    }

    /// `by` delegates `role` on `resource` from its own grant on the same resource.
    fn simple(&self, role: [u8; 32], resource: [u8; 32], to: usize, seconds: u64) -> Delegate {
        Delegate {
            role,
            from: resource,
            resource,
            to: self.addr(to),
            expires: next_block_ms(&self.net) + seconds * 1_000,
            may: false,
            via: None,
        }
    }

    fn delegated(&mut self, by: usize, d: &Delegate) -> [u8; 32] {
        let r = self.delegate(by, d);
        World::ok(&r);
        subject(&r)
    }

    fn approval_args(&self, action: &[u8; 32], resource: &[u8; 32]) -> Vec<u8> {
        cat(&[&spend_kind(), action, resource])
    }
}

// ---------------------------------------------------------------- deployment and roles

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 15, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes().to_vec()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    let mut info = Encoder::new();
    info.u16(15)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 15, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    let mut stored = Encoder::new();
    stored
        .hash(&payer())
        .text("abs.role.treasury.payer")
        .variant(ADMINISTRATIVE)
        .hash(&admin_role())
        .boolean(false)
        .boolean(true)
        .boolean(true);
    assert!(
        w.view("role", payer().to_vec())
            .starts_with(&stored.finish())
    );
}

#[test]
fn c02_the_constructor_refuses_bad_governors_and_settings() {
    let mut w = world();
    let a = w.addr(G1);
    let b = w.addr(G2);
    let registry = w.registry.to_bytes();
    let source = support::source(ENGINE_SOURCE);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (governor_args(&[], 1, WINDOW, &registry), "InvalidInput"),
        (governor_args(&[a, b], 0, WINDOW, &registry), "InvalidInput"),
        (governor_args(&[a, b], 3, WINDOW, &registry), "InvalidInput"),
        (
            governor_args(&[a, a], 1, WINDOW, &registry),
            "AlreadyExists",
        ),
        (
            governor_args(&[a, [0; 20]], 1, WINDOW, &registry),
            "ZeroAddress",
        ),
        (governor_args(&[a, b], 1, 9, &registry), "InvalidInput"),
        (governor_args(&[a, b], 1, WINDOW, &[0; 20]), "ZeroAddress"),
    ];
    for (args, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c03_roles_are_defined_once_by_the_governors_within_one_namespace() {
    let mut w = world();
    let spec = |name, namespace, admin, delegable, sub| RoleSpec {
        name,
        namespace,
        admin,
        critical: false,
        delegable,
        sub,
    };
    let cases: Vec<(RoleSpec, &str)> = vec![
        (spec("", ADMINISTRATIVE, ANY, false, false), "InvalidInput"),
        (
            spec("abs.role.x", ADMINISTRATIVE, ANY, false, true),
            "InvalidInput",
        ),
        (
            spec("abs.role.treasury.payer", ADMINISTRATIVE, ANY, false, false),
            "AlreadyExists",
        ),
        (
            spec("abs.role.x", ADMINISTRATIVE, [4; 32], false, false),
            "NotFound",
        ),
        // Neither namespace may administer the other.
        (
            spec("abs.role.x", INSTITUTIONAL, admin_role(), false, false),
            "NamespaceMismatch",
        ),
        (
            spec("abs.role.y", ADMINISTRATIVE, hr_admin(), false, false),
            "NamespaceMismatch",
        ),
    ];
    for (s, wanted) in cases {
        let r = w.governed("abs015.defineRole", "defineRole", &definition(&s));
        w.refused(&r, wanted);
    }
    // A self-administered role is allowed.
    let own = spec(
        "abs.role.board.member",
        ADMINISTRATIVE,
        role("abs.role.board.member"),
        false,
        false,
    );
    World::ok(&w.governed("abs015.defineRole", "defineRole", &definition(&own)));
    let r = w.call(
        ADMIN,
        "defineRole",
        cat(&[
            &definition(&spec("abs.role.z", ADMINISTRATIVE, ANY, false, false)),
            &[1; 32],
        ]),
    );
    w.refused(&r, "Unauthorized");
    let r = support::simulate(&w.net, w.engine, "role", role("abs.role.z").to_vec());
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- grants

#[test]
fn c04_administrators_grant_roles_on_resources() {
    let mut w = world();
    assert!(
        w.has(ADMIN, &admin_role(), &r1()),
        "a grant on every resource covers each"
    );
    let r = w.grant(ADMIN, &payer(), &r1(), ALICE, None);
    World::ok(&r);
    assert!(w.has(ALICE, &payer(), &r1()));
    assert!(!w.has(ALICE, &payer(), &r2()));
    assert!(!w.has(ALICE, &payer(), &ANY));
    assert!(!w.has(ALICE, &auditor(), &r1()));
    let g = w.grant_of(&payer(), &r1(), ALICE);
    assert_eq!(
        (g.until, g.revoked, g.granted_by),
        (None, false, w.addr(ADMIN))
    );

    let event = r.events.last().unwrap();
    let mut data = Encoder::new();
    data.u16(15)
        .u64(1 << 32)
        .hash(&payer())
        .address(&w.addr(ADMIN))
        .u64(u64::from_le_bytes(event.data[62..70].try_into().unwrap()))
        .hash(&r1())
        .address(&w.addr(ALICE))
        .nothing();
    assert_eq!(event.data, data.finish());

    World::ok(&w.grant(ADMIN, &payer(), &ANY, BOB, None));
    assert!(w.has(BOB, &payer(), &r1()) && w.has(BOB, &payer(), &r2()));
}

#[test]
fn c05_an_administrator_grants_only_within_its_own_scope() {
    let mut w = world();
    // DAVE administers the treasury on budget line 1 only.
    let dave = w.addr(DAVE);
    World::ok(&w.root_grant(&admin_role(), &r1(), &dave, None));
    World::ok(&w.grant(DAVE, &payer(), &r1(), ALICE, None));
    for resource in [r2(), ANY] {
        let r = w.grant(DAVE, &payer(), &resource, ALICE, None);
        w.refused(&r, "RoleMissing");
    }
    let r = w.revoke(DAVE, &payer(), &ANY, ALICE);
    w.refused(&r, "RoleMissing");
    // Holding a role is not administering it.
    let r = w.grant(ALICE, &payer(), &r1(), BOB, None);
    w.refused(&r, "RoleMissing");
    // A role administered only by the governors cannot be granted by anyone else.
    let r = w.grant(ADMIN, &admin_role(), &r1(), BOB, None);
    w.refused(&r, "RoleMissing");
    let r = w.revoke(ADMIN, &admin_role(), &ANY, ADMIN);
    w.refused(&r, "RoleMissing");
}

#[test]
fn c06_malformed_grants_are_refused_and_lapsed_grants_can_be_renewed() {
    let mut w = world();
    World::ok(&w.grant(ADMIN, &payer(), &r1(), ALICE, None));
    let r = w.grant(ADMIN, &payer(), &r1(), ALICE, None);
    w.refused(&r, "AlreadyExists");
    let r = w.call(
        ADMIN,
        "grant",
        grant_request(&payer(), &r1(), &[0; 20], None),
    );
    w.refused(&r, "ZeroAddress");
    let now = next_block_ms(&w.net);
    let r = w.grant(ADMIN, &payer(), &r1(), BOB, Some(now));
    w.refused(&r, "InvalidInput");
    let r = w.grant(ADMIN, &[6; 32], &r1(), BOB, None);
    w.refused(&r, "NotFound");

    // Expiry ends a grant without a transaction; it can then be granted again.
    let until = next_block_ms(&w.net) + 30_000;
    World::ok(&w.grant(ADMIN, &signer_role(), &r1(), BOB, Some(until)));
    assert!(w.has(BOB, &signer_role(), &r1()));
    w.net.skip_slots(30_000 / SLOT_MS);
    assert!(!w.has(BOB, &signer_role(), &r1()));
    World::ok(&w.grant(ADMIN, &signer_role(), &r1(), BOB, None));
    assert!(w.has(BOB, &signer_role(), &r1()));
    // A revoked grant can be granted again, as a new grant.
    let first = w.grant_of(&payer(), &r1(), ALICE).id;
    World::ok(&w.revoke(ADMIN, &payer(), &r1(), ALICE));
    World::ok(&w.grant(ADMIN, &payer(), &r1(), ALICE, None));
    assert_ne!(w.grant_of(&payer(), &r1(), ALICE).id, first);
}

#[test]
fn c07_revocation_takes_effect_at_once() {
    let mut w = world();
    World::ok(&w.grant(ADMIN, &payer(), &r1(), ALICE, None));
    let r = w.revoke(ADMIN, &payer(), &r1(), ALICE);
    World::ok(&r);
    assert!(!w.has(ALICE, &payer(), &r1()));
    assert!(w.grant_of(&payer(), &r1(), ALICE).revoked);
    let r = w.revoke(ADMIN, &payer(), &r1(), ALICE);
    w.refused(&r, "InvalidState");
    let r = w.revoke(ADMIN, &payer(), &r1(), BOB);
    w.refused(&r, "NotFound");
    // The governors can revoke too.
    World::ok(&w.grant(ADMIN, &payer(), &r2(), BOB, None));
    let bob = w.addr(BOB);
    let r = w.governed(
        "abs015.revoke",
        "revokeRoot",
        &revoke_request(&payer(), &r2(), &bob),
    );
    World::ok(&r);
    assert!(!w.has(BOB, &payer(), &r2()));
}

#[test]
fn c08_the_last_holder_of_a_critical_role_cannot_be_removed() {
    let mut w = world();
    let admin = w.addr(ADMIN);
    let dave = w.addr(DAVE);
    let r = w.root_grant(
        &admin_role(),
        &r2(),
        &dave,
        Some(next_block_ms(&w.net) + 60_000),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs015.revoke",
        "revokeRoot",
        &revoke_request(&admin_role(), &ANY, &admin),
    );
    w.refused(&r, "LastCriticalHolder");
    assert!(w.has(ADMIN, &admin_role(), &ANY));
    // With a replacement in place, the old holder can go.
    World::ok(&w.root_grant(&admin_role(), &ANY, &dave, None));
    let r = w.governed(
        "abs015.revoke",
        "revokeRoot",
        &revoke_request(&admin_role(), &ANY, &admin),
    );
    World::ok(&r);
    assert!(!w.has(ADMIN, &admin_role(), &ANY));
    // The count is per resource: DAVE is now the last holder on every resource.
    let r = w.governed(
        "abs015.revoke",
        "revokeRoot",
        &revoke_request(&admin_role(), &ANY, &dave),
    );
    w.refused(&r, "LastCriticalHolder");
}

#[test]
fn c09_institutional_roles_are_held_on_registered_institutions_only() {
    let mut w = world();
    let mof = w.mof;
    let dave = w.addr(DAVE);
    // Institutional grants name an ABS-014 institution, checked by contract call.
    World::ok(&w.root_grant(&hr_admin(), &mof, &dave, None));
    let r = w.root_grant(&hr_admin(), &[5; 32], &dave, None);
    w.refused(&r, "NotFound");
    let r = w.root_grant(&hr_admin(), &ANY, &dave, None);
    w.refused(&r, "InvalidInput");
    World::ok(&w.grant(DAVE, &clerk(), &mof, ALICE, None));
    assert!(w.has(ALICE, &clerk(), &mof));
    // An institutional administrator cannot grant contract-administration roles, and a
    // contract administrator cannot grant institutional roles.
    let r = w.grant(DAVE, &payer(), &mof, ALICE, None);
    w.refused(&r, "RoleMissing");
    let r = w.grant(ADMIN, &clerk(), &mof, BOB, None);
    w.refused(&r, "RoleMissing");
}

// ---------------------------------------------------------------- delegation

#[test]
fn c10_holders_delegate_within_their_scope_and_time() {
    let mut w = world();
    let until = next_block_ms(&w.net) + 600_000;
    World::ok(&w.grant(ADMIN, &payer(), &ANY, ALICE, Some(until)));
    World::ok(&w.grant(ADMIN, &auditor(), &r1(), ALICE, None));

    let d = w.simple(payer(), r1(), BOB, 60);
    let r = w.delegate(ALICE, &Delegate { from: ANY, ..d });
    World::ok(&r);
    assert!(w.has(BOB, &payer(), &r1()));
    assert!(!w.has(BOB, &payer(), &r2()));
    assert!(!w.has(BOB, &payer(), &ANY));
    let r = w.delegate(
        ALICE,
        &Delegate {
            from: ANY,
            ..w.simple(payer(), r1(), BOB, 60)
        },
    );
    w.refused(&r, "AlreadyExists");

    let cases: Vec<(Delegate, &str)> = vec![
        (w.simple(auditor(), r1(), CAROL, 60), "NotDelegable"),
        (
            Delegate {
                may: true,
                ..w.simple(signer_role(), r1(), CAROL, 60)
            },
            "NotDelegable",
        ),
        (w.simple(payer(), r1(), ALICE, 60), "InvalidInput"),
        (
            Delegate {
                to: [0; 20],
                ..w.simple(payer(), r1(), CAROL, 60)
            },
            "ZeroAddress",
        ),
        (
            Delegate {
                expires: next_block_ms(&w.net),
                ..w.simple(payer(), r1(), CAROL, 60)
            },
            "InvalidInput",
        ),
        // ALICE holds the payer role on every resource, not on r1 specifically.
        (w.simple(payer(), r1(), CAROL, 60), "RoleMissing"),
        (
            Delegate {
                from: r1(),
                ..w.simple(payer(), r2(), CAROL, 60)
            },
            "ScopeExceeded",
        ),
        (
            Delegate {
                from: ANY,
                ..w.simple(payer(), r1(), CAROL, 601)
            },
            "ScopeExceeded",
        ),
    ];
    for (d, wanted) in cases {
        let r = w.delegate(ALICE, &d);
        w.refused(&r, wanted);
    }
    let r = w.delegate(
        DAVE,
        &Delegate {
            from: ANY,
            ..w.simple(payer(), r1(), CAROL, 60)
        },
    );
    w.refused(&r, "RoleMissing");

    // A delegation ends at its expiry; then another can be made.
    w.net.skip_slots(60_000 / SLOT_MS);
    assert!(!w.has(BOB, &payer(), &r1()));
    World::ok(&w.delegate(
        ALICE,
        &Delegate {
            from: ANY,
            ..w.simple(payer(), r1(), BOB, 60)
        },
    ));
    assert!(w.has(BOB, &payer(), &r1()));
}

#[test]
fn c11_sub_delegation_only_when_allowed_and_at_most_three_deep() {
    let mut w = world();
    for who in [ALICE, DAVE] {
        World::ok(&w.grant(ADMIN, &payer(), &r1(), who, None));
    }
    let first = Delegate {
        may: true,
        ..w.simple(payer(), r1(), BOB, 300)
    };
    let d1 = w.delegated(ALICE, &first);
    // BOB passes it on to CAROL, who may not pass it on.
    let second = Delegate {
        via: Some(d1),
        ..w.simple(payer(), r1(), CAROL, 200)
    };
    let d2 = w.delegated(BOB, &second);
    assert!(w.has(CAROL, &payer(), &r1()));
    let third = Delegate {
        via: Some(d2),
        ..w.simple(payer(), r1(), G1, 100)
    };
    let r = w.delegate(CAROL, &third);
    w.refused(&r, "NotDelegable");
    // Only the delegate can act on a delegation, within its time.
    let r = w.delegate(
        CAROL,
        &Delegate {
            via: Some(d1),
            ..w.simple(payer(), r1(), G1, 100)
        },
    );
    w.refused(&r, "Unauthorized");
    let r = w.delegate(
        BOB,
        &Delegate {
            via: Some(d1),
            ..w.simple(payer(), r1(), G2, 301)
        },
    );
    w.refused(&r, "ScopeExceeded");
    let r = w.delegate(
        BOB,
        &Delegate {
            via: Some([3; 32]),
            ..w.simple(payer(), r1(), G2, 100)
        },
    );
    w.refused(&r, "NotFound");

    // Depth: DAVE to G1 to G2 to G3 is three; a fourth link is refused.
    let mut via = None;
    let mut by = DAVE;
    for (to, seconds) in [(G1, 300), (G2, 250), (G3, 200)] {
        let d = Delegate {
            may: true,
            via,
            ..w.simple(payer(), r1(), to, seconds)
        };
        via = Some(w.delegated(by, &d));
        by = to;
    }
    assert!(w.has(G3, &payer(), &r1()));
    let r = w.delegate(
        G3,
        &Delegate {
            may: true,
            via,
            ..w.simple(payer(), r1(), CAROL, 100)
        },
    );
    w.refused(&r, "NotDelegable");
}

#[test]
fn c12_revoking_any_link_ends_every_delegation_below_it() {
    let mut w = world();
    World::ok(&w.grant(ADMIN, &payer(), &r1(), ALICE, None));
    let d1 = w.delegated(
        ALICE,
        &Delegate {
            may: true,
            ..w.simple(payer(), r1(), BOB, 300)
        },
    );
    w.delegated(
        BOB,
        &Delegate {
            may: true,
            via: Some(d1),
            ..w.simple(payer(), r1(), CAROL, 200)
        },
    );
    assert!(w.has(CAROL, &payer(), &r1()));

    // Neither CAROL nor an outsider may revoke BOB's delegation; ALICE, its delegator, can.
    for who in [CAROL, DAVE] {
        let r = w.call(who, "revokeDelegation", d1.to_vec());
        w.refused(&r, "Unauthorized");
    }
    World::ok(&w.call(ALICE, "revokeDelegation", d1.to_vec()));
    assert!(!w.has(BOB, &payer(), &r1()) && !w.has(CAROL, &payer(), &r1()));
    let r = w.call(ALICE, "revokeDelegation", d1.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(ALICE, "revokeDelegation", [2; 32].to_vec());
    w.refused(&r, "NotFound");

    // Revoking the root grant ends the whole chain, and granting again does not revive it.
    let e1 = w.delegated(
        ALICE,
        &Delegate {
            may: true,
            ..w.simple(payer(), r1(), BOB, 300)
        },
    );
    w.delegated(
        BOB,
        &Delegate {
            via: Some(e1),
            ..w.simple(payer(), r1(), CAROL, 200)
        },
    );
    assert!(w.has(CAROL, &payer(), &r1()));
    World::ok(&w.revoke(ADMIN, &payer(), &r1(), ALICE));
    assert!(!w.has(BOB, &payer(), &r1()) && !w.has(CAROL, &payer(), &r1()));
    World::ok(&w.grant(ADMIN, &payer(), &r1(), ALICE, None));
    assert!(w.has(ALICE, &payer(), &r1()));
    assert!(!w.has(BOB, &payer(), &r1()) && !w.has(CAROL, &payer(), &r1()));

    // A role administrator may revoke a delegation it did not make.
    let f1 = w.delegated(ALICE, &w.simple(payer(), r1(), DAVE, 300));
    World::ok(&w.call(ADMIN, "revokeDelegation", f1.to_vec()));
    assert!(!w.has(DAVE, &payer(), &r1()));
}

// ---------------------------------------------------------------- configured actions

struct Consumer {
    spender: Address,
}

fn configure(w: &mut World, consumer: &[u8; 20], threshold: u8, window_ms: u64) -> Receipt {
    let mut e = Encoder::new();
    e.hash(&spend_kind())
        .hash(&approver())
        .u8(threshold)
        .u64(window_ms)
        .address(consumer);
    cite(&mut e, 91);
    let params = e.finish();
    w.governed("abs015.configureAction", "configureAction", &params)
}

fn consumer(w: &mut World) -> Consumer {
    let (spender, _) = support::deploy(&mut w.net, SPENDER, Vec::new()).unwrap();
    for who in [ALICE, BOB, CAROL] {
        World::ok(&w.grant(ADMIN, &approver(), &r1(), who, None));
    }
    World::ok(&configure(w, &spender.to_bytes(), 2, 120_000));
    Consumer { spender }
}

impl Consumer {
    fn spend(&self, w: &mut World, action: &[u8; 32], resource: &[u8; 32]) -> Receipt {
        let args = cat(&[&w.engine.to_bytes(), &spend_kind(), action, resource]);
        support::call(&mut w.net, DAVE, self.spender, "spend", args)
    }

    /// The ABS-015 error that stopped a spend: the engine aborted inside the call.
    fn stopped(&self, w: &World, r: &Receipt, error: &str) {
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
        assert_eq!(&r.return_data[..20], &w.engine.to_bytes());
        let index = u16::from_le_bytes([r.return_data[20], r.return_data[21]]);
        let e = &w.package.errors[usize::from(index)];
        assert_eq!(w.package.text(e.name).unwrap(), error);
    }
}

#[test]
fn c13_configured_actions_need_current_approvers_and_are_used_once_by_their_consumer() {
    let mut w = world();
    let c = consumer(&mut w);
    let action = blake3_text("pay invoice 2026-118");

    let r = w.call(DAVE, "recordApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "RoleMissing");
    let r = w.call(ALICE, "recordApproval", w.approval_args(&action, &r2()));
    w.refused(&r, "RoleMissing");
    let r = w.call(ALICE, "recordApproval", w.approval_args(&action, &r1()));
    World::ok(&r);
    assert_eq!(subject(&r), action);
    let r = w.call(ALICE, "recordApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "AlreadyExists");
    let r = c.spend(&mut w, &action, &r1());
    c.stopped(&w, &r, "ThresholdNotMet");
    World::ok(&w.call(BOB, "recordApproval", w.approval_args(&action, &r1())));
    assert_eq!(
        w.view("approvalCount", w.approval_args(&action, &r1())),
        vec![2]
    );
    assert!(w.view_bool("isApproved", w.approval_args(&action, &r1())));

    // Only the configured consumer uses it, through a contract call, once.
    let r = w.call(DAVE, "consumeApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "Unauthorized");
    let r = c.spend(&mut w, &action, &r1());
    World::ok(&r);
    let consumed = r
        .events
        .iter()
        .find(|e| e.data.len() == 2 + 8 + 32 + 20 + 8 + 64)
        .unwrap();
    assert_eq!(
        &consumed.data[42..62],
        &c.spender.to_bytes(),
        "the consumer is the actor"
    );
    assert!(w.view_bool("isConsumed", w.approval_args(&action, &r1())));
    assert!(!w.view_bool("isApproved", w.approval_args(&action, &r1())));
    let r = c.spend(&mut w, &action, &r1());
    c.stopped(&w, &r, "Replay");
    let r = w.call(CAROL, "recordApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "Replay");

    // An approver who loses the role stops counting at once.
    let next = blake3_text("pay invoice 2026-119");
    for who in [ALICE, BOB] {
        World::ok(&w.call(who, "recordApproval", w.approval_args(&next, &r1())));
    }
    World::ok(&w.revoke(ADMIN, &approver(), &r1(), BOB));
    assert_eq!(
        w.view("approvalCount", w.approval_args(&next, &r1())),
        vec![1]
    );
    let r = c.spend(&mut w, &next, &r1());
    c.stopped(&w, &r, "ThresholdNotMet");
    World::ok(&w.call(CAROL, "recordApproval", w.approval_args(&next, &r1())));
    World::ok(&c.spend(&mut w, &next, &r1()));
}

#[test]
fn c14_approvals_can_be_withdrawn_lapse_with_the_window_and_with_reconfiguration() {
    let mut w = world();
    let c = consumer(&mut w);
    let action = blake3_text("pay invoice 2026-120");
    let r = w.call(ALICE, "withdrawApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "NotFound");
    World::ok(&w.call(ALICE, "recordApproval", w.approval_args(&action, &r1())));
    World::ok(&w.call(BOB, "recordApproval", w.approval_args(&action, &r1())));
    let r = w.call(CAROL, "withdrawApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "NotFound");
    World::ok(&w.call(BOB, "withdrawApproval", w.approval_args(&action, &r1())));
    assert_eq!(
        w.view("approvalCount", w.approval_args(&action, &r1())),
        vec![1]
    );
    let r = c.spend(&mut w, &action, &r1());
    c.stopped(&w, &r, "ThresholdNotMet");

    // The window runs from the first approval.
    World::ok(&w.call(BOB, "recordApproval", w.approval_args(&action, &r1())));
    w.net.skip_slots(120_000 / SLOT_MS + 1);
    assert_eq!(
        w.view("approvalCount", w.approval_args(&action, &r1())),
        vec![0]
    );
    let r = c.spend(&mut w, &action, &r1());
    c.stopped(&w, &r, "Expired");
    let r = w.call(CAROL, "recordApproval", w.approval_args(&action, &r1()));
    w.refused(&r, "Expired");

    // Reconfiguring the action voids approvals given before.
    let other = blake3_text("pay invoice 2026-121");
    for who in [ALICE, BOB] {
        World::ok(&w.call(who, "recordApproval", w.approval_args(&other, &r1())));
    }
    let spender = c.spender.to_bytes();
    World::ok(&configure(&mut w, &spender, 2, 120_000));
    assert_eq!(
        w.view("approvalCount", w.approval_args(&other, &r1())),
        vec![0]
    );
    let r = c.spend(&mut w, &other, &r1());
    c.stopped(&w, &r, "ThresholdNotMet");

    // Configuration is checked.
    for (threshold, window) in [(0u8, 1u64), (17, 1), (1, 0)] {
        let r = configure(&mut w, &spender, threshold, window);
        w.refused(&r, "InvalidInput");
    }
    let r = configure(&mut w, &[0; 20], 1, 1);
    w.refused(&r, "ZeroAddress");
    let r = w.call(ALICE, "recordApproval", cat(&[&[8; 32], &action, &r1()]));
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- permissions

#[test]
fn c15_governor_routines_refuse_everyone_else_and_change_nothing() {
    let mut w = world();
    let alice = w.addr(ALICE);
    let admin = w.addr(ADMIN);
    let mut setup = Encoder::new();
    setup
        .hash(&spend_kind())
        .hash(&approver())
        .u8(1)
        .u64(1)
        .address(&alice);
    cite(&mut setup, 92);
    let mut change = Encoder::new();
    change.count(1).address(&alice).u8(1);
    cite(&mut change, 93);
    let routines: Vec<(&str, Vec<u8>)> = vec![
        (
            "defineRole",
            definition(&RoleSpec {
                name: "abs.role.x",
                namespace: ADMINISTRATIVE,
                admin: ANY,
                critical: false,
                delegable: false,
                sub: false,
            }),
        ),
        (
            "grantRoot",
            grant_request(&admin_role(), &ANY, &alice, None),
        ),
        ("revokeRoot", revoke_request(&admin_role(), &ANY, &admin)),
        ("configureAction", setup.finish()),
        ("replaceGovernors", change.finish()),
    ];
    for (routine, params) in routines {
        for who in [ADMIN, ALICE] {
            let r = w.call(who, routine, cat(&[&params, &[9; 32]]));
            w.refused(&r, "Unauthorized");
        }
    }
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(ADMIN, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    assert!(!w.has(ALICE, &admin_role(), &ANY));
    assert!(w.has(ADMIN, &admin_role(), &ANY));
    let r = support::simulate(&w.net, w.engine, "actionConfig", spend_kind().to_vec());
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- invariants

#[derive(Clone, Copy)]
struct MGrant {
    generation: u32,
    until: Option<u64>,
    revoked: bool,
}

#[derive(Clone, Copy)]
struct MDelegation {
    delegate: usize,
    resource: [u8; 32],
    expires: u64,
    may: bool,
    revoked: bool,
    depth: u8,
    root: (usize, [u8; 32]),
    root_generation: u32,
    parent: Option<usize>,
}

#[derive(Default)]
struct Model {
    grants: HashMap<(usize, [u8; 32]), MGrant>,
    generation: u32,
    delegations: Vec<MDelegation>,
    ids: Vec<[u8; 32]>,
    at: HashMap<(usize, [u8; 32]), usize>,
}

impl Model {
    fn grant_live(g: &MGrant, now: u64) -> bool {
        !g.revoked && g.until.is_none_or(|t| now < t)
    }

    fn live(&self, mut i: usize, now: u64) -> bool {
        loop {
            let d = &self.delegations[i];
            if d.revoked || now >= d.expires {
                return false;
            }
            match d.parent {
                Some(p) => i = p,
                None => {
                    return self.grants.get(&d.root).is_some_and(|g| {
                        g.generation == d.root_generation && Model::grant_live(g, now)
                    });
                }
            }
        }
    }

    fn holds(&self, who: usize, resource: [u8; 32], now: u64) -> bool {
        if self
            .grants
            .get(&(who, resource))
            .is_some_and(|g| Model::grant_live(g, now))
        {
            return true;
        }
        self.at
            .get(&(who, resource))
            .is_some_and(|i| self.live(*i, now))
    }

    fn has(&self, who: usize, resource: [u8; 32], now: u64) -> bool {
        self.holds(who, resource, now) || (resource != ANY && self.holds(who, ANY, now))
    }
}

#[test]
fn c16_permissions_match_a_reference_model_over_random_sequences() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    const PEOPLE: [usize; 4] = [ALICE, BOB, CAROL, DAVE];
    let mut runner = TestRunner::new(Config {
        cases: 6,
        rng_seed: RngSeed::Fixed(15_015),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, actor, other, on every resource, flag, seconds)
    let op = (
        0u8..6,
        0usize..4,
        0usize..4,
        proptest::bool::ANY,
        proptest::bool::ANY,
        1u64..60,
    );
    runner
        .run(&proptest::collection::vec(op, 8..20), |ops| {
            let mut w = world();
            let mut m = Model::default();
            for (kind, a, b, every, flag, seconds) in ops {
                let (x, y) = (PEOPLE[a], PEOPLE[b]);
                let resource = if every { ANY } else { r1() };
                let now = next_block_ms(&w.net);
                match kind {
                    0 => {
                        let until = flag.then_some(now + seconds * 1_000);
                        let r = w.grant(ADMIN, &payer(), &resource, x, until);
                        let free = m
                            .grants
                            .get(&(x, resource))
                            .is_none_or(|g| !Model::grant_live(g, now));
                        prop_assert_eq!(r.status == ReceiptStatus::Success, free);
                        if free {
                            m.generation += 1;
                            m.grants.insert(
                                (x, resource),
                                MGrant {
                                    generation: m.generation,
                                    until,
                                    revoked: false,
                                },
                            );
                        }
                    }
                    1 => {
                        let r = w.revoke(ADMIN, &payer(), &resource, x);
                        let open = m.grants.get(&(x, resource)).is_some_and(|g| !g.revoked);
                        prop_assert_eq!(r.status == ReceiptStatus::Success, open);
                        if open {
                            m.grants.get_mut(&(x, resource)).unwrap().revoked = true;
                        }
                    }
                    2 | 3 => {
                        // From x's own grant (2) or from x's delegation on r1 or ANY (3).
                        let expires = now + seconds * 1_000;
                        let (via, from) = if kind == 2 {
                            (None, if flag { ANY } else { resource })
                        } else {
                            match m.at.get(&(x, if flag { ANY } else { r1() })) {
                                Some(i) => (Some(*i), m.delegations[*i].resource),
                                None => continue,
                            }
                        };
                        let d = Delegate {
                            role: payer(),
                            from,
                            resource,
                            to: w.addr(y),
                            expires,
                            may: flag,
                            via: via.map(|i| m.ids[i]),
                        };
                        let r = w.delegate(x, &d);
                        let mut fine = x != y && (resource == from || from == ANY);
                        let (depth, root, root_generation) = match via {
                            Some(i) => {
                                let p = m.delegations[i];
                                fine = fine
                                    && p.delegate == x
                                    && m.live(i, now)
                                    && p.may
                                    && p.depth < 3
                                    && (resource == p.resource || p.resource == ANY)
                                    && expires <= p.expires;
                                (p.depth + 1, p.root, p.root_generation)
                            }
                            None => match m.grants.get(&(x, from)) {
                                Some(g) if !g.revoked => {
                                    fine = fine && g.until.is_none_or(|t| now < t && expires <= t);
                                    (1, (x, from), g.generation)
                                }
                                _ => (0, (x, from), 0),
                            },
                        };
                        fine = fine && depth > 0;
                        fine = fine && m.at.get(&(y, resource)).is_none_or(|i| !m.live(*i, now));
                        prop_assert_eq!(r.status == ReceiptStatus::Success, fine, "{:?}", r);
                        if fine {
                            m.delegations.push(MDelegation {
                                delegate: y,
                                resource,
                                expires,
                                may: flag,
                                revoked: false,
                                depth,
                                root,
                                root_generation,
                                parent: via,
                            });
                            m.ids.push(subject(&r));
                            m.at.insert((y, resource), m.delegations.len() - 1);
                        }
                    }
                    4 => {
                        if m.ids.is_empty() {
                            continue;
                        }
                        let i = (a * 7 + b) % m.ids.len();
                        let r = w.call(ADMIN, "revokeDelegation", m.ids[i].to_vec());
                        let open = !m.delegations[i].revoked;
                        prop_assert_eq!(r.status == ReceiptStatus::Success, open);
                        m.delegations[i].revoked = true;
                    }
                    _ => w.net.skip_slots(seconds * 1_000 / SLOT_MS),
                }
                let now = next_block_ms(&w.net);
                for who in PEOPLE {
                    for resource in [r1(), r2(), ANY] {
                        prop_assert_eq!(w.has(who, &payer(), &resource), m.has(who, resource, now));
                    }
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c17_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    // A chain three deep on every resource, read on a specific one: the lookup misses on r1,
    // then walks the whole chain from ANY.
    World::ok(&w.grant(ADMIN, &payer(), &ANY, ALICE, None));
    let mut via = None;
    let mut by = ALICE;
    let mut delegate_cost = 0;
    for (to, seconds) in [(BOB, 300), (CAROL, 250), (DAVE, 200)] {
        let d = Delegate {
            may: true,
            via,
            from: ANY,
            ..w.simple(payer(), ANY, to, seconds)
        };
        let r = w.delegate(by, &d);
        World::ok(&r);
        delegate_cost = r.eu_used;
        via = Some(subject(&r));
        by = to;
    }
    let r = support::simulate(
        &w.net,
        w.engine,
        "hasPermission",
        cat(&[&w.addr(DAVE), &payer(), &r1()]),
    );
    World::ok(&r);
    assert_eq!(r.return_data, vec![1]);
    let has = r.eu_used;

    // Sixteen approvers, each checked again at use.
    let (spender, _) = support::deploy(&mut w.net, SPENDER, Vec::new()).unwrap();
    World::ok(&configure(&mut w, &spender.to_bytes(), 16, 600_000));
    let action = blake3_text("pay invoice 2026-200");
    let approvers: Vec<usize> = (1..ACCOUNTS).collect();
    for who in &approvers {
        if w.has(*who, &approver(), &r1()) {
            continue;
        }
        World::ok(&w.grant(ADMIN, &approver(), &r1(), *who, None));
    }
    let mut record_cost = 0;
    for who in &approvers {
        let r = w.call(*who, "recordApproval", w.approval_args(&action, &r1()));
        World::ok(&r);
        record_cost = r.eu_used;
    }
    let args = cat(&[&w.engine.to_bytes(), &spend_kind(), &action, &r1()]);
    let r = support::call(&mut w.net, DAVE, spender, "spend", args);
    World::ok(&r);
    let consume = r.eu_used;
    let mof = w.mof;
    let dave = w.addr(DAVE);
    let r = w.root_grant(&hr_admin(), &mof, &dave, None);
    World::ok(&r);
    let institutional = r.eu_used;
    assert!(
        delegate_cost <= 57_000,
        "delegateRole at depth 3: {delegate_cost}"
    );
    assert!(has <= 33_000, "hasPermission through a chain: {has}");
    assert!(record_cost <= 44_000, "recordApproval, 16th: {record_cost}");
    assert!(consume <= 120_000, "consume with 16 approvers: {consume}");
    assert!(
        institutional <= 83_000,
        "institutional grant: {institutional}"
    );
}
