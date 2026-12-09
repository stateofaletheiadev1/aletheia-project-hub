//! Integration scenario S6, property transfer (ABS-014, ABS-020, ABS-022): the land registry
//! authority, registered in an `Abs014InstitutionalRegistry.arno`, registers a parcel and the
//! seller's freehold in an `Abs022LandRegistry.arno`; a bank's mortgage and a tax lien are
//! registered against it; seller and buyer sign the sale in an `Abs020Agreement.arno`; the lien
//! and the mortgage are discharged; the registrar records the transfer under the signed
//! agreement; the property's history holds every step. Every contract is compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4.
//!
//! ABS-015 is listed for S6 in the commissioning prompt, but ABS-022 reads its registrar,
//! consent and court roles from ABS-014 by design, so S6 does not exercise it.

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
use aletheia_core::Address;
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const REGISTRAR: usize = 4;
/// The bank's officer who consents for it.
const BANKER: usize = 5;
/// The tax office's officer who consents for it.
const TAX_OFFICER: usize = 6;
const SELLER: usize = 7;
const BUYER: usize = 8;
const ACCOUNTS: usize = 9;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const FULL: u16 = 10_000;

const ACCOUNT: u16 = 0;
const INSTITUTION: u16 = 1;
const FREEHOLD: u16 = 0;
const LIEN: u16 = 3;
const MORTGAGE: u16 = 4;
const CURRENT: u16 = 0;
const TRANSFERRED: u16 = 1;
const DISCHARGED: u16 = 2;
const REGISTRATION: u16 = 0;
const CONVEYANCE: u16 = 1;
const RELEASE: u16 = 2;
const EXECUTED: u16 = 2;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const LAND_SOURCE: &str =
    "contracts/standards/abs-022-land-property-registry/Abs022LandRegistry.arno";
const AGREEMENT_SOURCE: &str = "contracts/standards/abs-020-digital-agreement/Abs020Agreement.arno";

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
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

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

fn ok(r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

fn refused(package: &Package, at: Address, r: &Receipt, error: &str) {
    assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    assert!(r.events.is_empty());
}

/// An ABS-022 holder: an account, or an institution by its ABS-014 id.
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

/// An interest as `interestOf` returns it: (holder, kind, share, status).
fn interest(b: &[u8]) -> (Holder, u16, u16, u16) {
    // property, index, then the holder.
    let at = 32 + 4;
    let holder = Holder {
        kind: u16::from_le_bytes(b[at..at + 2].try_into().unwrap()),
        account: b[at + 2..at + 22].try_into().unwrap(),
        reference: b[at + 22..at + 54].try_into().unwrap(),
    };
    let at = at + 54;
    let kind = u16::from_le_bytes(b[at..at + 2].try_into().unwrap());
    let share = u16::from_le_bytes(b[at + 2..at + 4].try_into().unwrap());
    let status = u16::from_le_bytes(b[b.len() - 2..].try_into().unwrap());
    (holder, kind, share, status)
}

/// One history entry: (kind, interest, related, instrument, actor).
type Entry = (u16, [u8; 32], [u8; 32], [u8; 32], [u8; 20]);

fn history_page(b: &[u8]) -> Vec<Entry> {
    let n = usize::try_from(u32::from_le_bytes(b[..4].try_into().unwrap())).unwrap();
    let size = 2 + 32 + 32 + 32 + 20 + 8;
    assert_eq!(b.len(), 4 + n * size + 4);
    (0..n)
        .map(|k| {
            let e = &b[4 + k * size..];
            (
                u16::from_le_bytes(e[..2].try_into().unwrap()),
                e[2..34].try_into().unwrap(),
                e[34..66].try_into().unwrap(),
                e[66..98].try_into().unwrap(),
                e[98..118].try_into().unwrap(),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    registry: Address,
    land: Address,
    land_package: Package,
    agreements: Address,
    bank: [u8; 32],
    tax_office: [u8; 32],
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let mut registrars = Encoder::new();
    addresses_into(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let (agreements, _) =
        support::deploy(&mut net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let mut w = World {
        net,
        registry,
        land: registry,
        land_package: Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(LAND_SOURCE)).unwrap(),
        )
        .unwrap(),
        agreements,
        bank: [0; 32],
        tax_office: [0; 32],
        reference: 0,
    };
    let land_role = |name: &str| blake3_text(&format!("abs.role.land.{name}"));
    let authority = w.institution("LRA", &[(REGISTRAR, land_role("registrar"))]);
    w.bank = w.institution("BNK", &[(BANKER, land_role("consent"))]);
    w.tax_office = w.institution("TAX", &[(TAX_OFFICER, land_role("consent"))]);
    // The registry must name the courts whose orders it obeys; none issues one in S6.
    let court = w.institution("HCT", &[]);
    let mut args = Encoder::new();
    args.address(&w.registry.to_bytes())
        .hash(&authority)
        .count(1)
        .hash(&court);
    let (land, land_package) =
        support::deploy(&mut w.net, &support::source(LAND_SOURCE), args.finish()).unwrap();
    w.land = land;
    w.land_package = land_package;
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn holder(&self, i: usize) -> Holder {
        Holder::account(self.addr(i))
    }

    fn call(&mut self, from: usize, at: Address, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn land_call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let land = self.land;
        self.call(from, land, routine, args)
    }

    fn land_view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.land, routine, args)
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x56; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    /// An ABS-014 registration through its registrars, the three governors, at epoch 1.
    fn institution(&mut self, short: &str, reps: &[(usize, [u8; 32])]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[51; 32]);
        e.u8(1).count(reps.len() + 1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        for (who, role) in reps {
            e.address(&self.addr(*who)).hash(role).u64(0).nothing();
        }
        let params = e.finish();
        let reference = self.next_reference();
        let registry = self.registry;
        let mut a = Encoder::new();
        a.text("abs014.register")
            .u32(CHAIN_ID)
            .address(&registry.to_bytes())
            .u64(1)
            .hash(&hash_of(&params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        for who in [G1, G2] {
            ok(&self.call(who, registry, "approve", action.to_vec()));
        }
        ok(&self.call(G3, registry, "register", cat(&[&params, &reference])));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    // ---- ABS-022

    fn property_terms(
        &mut self,
        parcel: &[u8; 32],
        owners: &[(Holder, u16)],
    ) -> (Vec<u8>, [u8; 32]) {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference)
            .hash(parcel)
            .hash(&[21; 32])
            .text("https://land.example/descriptions/lot-17")
            .text("abs.property/v1");
        e.count(owners.len());
        for (h, share) in owners {
            h.put(&mut e);
            e.u16(*share);
        }
        cite(&mut e, 22);
        (e.finish(), reference)
    }

    fn property_id(&self, parcel: &[u8; 32], reference: &[u8; 32]) -> [u8; 32] {
        self.land_view("propertyIdOf", cat(&[parcel, reference]))
            .try_into()
            .unwrap()
    }

    fn interest_id(&self, property: &[u8; 32], n: u32) -> [u8; 32] {
        self.land_view("interestIdOf", cat(&[property, &n.to_le_bytes()]))
            .try_into()
            .unwrap()
    }

    fn interests(&self, property: &[u8; 32]) -> u32 {
        let p = self.land_view("propertyOf", property.to_vec());
        // parcel, reference, description, then the interest count.
        u32::from_le_bytes(p[96..100].try_into().unwrap())
    }

    fn interest(&self, id: &[u8; 32]) -> (Holder, u16, u16, u16) {
        interest(&self.land_view("interestOf", id.to_vec()))
    }

    fn charge_terms(&self, holder: Holder, kind: u16, instrument: u8) -> Vec<u8> {
        let mut e = Encoder::new();
        holder.put(&mut e);
        e.variant(kind).u64(next_block_ms(&self.net)).nothing();
        cite(&mut e, instrument);
        e.finish()
    }

    fn registration_id(&self, property: &[u8; 32], terms: &[u8]) -> [u8; 32] {
        self.land_view("registrationIdOf", cat(&[property, terms]))
            .try_into()
            .unwrap()
    }

    fn transfer_terms(&self, recipient: Holder, share: u16, agreement: &[u8; 32]) -> Vec<u8> {
        let mut e = Encoder::new();
        recipient.put(&mut e);
        e.u16(share)
            .hash(agreement)
            .text("https://land.example/agreements/lot-17")
            .text("abs.agreement/v1");
        e.finish()
    }

    fn transfer_id(&self, interest: &[u8; 32], terms: &[u8]) -> [u8; 32] {
        self.land_view("transferIdOf", cat(&[interest, terms]))
            .try_into()
            .unwrap()
    }

    fn discharge_id(&self, interest: &[u8; 32], instrument: u8) -> [u8; 32] {
        self.land_view("dischargeIdOf", cat(&[interest, &[instrument; 32]]))
            .try_into()
            .unwrap()
    }

    fn consent(&mut self, from: usize, subject: &[u8; 32], holder: &Holder) {
        let args = cat(&[subject, &holder.encode()]);
        ok(&self.land_call(from, "consent", args));
    }

    fn history(&self, property: &[u8; 32]) -> Vec<Entry> {
        history_page(&self.land_view("historyOf", cat(&[property, &1u32.to_le_bytes()])))
    }

    // ---- ABS-020

    /// Seller and buyer sign the sale; the agreement id.
    fn signed_sale(&mut self) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference)
            .hash(&[70; 32])
            .text("https://land.example/agreements/lot-17")
            .text("abs.agreement/v1");
        e.count(2);
        for (who, name) in [(SELLER, "seller"), (BUYER, "buyer")] {
            e.address(&self.addr(who))
                .hash(&blake3_text(&format!("abs.agreement.role.{name}")))
                .boolean(true);
        }
        e.u64(now + 7 * DAY_MS)
            .u64(now)
            .nothing()
            .variant(0)
            .nothing();
        let at = self.agreements;
        ok(&self.call(SELLER, at, "propose", e.finish()));
        let id: [u8; 32] = support::view(
            &self.net,
            at,
            "agreementIdOf",
            cat(&[&self.addr(SELLER), &reference]),
        )
        .try_into()
        .unwrap();
        for who in [SELLER, BUYER] {
            ok(&self.call(who, at, "sign", id.to_vec()));
        }
        id
    }
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s6_a_charged_property_is_cleared_and_transferred_under_the_signed_sale() {
    let mut w = world();
    let land = w.land;
    let (seller, buyer) = (w.holder(SELLER), w.holder(BUYER));
    let bank = Holder::institution(w.bank);
    let tax_office = Holder::institution(w.tax_office);

    // The registrar registers the parcel.
    let parcel = w.next_reference();
    ok(&w.land_call(
        REGISTRAR,
        "registerParcel",
        cat(&[&parcel, &reference_of(20)]),
    ));

    // Negative: ownership shares that do not add up to the whole.
    let (bad, _) = w.property_terms(&parcel, &[(seller, 6_000), (buyer, 3_999)]);
    let r = w.land_call(REGISTRAR, "registerProperty", bad);
    refused(&w.land_package, land, &r, "ShareSumInvalid");

    // The seller's freehold, the whole property.
    let (terms, reference) = w.property_terms(&parcel, &[(seller, FULL)]);
    ok(&w.land_call(REGISTRAR, "registerProperty", terms));
    let property = w.property_id(&parcel, &reference);
    let freehold = w.interest_id(&property, 1);
    assert_eq!(w.interest(&freehold), (seller, FREEHOLD, FULL, CURRENT));
    assert_eq!(
        w.land_view("ownershipOf", property.to_vec()),
        FULL.to_le_bytes()
    );

    // The bank's mortgage, with the owner's consent; a tax lien on its instrument alone.
    let mortgage_terms = w.charge_terms(bank, MORTGAGE, 30);
    let subject = w.registration_id(&property, &mortgage_terms);
    w.consent(SELLER, &subject, &seller);
    ok(&w.land_call(
        REGISTRAR,
        "registerInterest",
        cat(&[&property, &mortgage_terms]),
    ));
    let mortgage = w.interest_id(&property, 2);
    let lien_terms = w.charge_terms(tax_office, LIEN, 31);
    ok(&w.land_call(
        REGISTRAR,
        "registerInterest",
        cat(&[&property, &lien_terms]),
    ));
    let lien = w.interest_id(&property, 3);
    assert_eq!(w.interest(&mortgage), (bank, MORTGAGE, 0, CURRENT));
    assert_eq!(w.interest(&lien), (tax_office, LIEN, 0, CURRENT));

    // The sale: seller and buyer sign; the transfer will cite the agreement.
    let sale = w.signed_sale();
    assert_eq!(
        support::view(&w.net, w.agreements, "statusOf", sale.to_vec()),
        EXECUTED.to_le_bytes()
    );
    let conveyance = w.transfer_terms(buyer, FULL, &sale);
    let transfer = w.transfer_id(&freehold, &conveyance);
    w.consent(SELLER, &transfer, &seller);
    // The bank consents to the sale it is being paid out of; the tax office has not.
    w.consent(BANKER, &transfer, &bank);

    // Negative: a transfer while the lien is current.
    let r = w.land_call(
        REGISTRAR,
        "transferInterest",
        cat(&[&freehold, &conveyance]),
    );
    refused(&w.land_package, land, &r, "TransferBlocked");
    assert_eq!(w.interest(&freehold).3, CURRENT);

    // The lien is paid off and the mortgage redeemed: each holder consents to its discharge.
    let release = w.discharge_id(&lien, 32);
    w.consent(TAX_OFFICER, &release, &tax_office);
    ok(&w.land_call(
        REGISTRAR,
        "dischargeInterest",
        cat(&[&lien, &reference_of(32)]),
    ));
    let release = w.discharge_id(&mortgage, 33);
    w.consent(BANKER, &release, &bank);
    ok(&w.land_call(
        REGISTRAR,
        "dischargeInterest",
        cat(&[&mortgage, &reference_of(33)]),
    ));
    assert_eq!(w.interest(&lien).3, DISCHARGED);
    assert_eq!(w.interest(&mortgage).3, DISCHARGED);

    // Negative: the transfer recorded by anyone but the registry.
    for who in [SELLER, BUYER, BANKER, G1] {
        let r = w.land_call(who, "transferInterest", cat(&[&freehold, &conveyance]));
        refused(&w.land_package, land, &r, "RoleMissing");
    }

    // The registrar records the transfer under the signed sale.
    let r = w.land_call(
        REGISTRAR,
        "transferInterest",
        cat(&[&freehold, &conveyance]),
    );
    ok(&r);
    let moved = event_named(&r, "InterestTransferred");
    assert_eq!(moved.len(), 1);
    assert!(moved[0].windows(32).any(|s| s == sale));
    let n = w.interests(&property);
    let buyers = w.interest_id(&property, n);
    assert_eq!(w.interest(&buyers), (buyer, FREEHOLD, FULL, CURRENT));
    assert_eq!(w.interest(&freehold).3, TRANSFERRED);
    assert_eq!(
        w.land_view("ownershipOf", property.to_vec()),
        FULL.to_le_bytes()
    );
    // The conveyance is used once.
    let r = w.land_call(
        REGISTRAR,
        "transferInterest",
        cat(&[&freehold, &conveyance]),
    );
    refused(&w.land_package, land, &r, "InterestNotCurrent");

    // The history is complete, in order: the freehold, the mortgage, the lien, both releases,
    // the buyer's freehold and the conveyance under the sale.
    let history = w.history(&property);
    let kinds: Vec<(u16, [u8; 32])> = history.iter().map(|e| (e.0, e.1)).collect();
    assert_eq!(
        kinds,
        vec![
            (REGISTRATION, freehold),
            (REGISTRATION, mortgage),
            (REGISTRATION, lien),
            (RELEASE, lien),
            (RELEASE, mortgage),
            (REGISTRATION, buyers),
            (CONVEYANCE, freehold),
        ]
    );
    let last = history.last().unwrap();
    assert_eq!((last.2, last.3), (buyers, sale));
    assert!(history.iter().all(|e| e.4 == w.addr(REGISTRAR)));
}
