//! ABS-023 Business Registration, end to end: `Abs023BusinessRegistry.arno` with the business
//! registration authority and a licensing office in an `Abs014InstitutionalRegistry.arno` and
//! licences in an `Abs016GovernmentDocument.arno`, all compiled by the real compiler and driven
//! by signed transactions on a devnet running protocol version 4. Businesses, names and
//! licences are synthetic. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-023.md.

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
/// A second registrar, who also signs for some businesses.
const REGISTRAR_2: usize = 5;
/// Issues licences for the licensing office.
const LICENSOR: usize = 6;
const SIGNER_A: usize = 7;
const SIGNER_B: usize = 8;
const SIGNER_C: usize = 9;
const OUTSIDER: usize = 10;
/// Sixteen further accounts POOL .. POOL + 15.
const POOL: usize = 11;
const ACCOUNTS: usize = 27;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;

const ACTIVE: u16 = 0;
const HALTED: u16 = 1;
const IN_LIQUIDATION: u16 = 2;
const DISSOLVED: u16 = 3;

const REGISTERED_NAME: u16 = 0;
const LEGAL_FORM: u16 = 1;
const INCORPORATION: u16 = 2;
const OFFICERS: u16 = 3;

const REGISTRATION: u16 = 0;
const NAME_ALTERATION: u16 = 1;
const OFFICERS_ALTERATION: u16 = 4;
const SIGNER_ADDITION: u16 = 5;
const SIGNER_REMOVAL: u16 = 6;
const LICENCE_LINK: u16 = 7;
const LICENCE_UNLINK: u16 = 8;
const HALT: u16 = 9;
const DISSOLUTION: u16 = 12;

const CERTIFICATE: u16 = 0;
const LICENCE: u16 = 1;
const PERMIT: u16 = 2;

const BUSINESS_SOURCE: &str =
    "contracts/standards/abs-023-business-registration/Abs023BusinessRegistry.arno";
const DOCUMENT_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn registrar_role() -> [u8; 32] {
    blake3_text("abs.role.business.registrar")
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://companies.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

fn name_key(name: &str) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text("abs023.name").text(name);
    hash_of(&e.finish())
}

// ---------------------------------------------------------------- encodings

#[derive(Clone, Debug)]
struct BusinessTerms {
    reference: [u8; 32],
    name: String,
    legal_form: [u8; 32],
    incorporation: u8,
    officers: [u8; 32],
    signers: Vec<[u8; 20]>,
}

impl BusinessTerms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference)
            .text(&self.name)
            .hash(&self.legal_form);
        cite(&mut e, self.incorporation);
        e.hash(&self.officers).count(self.signers.len());
        for s in &self.signers {
            e.address(s);
        }
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct Amendment {
    field: u16,
    value: [u8; 32],
    name: String,
    instrument: u8,
}

impl Amendment {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.variant(self.field).hash(&self.value).text(&self.name);
        cite(&mut e, self.instrument);
        e.finish()
    }
    fn of(field: u16, value: [u8; 32], instrument: u8) -> Amendment {
        Amendment {
            field,
            value,
            name: String::new(),
            instrument,
        }
    }
    fn rename(name: &str, instrument: u8) -> Amendment {
        Amendment {
            field: REGISTERED_NAME,
            value: [0; 32],
            name: name.to_string(),
            instrument,
        }
    }
}

fn signer_terms(account: &[u8; 20], instrument: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(account);
    cite(&mut e, instrument);
    e.finish()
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
    fn text(&mut self) -> String {
        let n = usize::try_from(self.u32()).unwrap();
        String::from_utf8(self.take(n).to_vec()).unwrap()
    }
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Business {
    reference: [u8; 32],
    name: String,
    legal_form: [u8; 32],
    incorporation: [u8; 32],
    officers: [u8; 32],
    signers: Vec<[u8; 20]>,
    licences: Vec<[u8; 32]>,
    status: u16,
    revision: u32,
    history: u32,
}

fn business(b: &[u8]) -> Business {
    let mut r = Reader { b, at: 0 };
    let reference = r.hash();
    let name = r.text();
    let legal_form = r.hash();
    let incorporation = r.hash();
    let officers = r.hash();
    let n = r.u32();
    let signers = (0..n).map(|_| r.address()).collect();
    let n = r.u32();
    let licences = (0..n).map(|_| r.hash()).collect();
    let status = r.u16();
    let revision = r.u32();
    let history = r.u32();
    r.u64();
    r.u64();
    r.done();
    Business {
        reference,
        name,
        legal_form,
        incorporation,
        officers,
        signers,
        licences,
        status,
        revision,
        history,
    }
}

/// (status, in good standing, name, revision, signers, licences)
type Standing = (u16, bool, String, u32, u16, u16);

fn standing(b: &[u8]) -> Standing {
    let mut r = Reader { b, at: 0 };
    let s = (r.u16(), r.u8() == 1, r.text(), r.u32(), r.u16(), r.u16());
    r.done();
    s
}

/// (kind, detail, account, instrument, actor)
type Entry = (u16, [u8; 32], [u8; 20], [u8; 32], [u8; 20]);

fn history_page(b: &[u8]) -> (Vec<Entry>, u32) {
    let mut r = Reader { b, at: 0 };
    let n = r.u32();
    let items = (0..n)
        .map(|_| {
            let e = (r.u16(), r.hash(), r.address(), r.hash(), r.address());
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
    companies: Address,
    package: Package,
    registry: Address,
    documents: Address,
    /// The business registration authority: REGISTRAR and REGISTRAR_2.
    bra: [u8; 32],
    /// The licensing office in ABS-016: LICENSOR.
    office: [u8; 32],
    reference: u64,
}

fn business_args(registry: &[u8; 20], authority: &[u8; 32], documents: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(registry).hash(authority).address(documents);
    e.finish()
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| addr(&net, *i)).collect();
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
    let mut d = Encoder::new();
    d.count(3);
    for g in &governors {
        d.address(g);
    }
    d.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (documents, _) =
        support::deploy(&mut net, &support::source(DOCUMENT_SOURCE), d.finish()).unwrap();
    let mut w = World {
        net,
        companies: registry,
        package: Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(BUSINESS_SOURCE)).unwrap(),
        )
        .unwrap(),
        registry,
        documents,
        bra: [0; 32],
        office: [0; 32],
        reference: 0,
    };
    w.bra = w.institution(
        "BRA",
        &[[61; 32]],
        &[
            (REGISTRAR, registrar_role()),
            (REGISTRAR_2, registrar_role()),
        ],
    );
    w.office = w.institution(
        "LIC",
        &[[62; 32]],
        &[(LICENSOR, blake3_text("abs.role.document.issuer"))],
    );
    let args = business_args(&w.registry.to_bytes(), &w.bra, &w.documents.to_bytes());
    let (companies, package) =
        support::deploy(&mut w.net, &support::source(BUSINESS_SOURCE), args).unwrap();
    w.companies = companies;
    w.package = package;
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.companies;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.companies, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.companies, routine, args);
        support::error_name(&self.package, Some(&self.companies), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.companies), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x5C; 32];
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

    /// Issues a document in ABS-016 through LICENSOR; returns its id.
    fn issue(&mut self, kind: u16, from: u64, to: Option<u64>) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&self.office)
            .hash(&reference)
            .variant(kind)
            .hash(&blake3_text("abs.doc.trading-licence"))
            .hash(&blake3_text(&format!("licence {}", self.reference)))
            .nothing()
            .u64(from);
        match to {
            Some(t) => e.some().u64(t),
            None => e.nothing(),
        };
        e.hash(&[63; 32])
            .text("https://schema.example/licence")
            .text("abs.schema/v1");
        let documents = self.documents;
        World::ok(&support::call(
            &mut self.net,
            LICENSOR,
            documents,
            "issueDocument",
            e.finish(),
        ));
        let mut k = Encoder::new();
        k.text("abs016.document")
            .u32(CHAIN_ID)
            .address(&self.documents.to_bytes())
            .hash(&self.office)
            .hash(&reference);
        hash_of(&k.finish())
    }

    fn licence(&mut self) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        self.issue(LICENCE, now, Some(now + 365 * DAY_MS))
    }

    fn business_id(&self, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs023.business")
            .u32(CHAIN_ID)
            .address(&self.companies.to_bytes())
            .hash(reference);
        hash_of(&e.finish())
    }

    fn subject(&self, tag: &str, target: &[u8; 32], detail: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(tag)
            .u32(CHAIN_ID)
            .address(&self.companies.to_bytes())
            .hash(target)
            .hash(detail);
        hash_of(&e.finish())
    }

    fn amendment_id(&self, business: &[u8; 32], a: &Amendment) -> [u8; 32] {
        self.subject("abs023.amendment", business, &hash_of(&a.encode()))
    }

    fn signer_change_id(&self, business: &[u8; 32], terms: &[u8], adding: bool) -> [u8; 32] {
        let tag = if adding {
            "abs023.signer.add"
        } else {
            "abs023.signer.remove"
        };
        self.subject(tag, business, &hash_of(terms))
    }

    fn terms(&mut self, name: &str) -> BusinessTerms {
        BusinessTerms {
            reference: self.next_reference(),
            name: name.to_string(),
            legal_form: blake3_text("abs.form.private-limited"),
            incorporation: 70,
            officers: [71; 32],
            signers: vec![self.addr(SIGNER_A), self.addr(SIGNER_B)],
        }
    }

    fn register(&mut self, t: &BusinessTerms) -> [u8; 32] {
        World::ok(&self.call(REGISTRAR, "registerBusiness", t.encode()));
        self.business_id(&t.reference)
    }

    /// A business signed for by SIGNER_A and SIGNER_B.
    fn business(&mut self, name: &str) -> [u8; 32] {
        let t = self.terms(name);
        self.register(&t)
    }

    fn get(&self, id: &[u8; 32]) -> Business {
        business(&self.view("businessOf", id.to_vec()))
    }

    fn standing(&self, id: &[u8; 32]) -> Standing {
        standing(&self.view("verify", id.to_vec()))
    }

    fn file(&mut self, who: usize, business: &[u8; 32], change: &[u8; 32]) -> Receipt {
        self.call(who, "fileChange", cat(&[business, change]))
    }

    fn amend(&mut self, who: usize, business: &[u8; 32], a: &Amendment) -> Receipt {
        self.call(who, "amend", cat(&[business, &a.encode()]))
    }

    /// Files the amendment through SIGNER_A, then records it through REGISTRAR.
    fn amended(&mut self, business: &[u8; 32], a: &Amendment) -> Receipt {
        let change = self.amendment_id(business, a);
        World::ok(&self.file(SIGNER_A, business, &change));
        self.amend(REGISTRAR, business, a)
    }

    fn signer_change(
        &mut self,
        who: usize,
        business: &[u8; 32],
        account: usize,
        instrument: u8,
        adding: bool,
    ) -> Receipt {
        let terms = signer_terms(&self.addr(account), instrument);
        let routine = if adding { "addSigner" } else { "removeSigner" };
        self.call(who, routine, cat(&[business, &terms]))
    }

    /// Files a signer change through `filer`, then records it through REGISTRAR.
    fn signer_filed(
        &mut self,
        filer: usize,
        business: &[u8; 32],
        account: usize,
        instrument: u8,
        adding: bool,
    ) -> Receipt {
        let terms = signer_terms(&self.addr(account), instrument);
        let change = self.signer_change_id(business, &terms, adding);
        World::ok(&self.file(filer, business, &change));
        self.signer_change(REGISTRAR, business, account, instrument, adding)
    }

    fn link(&mut self, who: usize, business: &[u8; 32], licence: &[u8; 32]) -> Receipt {
        self.call(who, "linkLicence", cat(&[business, licence]))
    }

    fn status(&mut self, who: usize, routine: &str, business: &[u8; 32], basis: u8) -> Receipt {
        self.call(who, routine, cat(&[business, &reference_of(basis)]))
    }

    fn is_signer(&self, business: &[u8; 32], account: usize) -> bool {
        self.view("isSigner", cat(&[business, &self.addr(account)])) == vec![1]
    }

    fn name_holder(&self, name: &str) -> [u8; 32] {
        self.view("nameHolder", Encoder::new().text(name).finish())
            .try_into()
            .unwrap()
    }

    fn history(&self, business: &[u8; 32], cursor: u32) -> (Vec<Entry>, u32) {
        history_page(&self.view("historyOf", cat(&[business, &cursor.to_le_bytes()])))
    }
}

type TermsEdit = Box<dyn Fn(&mut BusinessTerms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 23, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(23)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 23, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("registrarRole", Vec::new()), registrar_role());
    assert_eq!(w.view("registryAuthority", Vec::new()), w.bra);
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    assert_eq!(
        w.view("documentRegister", Vec::new()),
        w.documents.to_bytes()
    );
    let r = [5; 32];
    assert_eq!(
        w.view("businessIdOf", r.to_vec()),
        w.business_id(&r).to_vec()
    );
    let a = Amendment::rename("Harbour Works Limited", 9);
    assert_eq!(
        w.view("amendmentIdOf", cat(&[&r, &a.encode()])),
        w.amendment_id(&r, &a).to_vec()
    );
    let terms = signer_terms(&w.addr(SIGNER_C), 9);
    for adding in [true, false] {
        assert_eq!(
            w.view("signerChangeIdOf", cat(&[&r, &terms, &[u8::from(adding)]])),
            w.signer_change_id(&r, &terms, adding).to_vec()
        );
    }
    assert_ne!(
        w.signer_change_id(&r, &terms, true),
        w.signer_change_id(&r, &terms, false)
    );
    for routine in ["businessOf", "verify", "filingOf"] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    assert_eq!(
        w.view_error("isSigner", cat(&[&[1; 32], &w.addr(SIGNER_A)])),
        "NotFound"
    );
    assert_eq!(w.name_holder("Harbour Works Limited"), [0; 32]);
    let (registry, documents, bra) = (w.registry.to_bytes(), w.documents.to_bytes(), w.bra);
    for (args, wanted) in [
        (business_args(&[0; 20], &bra, &documents), "ZeroAddress"),
        (business_args(&registry, &bra, &[0; 20]), "ZeroAddress"),
        (
            business_args(&registry, &[0; 32], &documents),
            "InvalidInput",
        ),
    ] {
        let r = support::deploy(&mut w.net, &support::source(BUSINESS_SOURCE), args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_registrars_register_businesses_under_unique_names() {
    let mut w = world();
    let good = w.terms("Harbour Works Limited");
    let registrar = w.addr(REGISTRAR);
    let a = w.addr(SIGNER_A);
    let me = w.companies.to_bytes();
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.name.clear()), "InvalidInput"),
        (Box::new(|t| t.legal_form = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.incorporation = 0), "InvalidInput"),
        (Box::new(|t| t.officers = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.signers.clear()), "InvalidInput"),
        (Box::new(|t| t.signers[1] = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.signers[1] = me), "InvalidInput"),
        (Box::new(move |t| t.signers[1] = a), "AlreadyExists"),
        (
            Box::new(move |t| t.signers[1] = registrar),
            "RegistrarInvolved",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.call(REGISTRAR, "registerBusiness", t.encode());
        w.refused(&r, wanted);
    }
    for who in [OUTSIDER, SIGNER_A, LICENSOR] {
        let r = w.call(who, "registerBusiness", good.encode());
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(REGISTRAR, "registerBusiness", good.encode());
    World::ok(&r);
    let id = w.business_id(&good.reference);
    let registered = event_named(&r, "BusinessRegistered");
    assert_eq!(&registered[0][10..42], &id);
    assert_eq!(&registered[0][70..102], &name_key("Harbour Works Limited"));
    assert_eq!(&registered[0][134..166], &[70; 32]);
    assert_eq!(registered[0][198], 2);
    let b = w.get(&id);
    assert_eq!(
        (b.reference, b.name.as_str(), b.legal_form),
        (
            good.reference,
            "Harbour Works Limited",
            blake3_text("abs.form.private-limited")
        )
    );
    assert_eq!((b.incorporation, b.officers), ([70; 32], [71; 32]));
    assert_eq!(b.signers, vec![w.addr(SIGNER_A), w.addr(SIGNER_B)]);
    assert!(b.licences.is_empty());
    assert_eq!((b.status, b.revision, b.history), (ACTIVE, 0, 1));
    assert_eq!(
        w.standing(&id),
        (ACTIVE, true, "Harbour Works Limited".to_string(), 0, 2, 0)
    );
    assert_eq!(w.name_holder("Harbour Works Limited"), id);
    assert!(w.is_signer(&id, SIGNER_A));
    assert!(!w.is_signer(&id, SIGNER_C));
    let r = w.call(REGISTRAR, "registerBusiness", good.encode());
    w.refused(&r, "AlreadyExists");
    let mut same_name = good.clone();
    same_name.reference = [9; 32];
    let r = w.call(REGISTRAR, "registerBusiness", same_name.encode());
    w.refused(&r, "NameTaken");
    // Names are matched exactly; the authority normalises them before registration.
    same_name.name = "HARBOUR WORKS LIMITED".to_string();
    World::ok(&w.call(REGISTRAR_2, "registerBusiness", same_name.encode()));
}

#[test]
fn c03_signers_file_amendments_and_registrars_record_them() {
    let mut w = world();
    let id = w.business("Harbour Works Limited");
    let other = w.business("Quay Traders Limited");
    let officers = Amendment::of(OFFICERS, [72; 32], 30);
    let change = w.amendment_id(&id, &officers);
    // Filing: only a current signer, once.
    let r = w.file(OUTSIDER, &id, &change);
    w.refused(&r, "NotASigner");
    let r = w.file(SIGNER_A, &id, &[0; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.amend(REGISTRAR, &id, &officers);
    w.refused(&r, "ChangeNotFiled");
    let r = w.file(SIGNER_A, &id, &change);
    World::ok(&r);
    let filed = event_named(&r, "ChangeFiled");
    assert_eq!((&filed[0][70..102], filed[0][102]), (&change[..], 1));
    let r = w.file(SIGNER_B, &id, &change);
    w.refused(&r, "AlreadyExists");
    let f = w.view("filingOf", change.to_vec());
    assert_eq!(&f[..32], &id);
    assert_eq!(&f[32..52], &w.addr(SIGNER_A));
    // A filing is withdrawn only through its own business.
    let r = w.call(SIGNER_A, "withdrawFiling", cat(&[&other, &change]));
    w.refused(&r, "NotFound");
    let r = w.call(OUTSIDER, "withdrawFiling", cat(&[&id, &change]));
    w.refused(&r, "NotASigner");
    let r = w.call(SIGNER_B, "withdrawFiling", cat(&[&id, &change]));
    World::ok(&r);
    assert_eq!(event_named(&r, "ChangeFiled")[0][102], 0);
    let r = w.call(SIGNER_B, "withdrawFiling", cat(&[&id, &change]));
    w.refused(&r, "NotFound");
    let r = w.amend(REGISTRAR, &id, &officers);
    w.refused(&r, "ChangeNotFiled");
    // A filing for another business does not count.
    let elsewhere = w.amendment_id(&other, &officers);
    World::ok(&w.file(SIGNER_A, &other, &elsewhere));
    let r = w.amend(REGISTRAR, &id, &officers);
    w.refused(&r, "ChangeNotFiled");
    // Recorded once, by a registrar.
    World::ok(&w.file(SIGNER_A, &id, &change));
    let r = w.amend(OUTSIDER, &id, &officers);
    w.refused(&r, "RoleMissing");
    let r = w.amend(REGISTRAR, &id, &officers);
    World::ok(&r);
    let amended = event_named(&r, "BusinessAmended");
    assert_eq!(&amended[0][70..72], &OFFICERS.to_le_bytes());
    assert_eq!(&amended[0][72..104], &[72; 32]);
    assert_eq!(&amended[0][104..136], &[30; 32]);
    assert_eq!(&amended[0][136..140], &1u32.to_le_bytes());
    assert_eq!(w.get(&id).officers, [72; 32]);
    // The filing is used up.
    assert_eq!(w.view_error("filingOf", change.to_vec()), "NotFound");
    // Malformed amendments.
    let mut bad = vec![
        Amendment::of(OFFICERS, [72; 32], 31),
        Amendment::of(LEGAL_FORM, [0; 32], 31),
        Amendment::of(INCORPORATION, [73; 32], 0),
        Amendment::rename("", 31),
        Amendment::rename("Harbour Works Limited", 31),
    ];
    let mut named = Amendment::of(LEGAL_FORM, [74; 32], 31);
    named.name = "Harbour Works".to_string();
    bad.push(named);
    let mut valued = Amendment::rename("Harbour Works", 31);
    valued.value = [75; 32];
    bad.push(valued);
    for a in &bad {
        let r = w.amended(&id, a);
        w.refused(&r, "InvalidInput");
    }
    let r = w.amended(&id, &Amendment::rename("Quay Traders Limited", 32));
    w.refused(&r, "NameTaken");
    // A new name frees the old one.
    let r = w.amended(&id, &Amendment::rename("Harbour Works Group Limited", 33));
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "BusinessAmended")[0][72..104],
        &name_key("Harbour Works Group Limited")
    );
    assert_eq!(w.name_holder("Harbour Works Limited"), [0; 32]);
    assert_eq!(w.name_holder("Harbour Works Group Limited"), id);
    World::ok(&w.amended(&id, &Amendment::of(LEGAL_FORM, [76; 32], 34)));
    World::ok(&w.amended(&id, &Amendment::of(INCORPORATION, [77; 32], 35)));
    let b = w.get(&id);
    assert_eq!(
        (b.name.as_str(), b.legal_form, b.incorporation, b.revision),
        ("Harbour Works Group Limited", [76; 32], [77; 32], 4)
    );
    // A filing lapses if its filer stops being a signer before it is recorded.
    let late = Amendment::of(OFFICERS, [78; 32], 36);
    let late_id = w.amendment_id(&id, &late);
    World::ok(&w.file(SIGNER_B, &id, &late_id));
    World::ok(&w.signer_filed(SIGNER_A, &id, SIGNER_B, 37, false));
    let r = w.amend(REGISTRAR, &id, &late);
    w.refused(&r, "ChangeNotFiled");
}

#[test]
fn c04_signers_are_added_and_removed_on_filing_and_registrars_never_sign_for_what_they_record() {
    let mut w = world();
    let id = w.business("Harbour Works Limited");
    let r = w.signer_change(REGISTRAR, &id, SIGNER_C, 40, true);
    w.refused(&r, "ChangeNotFiled");
    let r = w.signer_filed(SIGNER_B, &id, SIGNER_C, 40, true);
    World::ok(&r);
    let added = event_named(&r, "SignerAdded");
    assert_eq!(&added[0][70..90], &w.addr(SIGNER_C));
    assert_eq!(&added[0][90..122], &[40; 32]);
    assert!(w.is_signer(&id, SIGNER_C));
    for (account, wanted) in [
        (SIGNER_C, "AlreadyExists"),
        (REGISTRAR, "RegistrarInvolved"),
    ] {
        let r = w.signer_filed(SIGNER_A, &id, account, 41, true);
        w.refused(&r, wanted);
    }
    let r = w.signer_filed(SIGNER_A, &id, OUTSIDER, 42, false);
    w.refused(&r, "NotASigner");
    // A signer may file its own removal.
    let r = w.signer_filed(SIGNER_C, &id, SIGNER_C, 43, false);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "SignerRemoved")[0][70..90],
        &w.addr(SIGNER_C)
    );
    assert!(!w.is_signer(&id, SIGNER_C));
    World::ok(&w.signer_filed(SIGNER_A, &id, SIGNER_B, 44, false));
    let r = w.signer_filed(SIGNER_A, &id, SIGNER_A, 45, false);
    w.refused(&r, "LastSigner");
    // At most sixteen signers.
    for k in 0..15 {
        World::ok(&w.signer_filed(SIGNER_A, &id, POOL + k, 50 + u8::try_from(k).unwrap(), true));
    }
    assert_eq!(w.get(&id).signers.len(), 16);
    let r = w.signer_filed(SIGNER_A, &id, SIGNER_B, 46, true);
    w.refused(&r, "LimitExceeded");
    // A registrar who signs for a business records nothing for it.
    let mut t = w.terms("Quay Traders Limited");
    t.signers.push(w.addr(REGISTRAR_2));
    let quay = w.register(&t);
    let officers = Amendment::of(OFFICERS, [72; 32], 47);
    let change = w.amendment_id(&quay, &officers);
    World::ok(&w.file(REGISTRAR_2, &quay, &change));
    let r = w.amend(REGISTRAR_2, &quay, &officers);
    w.refused(&r, "RegistrarInvolved");
    for routine in ["suspend", "liquidate", "dissolve"] {
        let r = w.status(REGISTRAR_2, routine, &quay, 48);
        w.refused(&r, "RegistrarInvolved");
    }
    let licence = w.licence();
    let r = w.link(REGISTRAR_2, &quay, &licence);
    w.refused(&r, "RegistrarInvolved");
    World::ok(&w.amend(REGISTRAR, &quay, &officers));
}

#[test]
fn c05_registrars_link_only_licences_and_permits_in_force() {
    let mut w = world();
    let id = w.business("Harbour Works Limited");
    let licence = w.licence();
    let r = w.link(OUTSIDER, &id, &licence);
    w.refused(&r, "RoleMissing");
    let r = w.link(REGISTRAR, &id, &[0; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.link(REGISTRAR, &id, &licence);
    World::ok(&r);
    let linked = event_named(&r, "LicenceLinked");
    assert_eq!(&linked[0][70..102], &licence);
    assert_eq!(&linked[0][102..134], &w.office);
    assert_eq!(w.get(&id).licences, vec![licence]);
    let r = w.link(REGISTRAR, &id, &licence);
    w.refused(&r, "AlreadyExists");
    let now = next_block_ms(&w.net);
    let permit = w.issue(PERMIT, now, None);
    World::ok(&w.link(REGISTRAR_2, &id, &permit));
    // Not a licence or permit, not issued, not yet in force, expired, suspended.
    let certificate = w.issue(CERTIFICATE, now, None);
    let future = w.issue(LICENCE, now + 10 * DAY_MS, None);
    let short = w.issue(LICENCE, now, Some(now + 2 * DAY_MS));
    let suspended = w.licence();
    let documents = w.documents;
    World::ok(&support::call(
        &mut w.net,
        LICENSOR,
        documents,
        "suspend",
        cat(&[&suspended, &1u16.to_le_bytes()]),
    ));
    w.wait_until(now + 2 * DAY_MS);
    for bad in [certificate, [9; 32], future, short, suspended] {
        let r = w.link(REGISTRAR, &id, &bad);
        w.refused(&r, "LicenceInvalid");
    }
    // Unlinking, with an instrument.
    let unlink = |w: &mut World, who: usize, l: &[u8; 32], n: u8| {
        w.call(who, "unlinkLicence", cat(&[&id, l, &reference_of(n)]))
    };
    let r = unlink(&mut w, OUTSIDER, &licence, 60);
    w.refused(&r, "RoleMissing");
    let r = w.call(
        REGISTRAR,
        "unlinkLicence",
        cat(&[&id, &licence, &[0; 32], &reference_of(60)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let r = unlink(&mut w, REGISTRAR, &licence, 60);
    World::ok(&r);
    let unlinked = event_named(&r, "LicenceUnlinked");
    assert_eq!(&unlinked[0][70..102], &licence);
    assert_eq!(&unlinked[0][102..134], &[60; 32]);
    let r = unlink(&mut w, REGISTRAR, &licence, 60);
    w.refused(&r, "NotFound");
    assert_eq!(w.get(&id).licences, vec![permit]);
    // Only an active business gains licences.
    World::ok(&w.status(REGISTRAR, "suspend", &id, 61));
    let fresh = w.licence();
    let r = w.link(REGISTRAR, &id, &fresh);
    w.refused(&r, "InvalidState");
    World::ok(&unlink(&mut w, REGISTRAR, &permit, 62));
}

#[test]
fn c06_the_authority_suspends_reinstates_liquidates_and_dissolves() {
    let mut w = world();
    let id = w.business("Harbour Works Limited");
    let r = w.status(OUTSIDER, "suspend", &id, 70);
    w.refused(&r, "RoleMissing");
    let r = w.status(REGISTRAR, "suspend", &id, 0);
    w.refused(&r, "InvalidInput");
    let r = w.status(REGISTRAR, "reinstate", &id, 70);
    w.refused(&r, "InvalidState");
    let r = w.status(REGISTRAR, "suspend", &id, 70);
    World::ok(&r);
    let changed = event_named(&r, "StatusChanged");
    assert_eq!(&changed[0][70..72], &ACTIVE.to_le_bytes());
    assert_eq!(&changed[0][72..74], &HALTED.to_le_bytes());
    assert_eq!(&changed[0][74..106], &[70; 32]);
    let s = w.standing(&id);
    assert_eq!((s.0, s.1), (HALTED, false));
    let r = w.status(REGISTRAR, "suspend", &id, 71);
    w.refused(&r, "InvalidState");
    // A halted business still amends and changes signers.
    World::ok(&w.amended(&id, &Amendment::of(OFFICERS, [72; 32], 72)));
    World::ok(&w.status(REGISTRAR_2, "reinstate", &id, 73));
    assert_eq!(w.standing(&id).0, ACTIVE);
    World::ok(&w.status(REGISTRAR, "suspend", &id, 74));
    World::ok(&w.status(REGISTRAR, "liquidate", &id, 75));
    assert_eq!(w.standing(&id).0, IN_LIQUIDATION);
    for wrong in ["suspend", "reinstate", "liquidate"] {
        let r = w.status(REGISTRAR, wrong, &id, 76);
        w.refused(&r, "InvalidState");
    }
    // A liquidator is appointed by amendment and signer change.
    World::ok(&w.signer_filed(SIGNER_A, &id, SIGNER_C, 77, true));
    let r = w.status(REGISTRAR, "dissolve", &id, 78);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "StatusChanged")[0][72..74],
        &DISSOLVED.to_le_bytes()
    );
    assert_eq!(w.standing(&id).0, DISSOLVED);
    assert_eq!(w.name_holder("Harbour Works Limited"), [0; 32]);
    // Dissolution is final.
    let officers = Amendment::of(OFFICERS, [79; 32], 79);
    let change = w.amendment_id(&id, &officers);
    let r = w.file(SIGNER_A, &id, &change);
    w.refused(&r, "BusinessDissolved");
    let r = w.amend(REGISTRAR, &id, &officers);
    w.refused(&r, "BusinessDissolved");
    let r = w.signer_change(REGISTRAR, &id, SIGNER_B, 80, false);
    w.refused(&r, "BusinessDissolved");
    for routine in ["suspend", "reinstate", "liquidate", "dissolve"] {
        let r = w.status(REGISTRAR, routine, &id, 81);
        w.refused(&r, "BusinessDissolved");
    }
    // Its name is free for a new business; an active business is dissolved directly.
    let again = w.business("Harbour Works Limited");
    assert_eq!(w.name_holder("Harbour Works Limited"), again);
    World::ok(&w.status(REGISTRAR, "dissolve", &again, 82));
    let (entries, _) = w.history(&id, 1);
    let kinds: Vec<u16> = entries.iter().map(|e| e.0).collect();
    assert_eq!(
        kinds,
        vec![
            REGISTRATION,
            HALT,
            OFFICERS_ALTERATION,
            10,
            HALT,
            11,
            SIGNER_ADDITION,
            DISSOLUTION
        ]
    );
}

#[test]
fn c07_history_is_complete_and_paged() {
    let mut w = world();
    let id = w.business("Harbour Works Limited");
    let licence = w.licence();
    World::ok(&w.link(REGISTRAR, &id, &licence));
    for n in 0..16u8 {
        World::ok(&w.amended(&id, &Amendment::of(OFFICERS, [100 + n; 32], 100 + n)));
    }
    World::ok(&w.amended(&id, &Amendment::rename("Harbour Works Group", 120)));
    World::ok(&w.signer_filed(SIGNER_A, &id, SIGNER_C, 121, true));
    World::ok(&w.signer_filed(SIGNER_A, &id, SIGNER_C, 122, false));
    World::ok(&w.call(
        REGISTRAR,
        "unlinkLicence",
        cat(&[&id, &licence, &reference_of(123)]),
    ));
    let b = w.get(&id);
    assert_eq!((b.history, b.revision), (22, 17));
    let (first, next) = w.history(&id, 1);
    assert_eq!((first.len(), next), (16, 17));
    assert_eq!(first[0].0, REGISTRATION);
    assert_eq!(first[0].1, name_key("Harbour Works Limited"));
    assert_eq!(first[0].4, w.addr(REGISTRAR));
    assert_eq!((first[1].0, first[1].1), (LICENCE_LINK, licence));
    assert_eq!(
        (first[2].0, first[2].1, first[2].3),
        (OFFICERS_ALTERATION, [100; 32], [100; 32])
    );
    let (second, next) = w.history(&id, 17);
    assert_eq!((second.len(), next), (6, 0));
    assert_eq!(
        (second[2].0, second[2].1),
        (NAME_ALTERATION, name_key("Harbour Works Group"))
    );
    assert_eq!(
        (second[3].0, second[3].2),
        (SIGNER_ADDITION, w.addr(SIGNER_C))
    );
    assert_eq!(
        (second[4].0, second[4].2),
        (SIGNER_REMOVAL, w.addr(SIGNER_C))
    );
    assert_eq!(
        (second[5].0, second[5].1, second[5].3),
        (LICENCE_UNLINK, licence, [123; 32])
    );
    assert_eq!(
        w.view_error("historyOf", cat(&[&id, &0u32.to_le_bytes()])),
        "InvalidInput"
    );
    let (empty, next) = w.history(&id, 23);
    assert_eq!((empty.len(), next), (0, 0));
}

#[test]
fn c08_random_filings_and_status_changes_match_the_model() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(23_023),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Each step: an action (0 add, 1 remove, 2 suspend, 3 reinstate, 4 liquidate, 5 dissolve,
    // 6 amend), the filer and the account, both from five people.
    let step = (0u8..7, 0usize..5, 0usize..5);
    runner
        .run(&proptest::collection::vec(step, 1..12), |steps| {
            let mut w = world();
            let people = [SIGNER_A, SIGNER_B, SIGNER_C, OUTSIDER, POOL];
            let id = w.business("Harbour Works Limited");
            let mut signers = vec![SIGNER_A, SIGNER_B];
            let mut status = ACTIVE;
            let mut revision = 0u32;
            let mut serial = 0u8;
            for (action, filer, account) in &steps {
                serial += 1;
                let (filer, account) = (people[*filer], people[*account]);
                let dissolved = status == DISSOLVED;
                match action {
                    0 | 1 => {
                        let adding = *action == 0;
                        let terms = signer_terms(&w.addr(account), serial);
                        let change = w.signer_change_id(&id, &terms, adding);
                        let r = w.file(filer, &id, &change);
                        if dissolved {
                            w.refused(&r, "BusinessDissolved");
                            continue;
                        }
                        if !signers.contains(&filer) {
                            w.refused(&r, "NotASigner");
                            continue;
                        }
                        World::ok(&r);
                        let r = w.signer_change(REGISTRAR, &id, account, serial, adding);
                        let present = signers.contains(&account);
                        if adding && present {
                            w.refused(&r, "AlreadyExists");
                        } else if !adding && !present {
                            w.refused(&r, "NotASigner");
                        } else if !adding && signers.len() == 1 {
                            w.refused(&r, "LastSigner");
                        } else {
                            World::ok(&r);
                            if adding {
                                signers.push(account);
                            } else {
                                signers.retain(|s| *s != account);
                            }
                        }
                    }
                    6 => {
                        let a = Amendment::of(OFFICERS, [serial; 32], serial);
                        let change = w.amendment_id(&id, &a);
                        let r = w.file(filer, &id, &change);
                        if dissolved {
                            w.refused(&r, "BusinessDissolved");
                        } else if !signers.contains(&filer) {
                            w.refused(&r, "NotASigner");
                        } else {
                            World::ok(&r);
                            World::ok(&w.amend(REGISTRAR, &id, &a));
                            revision += 1;
                        }
                    }
                    _ => {
                        let (routine, from, next): (&str, &[u16], u16) = match action {
                            2 => ("suspend", &[ACTIVE], HALTED),
                            3 => ("reinstate", &[HALTED], ACTIVE),
                            4 => ("liquidate", &[ACTIVE, HALTED], IN_LIQUIDATION),
                            _ => ("dissolve", &[ACTIVE, HALTED, IN_LIQUIDATION], DISSOLVED),
                        };
                        let r = w.status(REGISTRAR, routine, &id, serial);
                        if dissolved {
                            w.refused(&r, "BusinessDissolved");
                        } else if from.contains(&status) {
                            World::ok(&r);
                            status = next;
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                }
                let s = w.standing(&id);
                prop_assert_eq!(s.0, status);
                prop_assert_eq!(s.1, status == ACTIVE);
                prop_assert_eq!(s.3, revision);
                let mut held: Vec<[u8; 20]> = w.get(&id).signers;
                let mut wanted: Vec<[u8; 20]> = signers.iter().map(|s| w.addr(*s)).collect();
                held.sort_unstable();
                wanted.sort_unstable();
                prop_assert_eq!(held, wanted);
                let holder = w.name_holder("Harbour Works Limited");
                prop_assert_eq!(holder == id, status != DISSOLVED);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut t = w.terms("Harbour Works Limited");
    t.name = "H".repeat(160);
    t.signers = (0..16).map(|k| w.addr(POOL + k)).collect();
    let r = w.call(REGISTRAR, "registerBusiness", t.encode());
    World::ok(&r);
    let register_cost = r.eu_used;
    let id = w.business_id(&t.reference);
    // The last signer files; a rename with the longest name.
    let a = Amendment::rename(&"K".repeat(160), 30);
    let change = w.amendment_id(&id, &a);
    let r = w.file(POOL + 15, &id, &change);
    World::ok(&r);
    let file_cost = r.eu_used;
    let r = w.amend(REGISTRAR, &id, &a);
    World::ok(&r);
    let amend_cost = r.eu_used;
    // Removing the last of sixteen signers, then adding one back.
    let terms = signer_terms(&w.addr(POOL + 15), 31);
    let change = w.signer_change_id(&id, &terms, false);
    World::ok(&w.file(POOL + 14, &id, &change));
    let r = w.signer_change(REGISTRAR, &id, POOL + 15, 31, false);
    World::ok(&r);
    let remove_cost = r.eu_used;
    let terms = signer_terms(&w.addr(SIGNER_A), 32);
    let change = w.signer_change_id(&id, &terms, true);
    World::ok(&w.file(POOL + 14, &id, &change));
    let r = w.signer_change(REGISTRAR, &id, SIGNER_A, 32, true);
    World::ok(&r);
    let add_cost = r.eu_used;
    // The 32nd licence, read from ABS-016.
    for _ in 0..31 {
        let l = w.licence();
        World::ok(&w.link(REGISTRAR, &id, &l));
    }
    let last = w.licence();
    let r = w.link(REGISTRAR, &id, &last);
    World::ok(&r);
    let link_cost = r.eu_used;
    let extra = w.licence();
    let r = w.link(REGISTRAR, &id, &extra);
    w.refused(&r, "LimitExceeded");
    let first = w.get(&id).licences[0];
    let r = w.call(
        REGISTRAR,
        "unlinkLicence",
        cat(&[&id, &first, &reference_of(33)]),
    );
    World::ok(&r);
    let unlink_cost = r.eu_used;
    let r = w.status(REGISTRAR, "suspend", &id, 34);
    World::ok(&r);
    let suspend_cost = r.eu_used;
    let r = w.status(REGISTRAR, "dissolve", &id, 35);
    World::ok(&r);
    let dissolve_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(BUSINESS_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(
        register_cost <= 116_000,
        "registerBusiness, 16: {register_cost}"
    );
    assert!(file_cost <= 37_000, "fileChange: {file_cost}");
    assert!(amend_cost <= 99_000, "amend, rename: {amend_cost}");
    assert!(remove_cost <= 90_000, "removeSigner, 16: {remove_cost}");
    assert!(add_cost <= 90_000, "addSigner, 16th: {add_cost}");
    assert!(link_cost <= 121_000, "linkLicence, 32nd: {link_cost}");
    assert!(unlink_cost <= 100_000, "unlinkLicence, 32: {unlink_cost}");
    assert!(suspend_cost <= 101_000, "suspend: {suspend_cost}");
    assert!(dissolve_cost <= 103_000, "dissolve: {dissolve_cost}");
}
