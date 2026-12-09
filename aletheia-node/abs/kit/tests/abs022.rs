//! ABS-022 Land and Property Registry, end to end: `Abs022LandRegistry.arno` with the land
//! registry authority, a court and a bank in an `Abs014InstitutionalRegistry.arno`, both compiled
//! by the real compiler and driven by signed transactions on a devnet running protocol version
//! 4. Parcels, properties, owners and instruments are synthetic. Test names map to the
//! conformance requirements in docs/abs/standards/ABS-022.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::Address;
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const REGISTRAR: usize = 4;
const REGISTRAR_2: usize = 5;
/// Holds the court role at the high court.
const JUDGE: usize = 6;
/// Holds the consent role at the bank.
const BANKER: usize = 7;
const OWNER_A: usize = 8;
const OWNER_B: usize = 9;
const BUYER: usize = 10;
const OUTSIDER: usize = 11;
const LIENOR: usize = 12;
/// Sixteen further owners are accounts OWNERS .. OWNERS + 15.
const OWNERS: usize = 13;
/// Holds the court role at a court not named for the registry.
const OTHER_JUDGE: usize = 29;
const ACCOUNTS: usize = 30;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;

const ACCOUNT: u16 = 0;
const INSTITUTION: u16 = 1;
const PROTECTED: u16 = 2;

const FREEHOLD: u16 = 0;
const LEASEHOLD: u16 = 1;
const EASEMENT: u16 = 2;
const LIEN: u16 = 3;
const MORTGAGE: u16 = 4;
const RESTRICTION: u16 = 5;
const COURT_ORDER: u16 = 6;

const CURRENT: u16 = 0;
const TRANSFERRED: u16 = 1;
const DISCHARGED: u16 = 2;
const LAPSED: u16 = 3;

const REGISTRATION: u16 = 0;
const CONVEYANCE: u16 = 1;
const RELEASE: u16 = 2;

const RESTRAIN: u16 = 0;
const DISCHARGE: u16 = 1;
const VEST: u16 = 2;

const LAND_SOURCE: &str =
    "contracts/standards/abs-022-land-property-registry/Abs022LandRegistry.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.land.{name}"))
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn members(e: &mut Encoder, set: &[[u8; 20]]) {
    e.count(set.len());
    for m in set {
        e.address(m);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://land.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

// ---------------------------------------------------------------- encodings

#[derive(Clone, Copy, Debug, PartialEq)]
struct Holder {
    kind: u16,
    account: [u8; 20],
    reference: [u8; 32],
}

impl Holder {
    fn account(a: [u8; 20]) -> Holder {
        Holder {
            kind: ACCOUNT,
            account: a,
            reference: [0; 32],
        }
    }
    fn institution(id: [u8; 32]) -> Holder {
        Holder {
            kind: INSTITUTION,
            account: [0; 20],
            reference: id,
        }
    }
    fn protected(r: [u8; 32]) -> Holder {
        Holder {
            kind: PROTECTED,
            account: [0; 20],
            reference: r,
        }
    }
    fn put(&self, e: &mut Encoder) {
        e.variant(self.kind)
            .address(&self.account)
            .hash(&self.reference);
    }
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        self.put(&mut e);
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct PropertyTerms {
    reference: [u8; 32],
    parcel: [u8; 32],
    description: [u8; 32],
    owners: Vec<(Holder, u16)>,
    instrument: u8,
}

impl PropertyTerms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference)
            .hash(&self.parcel)
            .hash(&self.description)
            .text("https://land.example/description")
            .text("abs.property/v1");
        e.count(self.owners.len());
        for (h, share) in &self.owners {
            h.put(&mut e);
            e.u16(*share);
        }
        cite(&mut e, self.instrument);
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct InterestTerms {
    holder: Holder,
    kind: u16,
    from: u64,
    to: Option<u64>,
    instrument: u8,
}

impl InterestTerms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        self.holder.put(&mut e);
        e.variant(self.kind).u64(self.from);
        match self.to {
            Some(t) => e.some().u64(t),
            None => e.nothing(),
        };
        cite(&mut e, self.instrument);
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct TransferTerms {
    recipient: Holder,
    share: u16,
    agreement: u8,
}

impl TransferTerms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        self.recipient.put(&mut e);
        e.u16(self.share);
        cite(&mut e, self.agreement);
        e.finish()
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn address(&mut self) -> [u8; 20] {
        self.take(20).try_into().unwrap()
    }
    fn hash(&mut self) -> [u8; 32] {
        self.take(32).try_into().unwrap()
    }
    fn holder(&mut self) -> Holder {
        Holder {
            kind: self.u16(),
            account: self.address(),
            reference: self.hash(),
        }
    }
    fn optional_u64(&mut self) -> Option<u64> {
        if self.u8() == 1 {
            Some(self.u64())
        } else {
            None
        }
    }
    fn optional_hash(&mut self) -> Option<[u8; 32]> {
        if self.u8() == 1 {
            Some(self.hash())
        } else {
            None
        }
    }
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Interest {
    property: [u8; 32],
    index: u32,
    holder: Holder,
    kind: u16,
    share: u16,
    to: Option<u64>,
    instrument: [u8; 32],
    rank: u16,
    predecessor: Option<[u8; 32]>,
    successor: Option<[u8; 32]>,
    status: u16,
}

fn interest(b: &[u8]) -> Interest {
    let mut r = Reader { b, at: 0 };
    let property = r.hash();
    let index = r.u32();
    let holder = r.holder();
    let kind = r.u16();
    let share = r.u16();
    r.u64();
    let to = r.optional_u64();
    let instrument = r.hash();
    let rank = r.u16();
    let predecessor = r.optional_hash();
    let successor = r.optional_hash();
    let status = r.u16();
    r.done();
    Interest {
        property,
        index,
        holder,
        kind,
        share,
        to,
        instrument,
        rank,
        predecessor,
        successor,
        status,
    }
}

#[derive(Debug)]
struct Property {
    parcel: [u8; 32],
    description: [u8; 32],
    interests: u32,
    history: u32,
    charges: u16,
    current: Vec<[u8; 32]>,
}

fn property(b: &[u8]) -> Property {
    let mut r = Reader { b, at: 0 };
    let parcel = r.hash();
    r.hash();
    let description = r.hash();
    let interests = r.u32();
    let history = r.u32();
    let charges = r.u16();
    let n = r.u32();
    let current = (0..n).map(|_| r.hash()).collect();
    r.u64();
    r.done();
    Property {
        parcel,
        description,
        interests,
        history,
        charges,
        current,
    }
}

/// (kind, interest, related, instrument, actor)
type Entry = (u16, [u8; 32], [u8; 32], [u8; 32], [u8; 20]);

fn history_page(b: &[u8]) -> (Vec<Entry>, u32) {
    let mut r = Reader { b, at: 0 };
    let n = r.u32();
    let items = (0..n)
        .map(|_| {
            let e = (r.u16(), r.hash(), r.hash(), r.hash(), r.address());
            r.u64();
            e
        })
        .collect();
    let next = r.u32();
    r.done();
    (items, next)
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    land: Address,
    package: Package,
    registry: Address,
    /// The land registry authority: REGISTRAR and REGISTRAR_2.
    lra: [u8; 32],
    /// The high court, named for the registry: JUDGE.
    court: [u8; 32],
    /// A court not named for the registry: OTHER_JUDGE.
    other_court: [u8; 32],
    /// A bank that lends on mortgage: BANKER consents for it.
    bank: [u8; 32],
    reference: u64,
}

fn land_args(registry: &[u8; 20], authority: &[u8; 32], courts: &[[u8; 32]]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(registry).hash(authority).count(courts.len());
    for c in courts {
        e.hash(c);
    }
    e.finish()
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| addr(&net, *i)).collect();
    let mut registrars = Encoder::new();
    members(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let mut w = World {
        net,
        land: registry,
        package: Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(LAND_SOURCE)).unwrap(),
        )
        .unwrap(),
        registry,
        lra: [0; 32],
        court: [0; 32],
        other_court: [0; 32],
        bank: [0; 32],
        reference: 0,
    };
    w.lra = w.institution(
        "LRA",
        &[[51; 32]],
        &[
            (REGISTRAR, role("registrar")),
            (REGISTRAR_2, role("registrar")),
        ],
    );
    w.court = w.institution("HCT", &[[52; 32]], &[(JUDGE, role("court"))]);
    w.other_court = w.institution("OCT", &[[53; 32]], &[(OTHER_JUDGE, role("court"))]);
    w.bank = w.institution("BNK", &[[54; 32]], &[(BANKER, role("consent"))]);
    let args = land_args(&w.registry.to_bytes(), &w.lra, &[w.court]);
    let (land, package) = support::deploy(&mut w.net, &support::source(LAND_SOURCE), args).unwrap();
    w.land = land;
    w.package = package;
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn account(&self, i: usize) -> Holder {
        Holder::account(self.addr(i))
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.land;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.land, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.land, routine, args);
        support::error_name(&self.package, Some(&self.land), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.land), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x4B; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// An ABS-014 change through its registrars (the three governors).
    fn registrars(&mut self, kind: &str, routine: &str, params: &[u8]) {
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
            .u64(1)
            .hash(&hash_of(params))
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
            routine,
            cat(&[params, &reference]),
        ));
    }

    fn institution(
        &mut self,
        short: &str,
        keys: &[[u8; 32]],
        reps: &[(usize, [u8; 32])],
    ) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(keys.len());
        for k in keys {
            e.fixed(k);
        }
        e.u8(1).count(reps.len() + 1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        for (who, r) in reps {
            e.address(&self.addr(*who)).hash(r).u64(0).nothing();
        }
        let params = e.finish();
        self.registrars("abs014.register", "register", &params);
        support::view(
            &self.net,
            self.registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn subject(&self, tag: &str, target: &[u8; 32], detail: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(tag)
            .u32(CHAIN_ID)
            .address(&self.land.to_bytes())
            .hash(target)
            .hash(detail);
        hash_of(&e.finish())
    }

    fn property_id(&self, parcel: &[u8; 32], reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs022.property")
            .u32(CHAIN_ID)
            .address(&self.land.to_bytes())
            .hash(parcel)
            .hash(reference);
        hash_of(&e.finish())
    }

    fn interest_id(&self, property: &[u8; 32], n: u32) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs022.interest")
            .u32(CHAIN_ID)
            .address(&self.land.to_bytes())
            .hash(property)
            .u32(n);
        hash_of(&e.finish())
    }

    fn registration_id(&self, property: &[u8; 32], t: &InterestTerms) -> [u8; 32] {
        self.subject("abs022.registration", property, &hash_of(&t.encode()))
    }

    fn transfer_id(&self, interest: &[u8; 32], t: &TransferTerms) -> [u8; 32] {
        self.subject("abs022.transfer", interest, &hash_of(&t.encode()))
    }

    fn discharge_id(&self, interest: &[u8; 32], instrument: u8) -> [u8; 32] {
        self.subject("abs022.discharge", interest, &[instrument; 32])
    }

    fn parcel(&mut self, from: usize) -> ([u8; 32], Receipt) {
        let parcel = self.next_reference();
        let r = self.call(from, "registerParcel", cat(&[&parcel, &reference_of(20)]));
        (parcel, r)
    }

    fn property_terms(&mut self, parcel: &[u8; 32]) -> PropertyTerms {
        PropertyTerms {
            reference: self.next_reference(),
            parcel: *parcel,
            description: [21; 32],
            owners: vec![
                (self.account(OWNER_A), 6_000),
                (self.account(OWNER_B), 4_000),
            ],
            instrument: 22,
        }
    }

    /// A parcel with a property owned 60/40 by OWNER_A and OWNER_B.
    fn property(&mut self) -> [u8; 32] {
        let (parcel, r) = self.parcel(REGISTRAR);
        World::ok(&r);
        let t = self.property_terms(&parcel);
        World::ok(&self.call(REGISTRAR, "registerProperty", t.encode()));
        self.property_id(&parcel, &t.reference)
    }

    fn prop(&self, id: &[u8; 32]) -> Property {
        property(&self.view("propertyOf", id.to_vec()))
    }

    fn interest(&self, id: &[u8; 32]) -> Interest {
        interest(&self.view("interestOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("statusOf", id.to_vec()).try_into().unwrap())
    }

    fn ownership(&self, property: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            self.view("ownershipOf", property.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    /// The current freehold of `holder` on the property.
    fn freehold_of(&self, property: &[u8; 32], holder: &Holder) -> [u8; 32] {
        *self
            .prop(property)
            .current
            .iter()
            .find(|id| {
                let x = self.interest(id);
                x.kind == FREEHOLD && x.holder == *holder
            })
            .unwrap()
    }

    fn consent(&mut self, from: usize, subject: &[u8; 32], as_holder: &Holder) -> Receipt {
        self.call(from, "consent", cat(&[subject, &as_holder.encode()]))
    }

    fn register_interest(
        &mut self,
        from: usize,
        property: &[u8; 32],
        t: &InterestTerms,
    ) -> Receipt {
        self.call(from, "registerInterest", cat(&[property, &t.encode()]))
    }

    fn interest_terms(&self, holder: Holder, kind: u16, instrument: u8) -> InterestTerms {
        InterestTerms {
            holder,
            kind,
            from: next_block_ms(&self.net),
            to: None,
            instrument,
        }
    }

    /// Registers `t` with any owner consent it needs; returns the new interest's id.
    fn registered(&mut self, property: &[u8; 32], t: &InterestTerms) -> [u8; 32] {
        if [LEASEHOLD, EASEMENT, MORTGAGE].contains(&t.kind) {
            let subject = self.registration_id(property, t);
            for id in self.prop(property).current {
                let x = self.interest(&id);
                if x.kind == FREEHOLD {
                    let who = (0..ACCOUNTS)
                        .find(|i| self.addr(*i) == x.holder.account)
                        .unwrap();
                    World::ok(&self.consent(who, &subject, &x.holder));
                }
            }
        }
        World::ok(&self.register_interest(REGISTRAR, property, t));
        let n = self.prop(property).interests;
        self.interest_id(property, n)
    }

    fn transfer(&mut self, from: usize, interest: &[u8; 32], t: &TransferTerms) -> Receipt {
        self.call(from, "transferInterest", cat(&[interest, &t.encode()]))
    }

    fn discharge(&mut self, from: usize, interest: &[u8; 32], instrument: u8) -> Receipt {
        self.call(
            from,
            "dischargeInterest",
            cat(&[interest, &reference_of(instrument)]),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn order(
        &mut self,
        from: usize,
        court: &[u8; 32],
        action: u16,
        property: &[u8; 32],
        interest: &[u8; 32],
        recipient: Holder,
        share: u16,
        until: Option<u64>,
    ) -> Receipt {
        let mut e = Encoder::new();
        e.hash(court).variant(action).hash(property).hash(interest);
        recipient.put(&mut e);
        e.u16(share);
        match until {
            Some(u) => e.some().u64(u),
            None => e.nothing(),
        };
        cite(&mut e, 99);
        self.call(from, "applyCourtOrder", e.finish())
    }

    fn history(&self, property: &[u8; 32], cursor: u32) -> (Vec<Entry>, u32) {
        history_page(&self.view("historyOf", cat(&[property, &cursor.to_le_bytes()])))
    }
}

type PropertyEdit = Box<dyn Fn(&mut PropertyTerms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 22, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(22)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 22, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("registrarRole", Vec::new()), role("registrar"));
    assert_eq!(w.view("consentRole", Vec::new()), role("consent"));
    assert_eq!(w.view("courtRole", Vec::new()), role("court"));
    assert_eq!(w.view("registryAuthority", Vec::new()), w.lra);
    assert_eq!(
        w.view("orderingCourts", Vec::new()),
        cat(&[&1u32.to_le_bytes(), &w.court])
    );
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    let (p, r) = ([5; 32], [6; 32]);
    assert_eq!(
        w.view("propertyIdOf", cat(&[&p, &r])),
        w.property_id(&p, &r).to_vec()
    );
    assert_eq!(
        w.view("interestIdOf", cat(&[&p, &3u32.to_le_bytes()])),
        w.interest_id(&p, 3).to_vec()
    );
    let t = w.interest_terms(w.account(LIENOR), LIEN, 7);
    assert_eq!(
        w.view("registrationIdOf", cat(&[&p, &t.encode()])),
        w.registration_id(&p, &t).to_vec()
    );
    let tt = TransferTerms {
        recipient: w.account(BUYER),
        share: 10,
        agreement: 8,
    };
    assert_eq!(
        w.view("transferIdOf", cat(&[&p, &tt.encode()])),
        w.transfer_id(&p, &tt).to_vec()
    );
    assert_eq!(
        w.view("dischargeIdOf", cat(&[&p, &[9; 32]])),
        w.discharge_id(&p, 9).to_vec()
    );
    for routine in [
        "parcelOf",
        "propertyOf",
        "interestOf",
        "statusOf",
        "ownershipOf",
    ] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    let registry = w.registry.to_bytes();
    let (lra, court) = (w.lra, w.court);
    for (args, wanted) in [
        (land_args(&[0; 20], &lra, &[court]), "ZeroAddress"),
        (land_args(&registry, &[0; 32], &[court]), "InvalidInput"),
        (land_args(&registry, &lra, &[]), "InvalidInput"),
        (land_args(&registry, &lra, &[[0; 32]]), "InvalidInput"),
        (land_args(&registry, &lra, &[lra]), "InvalidInput"),
        (land_args(&registry, &lra, &[court, court]), "AlreadyExists"),
    ] {
        let r = support::deploy(&mut w.net, &support::source(LAND_SOURCE), args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_registrars_register_parcels_and_properties_with_shares_summing_to_10000() {
    let mut w = world();
    for who in [OUTSIDER, JUDGE, OWNER_A] {
        let (_, r) = w.parcel(who);
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(
        REGISTRAR,
        "registerParcel",
        cat(&[&[0; 32], &reference_of(20)]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.call(
        REGISTRAR,
        "registerParcel",
        cat(&[&[7; 32], &[0; 32], &reference_of(20)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let (parcel, r) = w.parcel(REGISTRAR);
    World::ok(&r);
    assert_eq!(&event_named(&r, "ParcelRegistered")[0][70..102], &[20; 32]);
    let r = w.call(
        REGISTRAR_2,
        "registerParcel",
        cat(&[&parcel, &reference_of(20)]),
    );
    w.refused(&r, "AlreadyExists");
    let r = w.call(
        REGISTRAR_2,
        "resurveyParcel",
        cat(&[&parcel, &reference_of(23)]),
    );
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "ParcelResurveyed")[0][102..106],
        &2u32.to_le_bytes()
    );
    let b = w.view("parcelOf", parcel.to_vec());
    assert_eq!(&b[..32], &[23; 32]);
    assert_eq!(&b[32..36], &2u32.to_le_bytes());

    let good = w.property_terms(&parcel);
    let registrar = w.account(REGISTRAR);
    let a = w.account(OWNER_A);
    let cases: Vec<(PropertyEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.description = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.instrument = 0), "InvalidInput"),
        (Box::new(|t| t.parcel = [9; 32]), "NotFound"),
        (Box::new(|t| t.owners.clear()), "InvalidInput"),
        (Box::new(|t| t.owners[1].1 = 3_999), "ShareSumInvalid"),
        (Box::new(|t| t.owners[1].1 = 4_001), "ShareSumInvalid"),
        (
            Box::new(|t| {
                t.owners[0].1 = 10_000;
                t.owners[1].1 = 0;
            }),
            "InvalidInput",
        ),
        (Box::new(move |t| t.owners[1].0 = a), "AlreadyExists"),
        (
            Box::new(move |t| t.owners[1].0 = registrar),
            "RegistrarConflicted",
        ),
        (
            Box::new(|t| t.owners[1].0 = Holder::account([0; 20])),
            "ZeroAddress",
        ),
        (
            Box::new(|t| t.owners[1].0.reference = [1; 32]),
            "InvalidInput",
        ),
        (
            Box::new(|t| t.owners[1].0 = Holder::institution([0; 32])),
            "InvalidInput",
        ),
        (
            Box::new(|t| {
                let mut h = Holder::protected([3; 32]);
                h.account = [3; 20];
                t.owners[1].0 = h;
            }),
            "InvalidInput",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.call(REGISTRAR, "registerProperty", t.encode());
        w.refused(&r, wanted);
    }
    let r = w.call(OUTSIDER, "registerProperty", good.encode());
    w.refused(&r, "RoleMissing");
    let r = w.call(REGISTRAR, "registerProperty", good.encode());
    World::ok(&r);
    let id = w.property_id(&parcel, &good.reference);
    let registered = event_named(&r, "PropertyRegistered");
    assert_eq!(&registered[0][10..42], &id);
    assert_eq!(registered[0][134], 2);
    assert_eq!(event_named(&r, "InterestRegistered").len(), 2);
    let p = w.prop(&id);
    assert_eq!((p.parcel, p.description), (parcel, [21; 32]));
    assert_eq!((p.interests, p.history, p.charges), (2, 2, 0));
    assert_eq!(
        p.current,
        vec![w.interest_id(&id, 1), w.interest_id(&id, 2)]
    );
    let x = w.interest(&p.current[0]);
    assert_eq!(
        (x.property, x.index, x.holder, x.kind, x.share),
        (id, 1, w.account(OWNER_A), FREEHOLD, 6_000)
    );
    assert_eq!((x.to, x.instrument, x.status), (None, [22; 32], CURRENT));
    assert_eq!(w.ownership(&id), 10_000);
    let r = w.call(REGISTRAR, "registerProperty", good.encode());
    w.refused(&r, "AlreadyExists");
    // Institutions and protected holders may own.
    let mut mixed = w.property_terms(&parcel);
    mixed.owners = vec![
        (Holder::institution(w.bank), 5_000),
        (Holder::protected([77; 32]), 5_000),
    ];
    World::ok(&w.call(REGISTRAR, "registerProperty", mixed.encode()));
    assert_eq!(
        &w.view("parcelOf", parcel.to_vec())[36..40],
        &2u32.to_le_bytes()
    );
    // A retired parcel takes no new properties and no new surveys.
    let r = w.call(
        REGISTRAR,
        "retireParcel",
        cat(&[&parcel, &reference_of(24)]),
    );
    World::ok(&r);
    let late = w.property_terms(&parcel);
    let r = w.call(REGISTRAR, "registerProperty", late.encode());
    w.refused(&r, "ParcelRetired");
    let r = w.call(
        REGISTRAR,
        "resurveyParcel",
        cat(&[&parcel, &reference_of(25)]),
    );
    w.refused(&r, "ParcelRetired");
    let r = w.call(
        REGISTRAR,
        "retireParcel",
        cat(&[&parcel, &reference_of(24)]),
    );
    w.refused(&r, "ParcelRetired");
}

#[test]
fn c03_holders_consent_and_charges_need_the_owners_consent_to_be_registered() {
    let mut w = world();
    let id = w.property();
    let bank = Holder::institution(w.bank);
    for kind in [FREEHOLD, COURT_ORDER] {
        let t = w.interest_terms(w.account(LIENOR), kind, 30);
        let r = w.register_interest(REGISTRAR, &id, &t);
        w.refused(&r, "InvalidInput");
    }
    let mortgage = w.interest_terms(bank, MORTGAGE, 31);
    let subject = w.registration_id(&id, &mortgage);
    let r = w.register_interest(REGISTRAR, &id, &mortgage);
    w.refused(&r, "ConsentMissing");
    // Consent: an account for itself, an institution through its consent role.
    let a = w.account(OWNER_A);
    let r = w.consent(OUTSIDER, &subject, &a);
    w.refused(&r, "Unauthorized");
    let r = w.consent(OUTSIDER, &subject, &bank);
    w.refused(&r, "RoleMissing");
    let r = w.consent(OUTSIDER, &subject, &Holder::protected([77; 32]));
    w.refused(&r, "Unauthorized");
    let r = w.consent(OWNER_A, &[0; 32], &a);
    w.refused(&r, "InvalidInput");
    let r = w.consent(OWNER_A, &subject, &a);
    World::ok(&r);
    let recorded = event_named(&r, "ConsentRecorded");
    assert_eq!(&recorded[0][10..42], &subject);
    assert_eq!(&recorded[0][70..102], &hash_of(&a.encode()));
    assert_eq!(&recorded[0][102..104], &[1, 0]);
    let r = w.consent(OWNER_A, &subject, &a);
    w.refused(&r, "AlreadyExists");
    let r = w.register_interest(REGISTRAR, &id, &mortgage);
    w.refused(&r, "ConsentMissing");
    let b = w.account(OWNER_B);
    World::ok(&w.consent(OWNER_B, &subject, &b));
    assert_eq!(
        w.view("hasConsented", cat(&[&subject, &b.encode()])),
        vec![1]
    );
    World::ok(&w.call(OWNER_B, "withdrawConsent", cat(&[&subject, &b.encode()])));
    assert_eq!(
        w.view("hasConsented", cat(&[&subject, &b.encode()])),
        vec![0]
    );
    let r = w.call(OWNER_B, "withdrawConsent", cat(&[&subject, &b.encode()]));
    w.refused(&r, "NotFound");
    World::ok(&w.consent(OWNER_B, &subject, &b));
    let r = w.register_interest(OUTSIDER, &id, &mortgage);
    w.refused(&r, "RoleMissing");
    let r = w.register_interest(REGISTRAR, &id, &mortgage);
    World::ok(&r);
    let registered = event_named(&r, "InterestRegistered");
    assert_eq!(&registered[0][102..104], &MORTGAGE.to_le_bytes());
    assert_eq!(&registered[0][104..136], &hash_of(&bank.encode()));
    assert_eq!(&registered[0][138..140], &1u16.to_le_bytes());
    let r = w.register_interest(REGISTRAR, &id, &mortgage);
    w.refused(&r, "AlreadyExists");
    // A lien or restriction needs no consent; liens and mortgages rank in order.
    let lien = w.interest_terms(w.account(LIENOR), LIEN, 32);
    let lien_id = w.registered(&id, &lien);
    let x = w.interest(&lien_id);
    assert_eq!((x.kind, x.rank, x.share), (LIEN, 2, 0));
    let restriction = w.interest_terms(Holder::protected([78; 32]), RESTRICTION, 33);
    let restricted = w.registered(&id, &restriction);
    assert_eq!(w.interest(&restricted).rank, 0);
    assert_eq!(w.prop(&id).charges, 2);
    // A lease by the owners, with a term.
    let mut lease = w.interest_terms(w.account(BUYER), LEASEHOLD, 34);
    lease.to = Some(lease.from);
    let r = w.register_interest(REGISTRAR, &id, &lease);
    w.refused(&r, "InvalidInput");
    lease.from = 1;
    lease.to = Some(2);
    let r = w.register_interest(REGISTRAR, &id, &lease);
    w.refused(&r, "InvalidInput");
    lease.to = Some(next_block_ms(&w.net) + 365 * DAY_MS);
    let lease_id = w.registered(&id, &lease);
    assert_eq!(w.interest(&lease_id).to, lease.to);
    // A registrar records nothing it is party to.
    let mine = w.interest_terms(w.account(REGISTRAR), LIEN, 35);
    let r = w.register_interest(REGISTRAR, &id, &mine);
    w.refused(&r, "RegistrarConflicted");
    // A registrar records a protected holder's consent from its instrument.
    let protected = Holder::protected([78; 32]);
    let d = w.discharge_id(&restricted, 36);
    let r = w.call(
        OUTSIDER,
        "recordConsent",
        cat(&[&d, &protected.encode(), &reference_of(37)]),
    );
    w.refused(&r, "RoleMissing");
    let r = w.call(
        REGISTRAR,
        "recordConsent",
        cat(&[&d, &a.encode(), &reference_of(37)]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.call(
        REGISTRAR,
        "recordConsent",
        cat(&[&d, &protected.encode(), &reference_of(37)]),
    );
    World::ok(&r);
    assert_eq!(&event_named(&r, "ConsentRecorded")[0][102..104], &[1, 1]);
}

#[test]
fn c04_transfers_need_consent_and_are_blocked_by_charges_and_restrictions() {
    let mut w = world();
    let id = w.property();
    let bank = Holder::institution(w.bank);
    let mortgage = w.interest_terms(bank, MORTGAGE, 31);
    let mortgage_id = w.registered(&id, &mortgage);
    let lienor = w.account(LIENOR);
    let lien = w.interest_terms(lienor, LIEN, 32);
    w.registered(&id, &lien);
    let a = w.account(OWNER_A);
    let a_freehold = w.freehold_of(&id, &a);
    let t = TransferTerms {
        recipient: w.account(BUYER),
        share: 2_500,
        agreement: 40,
    };
    let subject = w.transfer_id(&a_freehold, &t);
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "ConsentMissing");
    World::ok(&w.consent(OWNER_A, &subject, &a));
    let r = w.transfer(OUTSIDER, &a_freehold, &t);
    w.refused(&r, "RoleMissing");
    // Each current charge holder must consent to this transfer.
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "TransferBlocked");
    World::ok(&w.consent(BANKER, &subject, &bank));
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "TransferBlocked");
    World::ok(&w.consent(LIENOR, &subject, &lienor));
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    World::ok(&r);
    let moved = event_named(&r, "InterestTransferred");
    let successor: [u8; 32] = moved[0][102..134].try_into().unwrap();
    let remainder: [u8; 32] = moved[0][134..166].try_into().unwrap();
    assert_eq!(&moved[0][70..102], &a_freehold);
    assert_eq!(&moved[0][166..168], &2_500u16.to_le_bytes());
    assert_eq!(moved[0][200], 0);
    let old = w.interest(&a_freehold);
    assert_eq!((old.status, old.successor), (TRANSFERRED, Some(successor)));
    let bought = w.interest(&successor);
    assert_eq!(
        (bought.holder, bought.share, bought.predecessor),
        (w.account(BUYER), 2_500, Some(a_freehold))
    );
    assert_eq!(bought.instrument, [40; 32]);
    let kept = w.interest(&remainder);
    assert_eq!((kept.holder, kept.share), (a, 3_500));
    assert_eq!(w.ownership(&id), 10_000);
    assert!(!w.prop(&id).current.contains(&a_freehold));
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "InterestNotCurrent");

    // Terms: the share, the recipient and the registrar's own interest.
    let b = w.account(OWNER_B);
    let b_freehold = w.freehold_of(&id, &b);
    let to_registrar = TransferTerms {
        recipient: w.account(REGISTRAR),
        share: 100,
        agreement: 41,
    };
    let r = w.transfer(REGISTRAR, &b_freehold, &to_registrar);
    w.refused(&r, "RegistrarConflicted");
    let consenting = |w: &mut World, terms: &TransferTerms| {
        let s = w.transfer_id(&b_freehold, terms);
        World::ok(&w.consent(OWNER_B, &s, &b));
        World::ok(&w.consent(BANKER, &s, &bank));
        World::ok(&w.consent(LIENOR, &s, &lienor));
    };
    for (share, recipient, wanted) in [
        (0, w.account(BUYER), "InvalidInput"),
        (4_001, w.account(BUYER), "InvalidInput"),
        (100, b, "InvalidInput"),
        (100, Holder::account([0; 20]), "ZeroAddress"),
    ] {
        let terms = TransferTerms {
            recipient,
            share,
            agreement: 42,
        };
        consenting(&mut w, &terms);
        let r = w.transfer(REGISTRAR, &b_freehold, &terms);
        w.refused(&r, wanted);
    }
    // A mortgage is assigned with its holder's consent; the lien does not block it.
    let assign = TransferTerms {
        recipient: w.account(OUTSIDER),
        share: 0,
        agreement: 43,
    };
    let s = w.transfer_id(&mortgage_id, &assign);
    World::ok(&w.consent(BANKER, &s, &bank));
    World::ok(&w.transfer(REGISTRAR, &mortgage_id, &assign));
    // A current restriction blocks every transfer, whoever consents.
    let protected = Holder::protected([78; 32]);
    let restriction = w.interest_terms(protected, RESTRICTION, 33);
    let restricted = w.registered(&id, &restriction);
    let whole = TransferTerms {
        recipient: w.account(BUYER),
        share: 4_000,
        agreement: 44,
    };
    let s = w.transfer_id(&b_freehold, &whole);
    World::ok(&w.consent(OWNER_B, &s, &b));
    World::ok(&w.consent(LIENOR, &s, &lienor));
    let r = w.transfer(REGISTRAR, &b_freehold, &whole);
    w.refused(&r, "TransferBlocked");
    let d = w.discharge_id(&restricted, 45);
    World::ok(&w.call(
        REGISTRAR_2,
        "recordConsent",
        cat(&[&d, &protected.encode(), &reference_of(46)]),
    ));
    World::ok(&w.discharge(REGISTRAR, &restricted, 45));
    // The mortgage's new holder must consent; the bank's earlier consents no longer count.
    let r = w.transfer(REGISTRAR, &b_freehold, &whole);
    w.refused(&r, "TransferBlocked");
    let outsider = w.account(OUTSIDER);
    World::ok(&w.consent(OUTSIDER, &s, &outsider));
    let r = w.transfer(REGISTRAR, &b_freehold, &whole);
    World::ok(&r);
    // A whole transfer leaves no remainder.
    assert_eq!(
        &event_named(&r, "InterestTransferred")[0][134..166],
        &[0; 32]
    );
    assert_eq!(w.ownership(&id), 10_000);
}

#[test]
fn c05_interests_are_discharged_with_consent_and_lapse_at_the_end_of_their_term() {
    let mut w = world();
    let id = w.property();
    let bank = Holder::institution(w.bank);
    let mortgage = w.interest_terms(bank, MORTGAGE, 31);
    let mortgage_id = w.registered(&id, &mortgage);
    let r = w.discharge(REGISTRAR, &mortgage_id, 50);
    w.refused(&r, "ConsentMissing");
    let r = w.call(
        REGISTRAR,
        "dischargeInterest",
        cat(&[&mortgage_id, &[0; 32], &reference_of(50)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    World::ok(&w.consent(BANKER, &w.discharge_id(&mortgage_id, 50), &bank));
    let r = w.discharge(OUTSIDER, &mortgage_id, 50);
    w.refused(&r, "RoleMissing");
    let r = w.discharge(REGISTRAR, &mortgage_id, 50);
    World::ok(&r);
    let released = event_named(&r, "InterestDischarged");
    assert_eq!(&released[0][70..102], &mortgage_id);
    assert_eq!(released[0][134], 0);
    assert_eq!(w.status(&mortgage_id), DISCHARGED);
    assert!(!w.prop(&id).current.contains(&mortgage_id));
    let r = w.discharge(REGISTRAR, &mortgage_id, 50);
    w.refused(&r, "InterestNotCurrent");
    // A freehold is never discharged.
    let a = w.account(OWNER_A);
    let a_freehold = w.freehold_of(&id, &a);
    World::ok(&w.consent(OWNER_A, &w.discharge_id(&a_freehold, 51), &a));
    let r = w.discharge(REGISTRAR, &a_freehold, 51);
    w.refused(&r, "InvalidInput");
    // A lien with a term stops blocking when it ends, and is then discharged without consent.
    let lienor = w.account(LIENOR);
    let mut lien = w.interest_terms(lienor, LIEN, 32);
    let ends = next_block_ms(&w.net) + 10 * DAY_MS;
    lien.to = Some(ends);
    let lien_id = w.registered(&id, &lien);
    let t = TransferTerms {
        recipient: w.account(BUYER),
        share: 1_000,
        agreement: 52,
    };
    World::ok(&w.consent(OWNER_A, &w.transfer_id(&a_freehold, &t), &a));
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "TransferBlocked");
    w.wait_until(ends);
    assert_eq!(w.status(&lien_id), LAPSED);
    assert_eq!(w.interest(&lien_id).status, CURRENT);
    World::ok(&w.transfer(REGISTRAR, &a_freehold, &t));
    World::ok(&w.discharge(REGISTRAR_2, &lien_id, 53));
    assert_eq!(w.status(&lien_id), DISCHARGED);
    assert_eq!(w.ownership(&id), 10_000);
}

#[test]
fn c06_named_courts_restrain_discharge_and_vest_by_order() {
    let mut w = world();
    let id = w.property();
    let other = w.property();
    let buyer = w.account(BUYER);
    let none = [0; 32];
    let (court, other_court) = (w.court, w.other_court);
    let r = w.order(
        OTHER_JUDGE,
        &other_court,
        RESTRAIN,
        &id,
        &none,
        buyer,
        0,
        None,
    );
    w.refused(&r, "NotACourt");
    for who in [OUTSIDER, REGISTRAR, OTHER_JUDGE] {
        let r = w.order(who, &court, RESTRAIN, &id, &none, buyer, 0, None);
        w.refused(&r, "RoleMissing");
    }
    let r = w.order(JUDGE, &court, RESTRAIN, &id, &[1; 32], buyer, 0, None);
    w.refused(&r, "InvalidInput");
    let r = w.order(JUDGE, &court, RESTRAIN, &id, &none, buyer, 0, Some(1));
    w.refused(&r, "InvalidInput");
    let r = w.order(JUDGE, &court, RESTRAIN, &id, &none, buyer, 0, None);
    World::ok(&r);
    let applied = event_named(&r, "CourtOrderApplied");
    let restraint: [u8; 32] = applied[0][104..136].try_into().unwrap();
    assert_eq!(&applied[0][70..102], &court);
    assert_eq!(&applied[0][102..104], &RESTRAIN.to_le_bytes());
    let x = w.interest(&restraint);
    assert_eq!(
        (x.kind, x.holder, x.instrument),
        (COURT_ORDER, Holder::institution(court), [99; 32])
    );
    // The restraint blocks transfers, and only a court discharges it.
    let a = w.account(OWNER_A);
    let a_freehold = w.freehold_of(&id, &a);
    let t = TransferTerms {
        recipient: buyer,
        share: 6_000,
        agreement: 60,
    };
    World::ok(&w.consent(OWNER_A, &w.transfer_id(&a_freehold, &t), &a));
    let r = w.transfer(REGISTRAR, &a_freehold, &t);
    w.refused(&r, "TransferBlocked");
    let r = w.discharge(REGISTRAR, &restraint, 61);
    w.refused(&r, "InvalidInput");
    // A court vests without the holder's consent, despite the restraint.
    let b = w.account(OWNER_B);
    let b_freehold = w.freehold_of(&id, &b);
    let r = w.order(JUDGE, &court, VEST, &other, &b_freehold, buyer, 4_000, None);
    w.refused(&r, "InvalidInput");
    let r = w.order(JUDGE, &court, VEST, &id, &b_freehold, buyer, 4_000, None);
    World::ok(&r);
    let moved = event_named(&r, "InterestTransferred");
    assert_eq!(moved[0][200], 1);
    assert_eq!(w.status(&b_freehold), TRANSFERRED);
    assert_eq!(w.ownership(&id), 10_000);
    let r = w.order(JUDGE, &court, VEST, &id, &b_freehold, buyer, 4_000, None);
    w.refused(&r, "InterestNotCurrent");
    let r = w.order(JUDGE, &court, DISCHARGE, &id, &a_freehold, buyer, 0, None);
    w.refused(&r, "InvalidInput");
    let r = w.order(JUDGE, &court, DISCHARGE, &id, &restraint, buyer, 0, None);
    World::ok(&r);
    assert_eq!(event_named(&r, "InterestDischarged")[0][134], 1);
    World::ok(&w.transfer(REGISTRAR, &a_freehold, &t));
    assert_eq!(w.ownership(&id), 10_000);
    // Court-made changes name the court in the history.
    let (entries, _) = w.history(&id, 1);
    let vested = entries
        .iter()
        .find(|e| e.0 == CONVEYANCE && e.1 == b_freehold)
        .unwrap();
    assert_eq!(vested.2, court);
    let lifted = entries
        .iter()
        .find(|e| e.0 == RELEASE && e.1 == restraint)
        .unwrap();
    assert_eq!(lifted.2, court);
}

#[test]
fn c07_history_is_complete_and_paged_and_current_interests_are_bounded() {
    let mut w = world();
    let id = w.property();
    let lienor = w.account(LIENOR);
    // Two freeholds and thirty liens fill the property's current interests.
    for n in 0..30 {
        let lien = w.interest_terms(lienor, LIEN, 100 + n);
        w.registered(&id, &lien);
    }
    let lien = w.interest_terms(lienor, LIEN, 200);
    let r = w.register_interest(REGISTRAR, &id, &lien);
    w.refused(&r, "LimitExceeded");
    let p = w.prop(&id);
    assert_eq!((p.current.len(), p.interests, p.history), (32, 32, 32));
    let (first, next) = w.history(&id, 1);
    assert_eq!((first.len(), next), (16, 17));
    assert_eq!(first[0].0, REGISTRATION);
    assert_eq!(first[0].1, w.interest_id(&id, 1));
    assert_eq!(first[0].3, [22; 32]);
    assert_eq!(first[0].4, w.addr(REGISTRAR));
    let (second, next) = w.history(&id, 17);
    assert_eq!((second.len(), next), (16, 0));
    assert_eq!(second[15].1, w.interest_id(&id, 32));
    assert_eq!(
        w.view_error("historyOf", cat(&[&id, &0u32.to_le_bytes()])),
        "InvalidInput"
    );
    // Discharging frees a place; the history keeps growing.
    let first_lien = w.interest_id(&id, 3);
    World::ok(&w.consent(LIENOR, &w.discharge_id(&first_lien, 201), &lienor));
    World::ok(&w.discharge(REGISTRAR, &first_lien, 201));
    let lien_id = w.registered(&id, &lien);
    let p = w.prop(&id);
    assert_eq!((p.current.len(), p.interests, p.history), (32, 33, 34));
    let (tail, next) = w.history(&id, 33);
    assert_eq!((tail.len(), next), (2, 0));
    assert_eq!((tail[0].0, tail[0].1), (RELEASE, first_lien));
    assert_eq!((tail[1].0, tail[1].1), (REGISTRATION, lien_id));
    assert_eq!(w.interest(&first_lien).status, DISCHARGED);
}

#[test]
fn c08_random_transfers_keep_ownership_at_exactly_10000() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(22_022),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Up to eight steps: which current freehold, to which of four accounts, what percent of
    // it, and whether a restriction is in force first.
    let step = (0usize..8, 0usize..4, 1u32..=100, any::<bool>());
    runner
        .run(&proptest::collection::vec(step, 1..8), |steps| {
            let mut w = world();
            let id = w.property();
            let people = [OWNER_A, OWNER_B, BUYER, OUTSIDER];
            let mut model: Vec<([u8; 32], usize, u16)> = vec![
                (w.interest_id(&id, 1), OWNER_A, 6_000),
                (w.interest_id(&id, 2), OWNER_B, 4_000),
            ];
            let protected = Holder::protected([78; 32]);
            let mut restriction: Option<[u8; 32]> = None;
            let mut serial = 0u8;
            for (pick, to, percent, restrict) in &steps {
                serial += 1;
                if *restrict && restriction.is_none() {
                    let t = w.interest_terms(protected, RESTRICTION, serial);
                    restriction = Some(w.registered(&id, &t));
                } else if !*restrict && let Some(r) = restriction.take() {
                    let d = w.discharge_id(&r, serial);
                    World::ok(&w.call(
                        REGISTRAR,
                        "recordConsent",
                        cat(&[&d, &protected.encode(), &reference_of(serial)]),
                    ));
                    World::ok(&w.discharge(REGISTRAR, &r, serial));
                }
                let k = pick % model.len();
                let (from_id, holder, share) = model[k];
                let recipient = people[*to];
                let part = u16::try_from((u32::from(share) * percent / 100).max(1)).unwrap();
                let t = TransferTerms {
                    recipient: w.account(recipient),
                    share: part,
                    agreement: serial,
                };
                let s = w.transfer_id(&from_id, &t);
                let holder_h = w.account(holder);
                World::ok(&w.consent(holder, &s, &holder_h));
                let r = w.transfer(REGISTRAR, &from_id, &t);
                if restriction.is_some() {
                    w.refused(&r, "TransferBlocked");
                } else if recipient == holder {
                    w.refused(&r, "InvalidInput");
                } else {
                    World::ok(&r);
                    let moved = event_named(&r, "InterestTransferred");
                    let successor: [u8; 32] = moved[0][102..134].try_into().unwrap();
                    let remainder: [u8; 32] = moved[0][134..166].try_into().unwrap();
                    model.remove(k);
                    model.push((successor, recipient, part));
                    if part < share {
                        model.push((remainder, holder, share - part));
                    }
                }
                prop_assert_eq!(w.ownership(&id), 10_000);
                for person in people {
                    let wanted: u32 = model
                        .iter()
                        .filter(|m| m.1 == person)
                        .map(|m| u32::from(m.2))
                        .sum();
                    let held: u32 = w
                        .prop(&id)
                        .current
                        .iter()
                        .map(|c| w.interest(c))
                        .filter(|x| x.kind == FREEHOLD && x.holder == w.account(person))
                        .map(|x| u32::from(x.share))
                        .sum();
                    prop_assert_eq!(held, wanted);
                }
            }
            let p = w.prop(&id);
            let (page, _) = w.history(&id, 1);
            prop_assert_eq!(u32::try_from(page.len()).unwrap(), p.history.min(16));
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let (parcel, r) = w.parcel(REGISTRAR);
    World::ok(&r);
    let parcel_cost = r.eu_used;
    let mut t = w.property_terms(&parcel);
    t.owners = (0..16).map(|k| (w.account(OWNERS + k), 625)).collect();
    let r = w.call(REGISTRAR, "registerProperty", t.encode());
    World::ok(&r);
    let property_cost = r.eu_used;
    let id = w.property_id(&parcel, &t.reference);
    // A mortgage with sixteen owners' consents checked.
    let bank = Holder::institution(w.bank);
    let mortgage = w.interest_terms(bank, MORTGAGE, 31);
    let subject = w.registration_id(&id, &mortgage);
    let mut consent_cost = 0;
    for k in 0..16 {
        let h = w.account(OWNERS + k);
        let r = w.consent(OWNERS + k, &subject, &h);
        World::ok(&r);
        consent_cost = consent_cost.max(r.eu_used);
    }
    let r = w.register_interest(REGISTRAR, &id, &mortgage);
    World::ok(&r);
    let mortgage_cost = r.eu_used;
    // Fourteen liens bring the current interests to 31.
    let lienor = w.account(LIENOR);
    for n in 0..14 {
        let lien = w.interest_terms(lienor, LIEN, 100 + n);
        w.registered(&id, &lien);
    }
    // A part transfer checked against fifteen charges, leaving 32 current.
    let seller = w.account(OWNERS);
    let from = w.freehold_of(&id, &seller);
    let tt = TransferTerms {
        recipient: w.account(BUYER),
        share: 300,
        agreement: 40,
    };
    let s = w.transfer_id(&from, &tt);
    World::ok(&w.consent(OWNERS, &s, &seller));
    World::ok(&w.consent(LIENOR, &s, &lienor));
    let r = w.consent(BANKER, &s, &bank);
    World::ok(&r);
    let institution_consent_cost = r.eu_used;
    let r = w.transfer(REGISTRAR, &from, &tt);
    World::ok(&r);
    assert_eq!(w.prop(&id).current.len(), 32);
    let transfer_cost = r.eu_used;
    assert_eq!(w.ownership(&id), 10_000);
    // A discharge with consent.
    let lien_id = w.interest_id(&id, 18);
    World::ok(&w.consent(LIENOR, &w.discharge_id(&lien_id, 50), &lienor));
    let r = w.discharge(REGISTRAR, &lien_id, 50);
    World::ok(&r);
    let discharge_cost = r.eu_used;
    // Court orders on a full property.
    let court = w.court;
    let buyer = w.account(BUYER);
    let r = w.order(JUDGE, &court, RESTRAIN, &id, &[0; 32], buyer, 0, None);
    World::ok(&r);
    let restrain_cost = r.eu_used;
    let other = w.freehold_of(&id, &w.account(OWNERS + 1));
    let r = w.order(
        JUDGE,
        &court,
        VEST,
        &id,
        &other,
        w.account(OUTSIDER),
        625,
        None,
    );
    World::ok(&r);
    let vest_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(LAND_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(parcel_cost <= 67_000, "registerParcel: {parcel_cost}");
    assert!(
        property_cost <= 597_000,
        "registerProperty, 16: {property_cost}"
    );
    assert!(consent_cost <= 39_000, "consent: {consent_cost}");
    assert!(
        institution_consent_cost <= 68_000,
        "consent, institution: {institution_consent_cost}"
    );
    assert!(
        mortgage_cost <= 157_000,
        "registerInterest, 16 owners: {mortgage_cost}"
    );
    assert!(
        transfer_cost <= 260_000,
        "transferInterest, 32: {transfer_cost}"
    );
    assert!(
        discharge_cost <= 107_000,
        "dischargeInterest: {discharge_cost}"
    );
    assert!(
        restrain_cost <= 111_000,
        "applyCourtOrder, restrain: {restrain_cost}"
    );
    assert!(vest_cost <= 142_000, "applyCourtOrder, vest: {vest_cost}");
}
