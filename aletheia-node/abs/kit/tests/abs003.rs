//! ABS-003 Non-Fungible Asset, end to end: `Abs003NonFungibleAsset.arno`, compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4, with
//! receiver contracts that accept, decline or send a token straight back, and a second
//! deployment as successor. Owners, ids and metadata are synthetic. Test names map to the
//! conformance requirements in docs/abs/standards/ABS-003.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use std::collections::{BTreeMap, BTreeSet};

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::SLOT_MS;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const M1: usize = 4;
const M2: usize = 5;
const M3: usize = 6;
const OWNER_A: usize = 7;
const OWNER_B: usize = 8;
const OWNER_C: usize = 9;
const SPENDER: usize = 10;
const OUTSIDER: usize = 11;
const ACCOUNTS: usize = 12;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const DELAY_MS: u64 = 7 * DAY_MS;
const CAP: u64 = 1_000;

const GOVERNORS: u8 = 1;
const MINTERS: u8 = 2;

/// Receiver behaviours of the vault fixture.
const ACCEPT: u8 = 0;
const DECLINE: u8 = 1;
const SEND_BACK: u8 = 2;

const COLLECTION_SOURCE: &str =
    "contracts/standards/abs-003-non-fungible-asset/Abs003NonFungibleAsset.arno";

/// A contract that holds tokens: it declares the interface it is given, accepts, declines or
/// tries to send each token straight back, and can pass a token on.
const VAULT: &str = r#"
contract Vault {
    version 0.2;
    uses Auth, Contracts;

    interface Collection {
        function transferTo(Signer caller, Address recipient, Hash id);
    }

    record Delivery {
        Address collection;
        Address operator;
        Address from;
        Hash id;
        Bytes max 256 data;
        UInt64 count;
    }

    error Declined "The vault declines tokens.";

    private Hash declared;
    private UInt8 behaviour;
    private Delivery last;

    constructor(Signer caller, Hash receiverInterface, UInt8 mode) changes storage {
        declared = receiverInterface;
        behaviour = mode;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        return id is declared;
    }

    public function onAbs003Received(Signer caller, Address operator, Address from, Hash id,
        Bytes max 256 data) changes storage, calls contracts
    {
        require behaviour is not 1 otherwise Declined;
        if behaviour is 2 {
            Collection(caller.address).transferTo(from, id);
        }
        Delivery d;
        d.collection = caller.address;
        d.operator = operator;
        d.from = from;
        d.id = id;
        d.data = data;
        d.count = last.count + 1;
        last = d;
    }

    public function forward(Signer caller, Address collection, Address recipient, Hash id)
        calls contracts
    {
        Collection(collection).transferTo(recipient, id);
    }

    public view function lastDelivery() returns Delivery {
        return last;
    }
}
"#;

/// A contract with neither a receiver routine nor ABS-003 discovery; as a successor it claims
/// to be another standard.
const IMPOSTOR: &str = r"
contract Impostor {
    version 0.2;
    uses Auth;

    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }

    private Address claimed;

    constructor(Signer caller, Address predecessorCollection) changes storage {
        claimed = predecessorCollection;
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = 1;
        info.specVersion = 4294967296;
        info.implVersion = 4294967296;
        return info;
    }

    public view function predecessorOf() returns Optional of Address {
        return some(claimed);
    }
}
";

// ---------------------------------------------------------------- encodings

#[derive(Clone)]
struct Config {
    name: &'static str,
    symbol: &'static str,
    cap: Option<u64>,
    holder_burn: bool,
    authority_burn: bool,
    compliance: Option<[u8; 20]>,
    governors: Vec<[u8; 20]>,
    governor_threshold: u8,
    minters: Vec<[u8; 20]>,
    minter_threshold: u8,
    window: u64,
    delay: u64,
    predecessor: Option<[u8; 20]>,
}

impl Config {
    fn settings(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(self.name).text(self.symbol);
        match self.cap {
            Some(c) => e.some().u64(c),
            None => e.nothing(),
        };
        e.boolean(self.holder_burn).boolean(self.authority_burn);
        match self.compliance {
            Some(c) => e.some().address(&c),
            None => e.nothing(),
        };
        e.finish()
    }

    fn args(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.raw(&self.settings());
        members(&mut e, &self.governors);
        e.u8(self.governor_threshold);
        members(&mut e, &self.minters);
        e.u8(self.minter_threshold).u64(self.window).u64(self.delay);
        match self.predecessor {
            Some(p) => e.some().address(&p),
            None => e.nothing(),
        };
        e.finish()
    }
}

fn members(e: &mut Encoder, set: &[[u8; 20]]) {
    e.count(set.len());
    for m in set {
        e.address(m);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

fn id(n: u8) -> [u8; 32] {
    [n; 32]
}

/// The metadata digest of token `n`.
fn digest(n: u8) -> [u8; 32] {
    blake3_text(&format!("metadata/{n}"))
}

fn reference(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&digest(n))
        .text(&format!("https://art.example/{n}.json"))
        .text("abs.nft-metadata/v1");
    e.finish()
}

fn minting(tokens: &[(u8, [u8; 20])]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(tokens.len());
    for (n, owner) in tokens {
        e.hash(&id(*n)).address(owner).raw(&reference(*n));
    }
    cite(&mut e, 81);
    e.finish()
}

fn burning(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&id(n));
    cite(&mut e, 82);
    e.finish()
}

fn member_change(set: &[[u8; 20]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, set);
    e.u8(threshold);
    cite(&mut e, 83);
    e.finish()
}

fn retirement(successor: &Address, code: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&successor.to_bytes()).hash(code);
    cite(&mut e, 84);
    e.finish()
}

fn send(to: &[u8; 20], n: u8) -> Vec<u8> {
    cat(&[to, &id(n)])
}

fn send_from(from: &[u8; 20], to: &[u8; 20], n: u8) -> Vec<u8> {
    cat(&[from, to, &id(n)])
}

fn safe(to: &[u8; 20], n: u8, data: &str) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).hash(&id(n)).text(data);
    e.finish()
}

fn safe_from(from: &[u8; 20], to: &[u8; 20], n: u8, data: &str) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(from).address(to).hash(&id(n)).text(data);
    e.finish()
}

fn approval(spender: Option<&[u8; 20]>, n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    match spender {
        Some(s) => e.some().address(s),
        None => e.nothing(),
    };
    e.hash(&id(n));
    e.finish()
}

fn operator(who: &[u8; 20], approved: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(who).boolean(approved);
    e.finish()
}

fn ids(list: &[u8]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(list.len());
    for n in list {
        e.hash(&id(*n));
    }
    e.finish()
}

fn some_address(a: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.some().address(a);
    e.finish()
}

fn u64_of(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().unwrap())
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

fn receiver_interface() -> [u8; 32] {
    interface::interface_id(
        3,
        1,
        &["onAbs003Received(Signer,Address,Address,Hash,Bytes max 256)".to_owned()],
    )
}

// ---------------------------------------------------------------- the world

struct World {
    net: aletheia_test_harness::Devnet,
    collection: Address,
    package: Package,
    config: Config,
    reference: u8,
}

fn base_config(net: &aletheia_test_harness::Devnet) -> Config {
    let a = |i: usize| net.address(i).to_bytes();
    Config {
        name: "Aletheia Heritage Register",
        symbol: "AHR",
        cap: Some(CAP),
        holder_burn: true,
        authority_burn: true,
        compliance: None,
        governors: vec![a(G1), a(G2), a(G3)],
        governor_threshold: 2,
        minters: vec![a(M1), a(M2), a(M3)],
        minter_threshold: 2,
        window: WINDOW,
        delay: DELAY_MS,
        predecessor: None,
    }
}

/// A collection with tokens 1 and 2 owned by A and token 3 by B.
fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let config = base_config(&net);
    let (collection, package) =
        support::deploy(&mut net, &support::source(COLLECTION_SOURCE), config.args()).unwrap();
    let mut w = World {
        net,
        collection,
        package,
        config,
        reference: 0,
    };
    let (a, b) = (w.addr(OWNER_A), w.addr(OWNER_B));
    World::ok(&w.minted(&minting(&[(1, a), (2, a), (3, b)])));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let collection = self.collection;
        support::call(&mut self.net, from, collection, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view_at(&self, at: Address, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        self.view_at(self.collection, routine, args)
    }

    fn flag_at(&self, at: Address, routine: &str, args: Vec<u8>) -> bool {
        match self.view_at(at, routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    fn exists_at(&self, at: Address, n: u8) -> bool {
        self.flag_at(at, "exists", id(n).to_vec())
    }

    fn exists(&self, n: u8) -> bool {
        self.exists_at(self.collection, n)
    }

    fn owner_at(&self, at: Address, n: u8) -> [u8; 20] {
        self.view_at(at, "ownerOf", id(n).to_vec())
            .try_into()
            .unwrap()
    }

    fn owner(&self, n: u8) -> [u8; 20] {
        self.owner_at(self.collection, n)
    }

    fn balance_at(&self, at: Address, who: &[u8; 20]) -> u64 {
        u64_of(&self.view_at(at, "balanceOf", who.to_vec()))
    }

    fn balance(&self, i: usize) -> u64 {
        self.balance_at(self.collection, &self.addr(i))
    }

    fn count_at(&self, at: Address) -> u64 {
        u64_of(&self.view_at(at, "tokenCount", Vec::new()))
    }

    fn approved(&self, n: u8) -> Vec<u8> {
        self.view("getApproved", id(n).to_vec())
    }

    fn refused(&self, r: &Receipt, error: &str) {
        self.refused_by(&self.package, self.collection, r, error);
    }

    fn refused_by(&self, package: &Package, at: Address, r: &Receipt, error: &str) {
        assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, set: u8, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64_of(&self.view("setEpochOf", vec![set]));
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.collection.to_bytes())
            .u8(set)
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// Two members of `set` approve; the third carries it out.
    fn by_set(&mut self, set: u8, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, set, params, &reference);
        let [a, b, c] = if set == GOVERNORS {
            [G1, G2, G3]
        } else {
            [M1, M2, M3]
        };
        for who in [a, b] {
            World::ok(&self.call(who, "approve", action.to_vec()));
        }
        self.call(c, routine, cat(&[params, &reference]))
    }

    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        self.by_set(GOVERNORS, kind, routine, params)
    }

    fn minted(&mut self, params: &[u8]) -> Receipt {
        self.by_set(MINTERS, "abs003.mint", "mint", params)
    }

    fn deploy(&mut self, config: &Config) -> Result<(Address, Package), Box<Receipt>> {
        support::deploy(
            &mut self.net,
            &support::source(COLLECTION_SOURCE),
            config.args(),
        )
    }

    /// A successor of this collection, run by the same sets.
    fn successor(&mut self) -> (Address, Package) {
        let mut c = self.config.clone();
        c.predecessor = Some(self.collection.to_bytes());
        self.deploy(&c).unwrap()
    }

    fn vault(&mut self, declared: [u8; 32], mode: u8) -> (Address, Package) {
        let mut e = Encoder::new();
        e.hash(&declared).u8(mode);
        support::deploy(&mut self.net, VAULT, e.finish()).unwrap()
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 3, &Codes::load().unwrap()).is_empty());
    let mut name = Encoder::new();
    name.text(w.config.name);
    assert_eq!(w.view("name", Vec::new()), name.finish());
    let mut symbol = Encoder::new();
    symbol.text(w.config.symbol);
    assert_eq!(w.view("symbol", Vec::new()), symbol.finish());
    let mut cap = Encoder::new();
    cap.some().u64(CAP);
    assert_eq!(w.view("maxTokens", Vec::new()), cap.finish());
    assert_eq!(
        w.view("collectionSettings", Vec::new()),
        w.config.settings()
    );
    assert_eq!(w.view("setThresholdOf", vec![GOVERNORS]), vec![2]);
    assert_eq!(w.view("setThresholdOf", vec![MINTERS]), vec![2]);
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("retiredTo", Vec::new()), vec![0]);
    assert_eq!(w.view("predecessorOf", Vec::new()), vec![0]);
    assert_eq!(
        w.view("receiverInterface", Vec::new()),
        receiver_interface()
    );
    let mut info = Encoder::new();
    info.u16(3)
        .u64((1 << 32) | (1 << 16))
        .u64((1 << 32) | (1 << 16))
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 3, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert!(w.flag_at(
        w.collection,
        "supportsInterface",
        interface::core_id().to_vec()
    ));
    assert!(!w.flag_at(
        w.collection,
        "supportsInterface",
        receiver_interface().to_vec()
    ));
}

#[test]
fn c02_the_constructor_refuses_bad_settings_and_sets() {
    let mut w = world();
    let base = w.config.clone();
    let g = base.governors.clone();
    let m = base.minters.clone();
    let edit = |f: &dyn Fn(&mut Config)| {
        let mut c = base.clone();
        f(&mut c);
        c
    };
    let cases: Vec<(Config, &str)> = vec![
        (edit(&|c| c.name = ""), "InvalidInput"),
        (edit(&|c| c.symbol = ""), "InvalidInput"),
        (edit(&|c| c.cap = Some(0)), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 0), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 4), "InvalidInput"),
        (edit(&|c| c.governors = vec![g[0], g[0]]), "AlreadyExists"),
        (edit(&|c| c.governors = vec![g[0], [0; 20]]), "ZeroAddress"),
        (edit(&|c| c.minters = vec![m[0], g[1]]), "InvalidInput"),
        (
            edit(&|c| {
                c.minters = Vec::new();
                c.minter_threshold = 0;
            }),
            "InvalidInput",
        ),
        (edit(&|c| c.window = 9), "InvalidInput"),
        (edit(&|c| c.delay = DELAY_MS - 1), "InvalidInput"),
        (edit(&|c| c.delay = 30 * DAY_MS + 1), "InvalidInput"),
        (edit(&|c| c.predecessor = Some([0; 20])), "ZeroAddress"),
    ];
    let source = support::source(COLLECTION_SOURCE);
    for (config, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, config.args()).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // A minter-free collection is closed: nothing is ever minted.
    let closed = edit(&|c| {
        c.minters = Vec::new();
        c.minter_threshold = 0;
        c.authority_burn = false;
    });
    let (at, package) = w.deploy(&closed).unwrap();
    let r = w.call_at(at, G1, "mint", cat(&[&minting(&[(9, g[0])]), &[1; 32]]));
    w.refused_by(&package, at, &r, "MintingDisabled");
}

#[test]
fn c03_minting_needs_the_minters_threshold_a_basis_fresh_ids_and_the_cap() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    assert_eq!(w.owner(1), a);
    assert_eq!(w.owner(3), b);
    assert_eq!(w.balance(OWNER_A), 2);
    assert_eq!(w.balance(OWNER_B), 1);
    assert_eq!(w.balance(OWNER_C), 0);
    assert_eq!(w.count_at(w.collection), 3);
    assert_eq!(u64_of(&w.view("mintedCount", Vec::new())), 3);
    assert_eq!(w.view("tokenReference", id(2).to_vec()), reference(2));
    assert!(w.exists(1));
    assert!(!w.exists(4));
    assert!(!w.flag_at(w.collection, "wasMinted", id(4).to_vec()));

    let params = minting(&[(4, c)]);
    let r = w.minted(&params);
    World::ok(&r);
    let minted = event_named(&r, "NftMinted")[0];
    assert_eq!(&minted[10..42], &id(4), "the id is the subject");
    assert_eq!(&minted[42..62], &w.addr(M3));
    assert_eq!(&minted[70..90], &c);
    assert_eq!(&minted[90..122], &digest(4));
    assert_eq!(&minted[122..154], &[81; 32], "the basis digest");
    assert_eq!(w.owner(4), c);

    // One minter is not enough; governors cannot mint, nor do their approvals count.
    let params = minting(&[(5, c)]);
    let tag = w.next_reference();
    let action = w.action("abs003.mint", MINTERS, &params, &tag);
    World::ok(&w.call(M1, "approve", action.to_vec()));
    let r = w.call(M1, "mint", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(G1, "approve", action.to_vec()));
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(M1, "mint", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(G1, "mint", cat(&[&params, &tag]));
    w.refused(&r, "Unauthorized");
    let r = w.call(OUTSIDER, "approve", action.to_vec());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(M2, "approve", action.to_vec()));
    World::ok(&w.call(M3, "mint", cat(&[&params, &tag])));
    let r = w.call(M3, "mint", cat(&[&params, &tag]));
    w.refused(&r, "Replay");

    // An id is minted once: again later, or twice in one batch, is refused whole.
    let before = w.count_at(w.collection);
    for (params, wanted) in [
        (minting(&[(1, c)]), "TokenIdUsed"),
        (minting(&[(6, c), (6, a)]), "TokenIdUsed"),
        (minting(&[(7, c), (0, c)]), "InvalidInput"),
        (minting(&[(8, [0; 20])]), "ZeroAddress"),
        (minting(&[(8, w.collection.to_bytes())]), "InvalidInput"),
        (minting(&[]), "InvalidInput"),
    ] {
        let r = w.minted(&params);
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }
    assert_eq!(w.count_at(w.collection), before);
    assert!(!w.exists(6) && !w.exists(7));
    // A token needs a metadata digest; the mint needs a basis.
    let mut no_digest = Encoder::new();
    no_digest
        .count(1)
        .hash(&id(9))
        .address(&c)
        .hash(&[0; 32])
        .text("u")
        .text("s");
    cite(&mut no_digest, 81);
    let r = w.minted(&no_digest.finish());
    w.refused(&r, "InvalidInput");
    let mut no_basis = Encoder::new();
    no_basis
        .count(1)
        .hash(&id(9))
        .address(&c)
        .raw(&reference(9))
        .hash(&[1; 32])
        .text("")
        .text("");
    let r = w.minted(&no_basis.finish());
    w.refused(&r, "InvalidInput");

    // A batch of sixteen; the cap counts every id ever minted.
    let batch: Vec<(u8, [u8; 20])> = (100..116).map(|n| (n, c)).collect();
    World::ok(&w.minted(&minting(&batch)));
    assert_eq!(w.balance(OWNER_C), 18, "tokens 4, 5 and the batch");
    let mut cfg = w.config.clone();
    cfg.cap = Some(2);
    let (small, package) = w.deploy(&cfg).unwrap();
    let saved = w.collection;
    w.collection = small;
    World::ok(&w.minted(&minting(&[(1, a)])));
    World::ok(&w.call(OWNER_A, "burn", id(1).to_vec()));
    World::ok(&w.minted(&minting(&[(2, a)])));
    let r = w.minted(&minting(&[(3, a)]));
    w.refused_by(&package, small, &r, "TokenCapReached");
    w.collection = saved;
}

#[test]
fn c04_owners_transfer_and_every_transfer_is_checked() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    let r = w.call(OWNER_A, "transferTo", send(&c, 1));
    World::ok(&r);
    let moved = event_named(&r, "NftTransferred")[0];
    assert_eq!(&moved[10..42], &id(1));
    assert_eq!(&moved[42..62], &a, "the actor");
    assert_eq!(&moved[70..90], &a);
    assert_eq!(&moved[90..110], &c);
    assert_eq!(moved[110], 0, "not a safe transfer");
    assert_eq!(w.owner(1), c);
    assert_eq!((w.balance(OWNER_A), w.balance(OWNER_C)), (1, 1));
    assert_eq!(w.count_at(w.collection), 3);

    let collection = w.collection.to_bytes();
    for (who, args, wanted) in [
        (OWNER_A, send(&b, 1), "Unauthorized"),
        (OWNER_B, send(&c, 2), "Unauthorized"),
        (OWNER_A, send(&b, 9), "NotFound"),
        (OWNER_A, send(&[0; 20], 2), "ZeroAddress"),
        (OWNER_A, send(&collection, 2), "InvalidInput"),
        (OWNER_A, send(&a, 2), "InvalidInput"),
        (OWNER_A, send_from(&b, &c, 3), "Unauthorized"),
    ] {
        let routine = if args.len() == 72 {
            "transferFrom"
        } else {
            "transferTo"
        };
        let r = w.call(who, routine, args);
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }
    assert_eq!((w.owner(2), w.owner(3)), (a, b));
    // transferFrom names the current owner.
    let r = w.call(OWNER_A, "transferFrom", send_from(&b, &c, 2));
    w.refused(&r, "InvalidInput");
    World::ok(&w.call(OWNER_A, "transferFrom", send_from(&a, &b, 2)));
    assert_eq!(w.owner(2), b);
}

#[test]
fn c05_approvals_and_operators_move_tokens_and_approvals_clear_on_transfer() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    let spender = w.addr(SPENDER);
    assert_eq!(w.approved(1), vec![0]);
    let r = w.call(OWNER_A, "approveSpender", approval(Some(&spender), 1));
    World::ok(&r);
    let approved = event_named(&r, "NftApproved")[0];
    assert_eq!(&approved[70..90], &a);
    assert_eq!(&approved[90..], some_address(&spender).as_slice());
    assert_eq!(w.approved(1), some_address(&spender));
    // The approval covers that token only.
    let r = w.call(SPENDER, "transferFrom", send_from(&a, &c, 2));
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(SPENDER, "transferFrom", send_from(&a, &c, 1)));
    assert_eq!(w.owner(1), c);
    assert_eq!(w.approved(1), vec![0], "cleared by the transfer");
    let r = w.call(SPENDER, "transferFrom", send_from(&c, &a, 1));
    w.refused(&r, "Unauthorized");

    // Cleared too when the owner moves the token, and by Nothing.
    World::ok(&w.call(OWNER_A, "approveSpender", approval(Some(&spender), 2)));
    World::ok(&w.call(OWNER_A, "transferTo", send(&b, 2)));
    assert_eq!(w.approved(2), vec![0]);
    World::ok(&w.call(OWNER_B, "approveSpender", approval(Some(&spender), 2)));
    World::ok(&w.call(OWNER_B, "approveSpender", approval(None, 2)));
    assert_eq!(w.approved(2), vec![0]);
    for (who, args, wanted) in [
        (OWNER_A, approval(Some(&spender), 2), "Unauthorized"),
        (OWNER_B, approval(Some(&[0; 20]), 2), "ZeroAddress"),
        (OWNER_B, approval(Some(&b), 2), "InvalidInput"),
        (OWNER_B, approval(Some(&spender), 9), "NotFound"),
    ] {
        let r = w.call(who, "approveSpender", args);
        w.refused(&r, wanted);
    }

    // An operator acts for all of an owner's tokens, including approving others.
    let r = w.call(OWNER_B, "setOperator", operator(&spender, true));
    World::ok(&r);
    let set = event_named(&r, "OperatorSet")[0];
    assert_eq!(&set[70..90], &spender);
    assert_eq!(set[90], 1);
    assert!(w.flag_at(w.collection, "isOperator", cat(&[&b, &spender])));
    assert!(!w.flag_at(w.collection, "isOperator", cat(&[&a, &spender])));
    World::ok(&w.call(SPENDER, "approveSpender", approval(Some(&c), 3)));
    World::ok(&w.call(OWNER_C, "transferFrom", send_from(&b, &a, 3)));
    assert_eq!(w.owner(3), a);
    World::ok(&w.call(SPENDER, "transferFrom", send_from(&b, &c, 2)));
    assert_eq!(w.owner(2), c);
    // Not for another owner's tokens; and withdrawn.
    let r = w.call(SPENDER, "transferFrom", send_from(&a, &c, 3));
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(OWNER_C, "transferTo", send(&b, 2)));
    World::ok(&w.call(OWNER_B, "setOperator", operator(&spender, false)));
    let r = w.call(SPENDER, "transferFrom", send_from(&b, &c, 2));
    w.refused(&r, "Unauthorized");
    for (args, wanted) in [
        (operator(&[0; 20], true), "ZeroAddress"),
        (operator(&b, true), "InvalidInput"),
    ] {
        let r = w.call(OWNER_B, "setOperator", args);
        w.refused(&r, wanted);
    }
}

#[test]
fn c06_safe_transfers_reach_only_contracts_that_accept() {
    let mut w = world();
    let (a, b) = (w.addr(OWNER_A), w.addr(OWNER_B));
    // To an account it is a plain transfer, marked safe.
    let r = w.call(OWNER_A, "safeTransfer", safe(&b, 1, ""));
    World::ok(&r);
    assert_eq!(event_named(&r, "NftTransferred")[0][110], 1);
    assert_eq!(w.owner(1), b);

    // An accepting vault is told the operator, the previous owner, the id and the data.
    let (vault, _) = w.vault(receiver_interface(), ACCEPT);
    let v = vault.to_bytes();
    World::ok(&w.call(OWNER_B, "setOperator", operator(&w.addr(SPENDER), true)));
    let r = w.call(SPENDER, "safeTransferFrom", safe_from(&b, &v, 1, "lot 17"));
    World::ok(&r);
    assert_eq!(w.owner(1), v);
    let mut delivery = Encoder::new();
    delivery
        .address(&w.collection.to_bytes())
        .address(&w.addr(SPENDER))
        .address(&b)
        .hash(&id(1))
        .text("lot 17")
        .u64(1);
    assert_eq!(
        w.view_at(vault, "lastDelivery", Vec::new()),
        delivery.finish()
    );
    // The vault owns it and can pass it on.
    World::ok(&w.call_at(
        vault,
        OUTSIDER,
        "forward",
        cat(&[&w.collection.to_bytes(), &a, &id(1)]),
    ));
    assert_eq!(w.owner(1), a);
    // A plain transfer to a contract is not checked: the sender chose it.
    World::ok(&w.call(OWNER_A, "transferTo", send(&v, 2)));
    assert_eq!(w.owner(2), v);

    // A declining vault undoes the whole transfer, with its own typed refusal.
    let (declining, declining_package) = w.vault(receiver_interface(), DECLINE);
    let r = w.call(OWNER_A, "safeTransfer", safe(&declining.to_bytes(), 1, ""));
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, declining.to_bytes());
    assert_eq!(refusal.error(&declining_package).unwrap().name, "Declined");
    assert!(r.events.is_empty());
    assert_eq!(w.owner(1), a);
    assert_eq!(w.balance(OWNER_A), 1);

    // A vault that sends the token straight back re-enters the collection: refused.
    let (bouncing, _) = w.vault(receiver_interface(), SEND_BACK);
    let r = w.call(OWNER_A, "safeTransfer", safe(&bouncing.to_bytes(), 1, ""));
    assert_ne!(r.status, ReceiptStatus::Success);
    assert_eq!(w.owner(1), a);

    // Contracts that do not declare the receiver interface.
    let (other_iface, _) = w.vault(blake3_text("another interface"), ACCEPT);
    let mut e = Encoder::new();
    e.address(&[0; 20]);
    let (impostor, _) = support::deploy(&mut w.net, IMPOSTOR, e.finish()).unwrap();
    for target in [other_iface, impostor] {
        let r = w.call(OWNER_A, "safeTransfer", safe(&target.to_bytes(), 1, ""));
        w.refused(&r, "RecipientNotReceiver");
        assert_eq!(w.owner(1), a);
    }
}

#[test]
fn c07_burned_ids_are_never_minted_again() {
    let mut w = world();
    let a = w.addr(OWNER_A);
    let spender = w.addr(SPENDER);
    World::ok(&w.call(OWNER_A, "approveSpender", approval(Some(&spender), 1)));
    let r = w.call(OWNER_A, "burn", id(1).to_vec());
    World::ok(&r);
    let burned = event_named(&r, "NftBurned")[0];
    assert_eq!(&burned[70..90], &a);
    assert_eq!(burned[90], 0, "by the owner");
    assert!(!w.exists(1));
    assert!(w.flag_at(w.collection, "wasMinted", id(1).to_vec()));
    assert_eq!(w.balance(OWNER_A), 1);
    assert_eq!(w.count_at(w.collection), 2);
    assert_eq!(u64_of(&w.view("mintedCount", Vec::new())), 3);
    let r = w.call(OWNER_A, "burn", id(1).to_vec());
    w.refused(&r, "NotFound");
    let r = w.call(SPENDER, "transferFrom", send_from(&a, &spender, 1));
    w.refused(&r, "NotFound");
    let r = w.minted(&minting(&[(1, a)]));
    w.refused(&r, "TokenIdUsed");
    let r = w.call(OWNER_A, "burn", id(3).to_vec());
    w.refused(&r, "Unauthorized");

    // By the minters, with a basis.
    let r = w.by_set(MINTERS, "abs003.burn", "burnByAuthority", &burning(3));
    World::ok(&r);
    let burned = event_named(&r, "NftBurned")[0];
    assert_eq!(burned[90], 1, "by authority");
    assert_eq!(&burned[91..123], &[82; 32]);
    assert!(!w.exists(3));
    assert_eq!(w.balance(OWNER_B), 0);

    // Neither kind where the deployment does not allow it.
    let mut cfg = w.config.clone();
    cfg.holder_burn = false;
    cfg.authority_burn = false;
    let (strict, package) = w.deploy(&cfg).unwrap();
    let saved = w.collection;
    w.collection = strict;
    World::ok(&w.minted(&minting(&[(1, a)])));
    let r = w.call(OWNER_A, "burn", id(1).to_vec());
    w.refused_by(&package, strict, &r, "BurnDisabled");
    let r = w.by_set(MINTERS, "abs003.burn", "burnByAuthority", &burning(1));
    w.refused_by(&package, strict, &r, "BurnDisabled");
    assert!(w.exists(1));
    w.collection = saved;
}

#[test]
fn c08_governors_replace_the_sets_and_can_renounce_minting_for_good() {
    let mut w = world();
    let (g1, g2, g3) = (w.addr(G1), w.addr(G2), w.addr(G3));
    let (m1, m2, m3) = (w.addr(M1), w.addr(M2), w.addr(M3));
    let c = w.addr(OWNER_C);
    // Minters cannot administer.
    let change = member_change(&[m1, m2], 2);
    let reference = w.next_reference();
    let action = w.action("abs003.replaceMinters", GOVERNORS, &change, &reference);
    World::ok(&w.call(M1, "approve", action.to_vec()));
    World::ok(&w.call(M2, "approve", action.to_vec()));
    let r = w.call(M3, "replaceMinters", cat(&[&change, &reference]));
    w.refused(&r, "Unauthorized");

    // A mint pending under the old minter set dies with it.
    let pending = minting(&[(20, c)]);
    let old_ref = w.next_reference();
    let old = w.action("abs003.mint", MINTERS, &pending, &old_ref);
    World::ok(&w.call(M1, "approve", old.to_vec()));
    World::ok(&w.call(M2, "approve", old.to_vec()));
    World::ok(&w.governed("abs003.replaceMinters", "replaceMinters", &change));
    let mut list = Encoder::new();
    members(&mut list, &[m1, m2]);
    assert_eq!(w.view("minterSet", Vec::new()), list.finish());
    let r = w.call(M1, "mint", cat(&[&pending, &old_ref]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(M3, "approve", [1; 32].to_vec());
    w.refused(&r, "Unauthorized");

    // The sets stay disjoint.
    let r = w.governed(
        "abs003.replaceMinters",
        "replaceMinters",
        &member_change(&[m1, g1], 1),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs003.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, m2], 2),
    );
    w.refused(&r, "InvalidInput");
    World::ok(&w.governed(
        "abs003.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, g3, m3], 2),
    ));

    // Renunciation closes the collection to new tokens; transfers go on.
    let mut n = Encoder::new();
    cite(&mut n, 85);
    let renunciation = n.finish();
    let r = w.governed("abs003.renounceMinting", "renounceMinting", &renunciation);
    World::ok(&r);
    assert_eq!(event_named(&r, "MintingRenounced").len(), 1);
    assert_eq!(w.view("minterSet", Vec::new()), vec![0, 0, 0, 0]);
    let r = w.call(M1, "approve", [2; 32].to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(M1, "mint", cat(&[&pending, &[3; 32]]));
    w.refused(&r, "MintingDisabled");
    let r = w.governed(
        "abs003.replaceMinters",
        "replaceMinters",
        &member_change(&[m1, m2], 2),
    );
    w.refused(&r, "MintingDisabled");
    World::ok(&w.call(OWNER_A, "transferTo", send(&c, 1)));
}

#[test]
fn c09_approvals_expire_revoke_and_run_once() {
    let mut w = world();
    let c = w.addr(OWNER_C);
    let params = minting(&[(30, c)]);
    let reference = w.next_reference();
    let action = w.action("abs003.mint", MINTERS, &params, &reference);
    World::ok(&w.call(M1, "approve", action.to_vec()));
    let r = w.call(M1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    World::ok(&w.call(M2, "approve", action.to_vec()));
    World::ok(&w.call(M2, "revokeApproval", action.to_vec()));
    let r = w.call(M2, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    let r = w.call(M3, "mint", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    // The window runs from the first approval, in blocks.
    for _ in 0..WINDOW {
        let r = w.call(OUTSIDER, "burn", id(1).to_vec());
        w.refused(&r, "Unauthorized");
    }
    let r = w.call(M2, "approve", action.to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c10_retirement_waits_its_delay_and_tokens_move_to_the_successor_unchanged() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    let (successor, successor_package) = w.successor();
    let code = *successor_package.code_hash().as_bytes();
    let collection = w.collection;

    // The successor must be what the governors name.
    for (target, hash) in [
        (successor, [1; 32]),
        (collection, *w.package.code_hash().as_bytes()),
    ] {
        let r = w.governed(
            "abs003.retire",
            "scheduleRetirement",
            &retirement(&target, &hash),
        );
        w.refused(&r, "SuccessorInvalid");
    }
    let mut cfg = w.config.clone();
    cfg.predecessor = Some([9; 20]);
    let (stranger, _) = w.deploy(&cfg).unwrap();
    let mut cfg = w.config.clone();
    cfg.predecessor = Some(collection.to_bytes());
    cfg.cap = Some(2);
    let (narrow, _) = w.deploy(&cfg).unwrap();
    let mut e = Encoder::new();
    e.address(&collection.to_bytes());
    let (impostor, impostor_package) = support::deploy(&mut w.net, IMPOSTOR, e.finish()).unwrap();
    for (target, hash) in [
        (stranger, code),
        (narrow, code),
        (impostor, *impostor_package.code_hash().as_bytes()),
    ] {
        let r = w.governed(
            "abs003.retire",
            "scheduleRetirement",
            &retirement(&target, &hash),
        );
        w.refused(&r, "SuccessorInvalid");
    }

    // A successor mints nothing until its predecessor has retired to it.
    let saved = w.collection;
    w.collection = successor;
    let r = w.minted(&minting(&[(50, c)]));
    w.refused_by(&successor_package, successor, &r, "InvalidState");
    w.collection = saved;

    // Scheduled; any one governor stops it; minters cannot.
    let params = retirement(&successor, &code);
    World::ok(&w.governed("abs003.retire", "scheduleRetirement", &params));
    let r = w.governed("abs003.retire", "scheduleRetirement", &params);
    w.refused(&r, "InvalidState");
    let r = w.call(M1, "cancelRetirement", Vec::new());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G3, "cancelRetirement", Vec::new()));
    assert_eq!(w.view("pendingRetirementOf", Vec::new()), vec![0]);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "NotFound");

    let r = w.governed("abs003.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let scheduled = event_named(&r, "RetirementScheduled")[0];
    assert_eq!(&scheduled[70..90], &successor.to_bytes());
    assert_eq!(&scheduled[90..122], &code);
    let ready = u64_of(&scheduled[122..130]);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "TimelockActive");
    // Owners can still move and burn during the delay.
    World::ok(&w.call(OWNER_B, "transferTo", send(&c, 3)));
    World::ok(&w.call(OWNER_A, "burn", id(2).to_vec()));
    let now = support::next_block_ms(&w.net);
    w.net.skip_slots((ready - now) / SLOT_MS);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    World::ok(&r);
    assert_eq!(u64_of(&event_named(&r, "Retired")[0][90..98]), 2);
    assert_eq!(
        w.view("retiredTo", Vec::new()),
        some_address(&successor.to_bytes())
    );

    // The retired collection accepts no changes.
    let spender = w.addr(SPENDER);
    let refusals: Vec<(usize, &str, Vec<u8>)> = vec![
        (OWNER_A, "transferTo", send(&b, 1)),
        (OWNER_A, "safeTransfer", safe(&b, 1, "")),
        (OWNER_A, "approveSpender", approval(Some(&spender), 1)),
        (OWNER_A, "setOperator", operator(&spender, true)),
        (OWNER_A, "burn", id(1).to_vec()),
        (OUTSIDER, "completeRetirement", Vec::new()),
    ];
    for (who, routine, args) in refusals {
        let r = w.call(who, routine, args);
        w.refused(&r, "CollectionRetired");
    }
    let r = w.minted(&minting(&[(51, c)]));
    w.refused(&r, "CollectionRetired");
    let r = w.call(OUTSIDER, "release", id(1).to_vec());
    w.refused(&r, "Unauthorized");

    // The successor's side: same ids, owners and references.
    World::ok(&w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new()));
    assert!(w.flag_at(
        successor,
        "migrationComplete",
        collection.to_bytes().to_vec()
    ));
    let r = w.call_at(successor, OUTSIDER, "claim", ids(&[1, 3]));
    World::ok(&r);
    assert_eq!(event_named(&r, "NftMigrated").len(), 2);
    assert_eq!(event_named(&r, "NftReleased").len(), 2);
    assert_eq!((w.owner_at(successor, 1), w.owner_at(successor, 3)), (a, c));
    assert_eq!(
        w.view_at(successor, "tokenReference", id(3).to_vec()),
        reference(3)
    );
    assert!(!w.exists(1) && !w.exists(3));
    assert_eq!(w.count_at(collection), 0);
    assert_eq!(w.count_at(successor), 2);
    // A burned or already moved id cannot be claimed (the predecessor's refusal).
    for n in [2, 1] {
        let r = w.call_at(successor, OUTSIDER, "claim", ids(&[n]));
        let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, collection.to_bytes());
        assert_eq!(refusal.error(&w.package).unwrap().name, "NotFound");
    }
    // The successor is live; ids used at the predecessor stay used.
    World::ok(&w.call_at(successor, OWNER_A, "transferTo", send(&b, 1)));
    w.collection = successor;
    w.package = successor_package;
    for n in [2, 1] {
        let r = w.minted(&minting(&[(n, c)]));
        w.refused(&r, "TokenIdUsed");
    }
    World::ok(&w.minted(&minting(&[(52, c)])));
    assert_eq!(w.count_at(successor), 3);
}

#[test]
fn c11_a_successor_cannot_claim_before_its_predecessor_retires_to_it() {
    let mut w = world();
    let (successor, package) = w.successor();
    let r = w.call_at(successor, OUTSIDER, "claim", ids(&[1]));
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, w.collection.to_bytes());
    assert_eq!(refusal.error(&w.package).unwrap().name, "InvalidState");
    let r = w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new());
    w.refused_by(&package, successor, &r, "InvalidState");
    assert_eq!(w.owner(1), w.addr(OWNER_A));
    assert_eq!(w.count_at(successor), 0);
}

#[test]
fn c12_random_operation_sequences_keep_owners_balances_and_approvals_consistent() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 5,
        rng_seed: RngSeed::Fixed(3_003),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, actor, other owner, token 1..=3)
    let op = (0u8..5, 0usize..3, 0usize..3, 1u8..4);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let people = [OWNER_A, OWNER_B, OWNER_C];
            let mut owner: BTreeMap<u8, usize> = [(1, OWNER_A), (2, OWNER_A), (3, OWNER_B)].into();
            let mut approved: BTreeMap<u8, usize> = BTreeMap::new();
            let mut operators: BTreeSet<usize> = BTreeSet::new();
            for (kind, actor, other, n) in ops {
                let (actor, other) = (people[actor], people[other]);
                let held = owner.get(&n).copied();
                let other_addr = w.addr(other);
                let spender = w.addr(SPENDER);
                match (kind, held) {
                    (_, None) => {
                        let r = w.call(actor, "burn", id(n).to_vec());
                        w.refused(&r, "NotFound");
                    }
                    (0, Some(h)) => {
                        let r = w.call(actor, "transferTo", send(&other_addr, n));
                        if actor != h {
                            w.refused(&r, "Unauthorized");
                        } else if other == h {
                            w.refused(&r, "InvalidInput");
                        } else {
                            World::ok(&r);
                            owner.insert(n, other);
                            approved.remove(&n);
                        }
                    }
                    (1, Some(h)) => {
                        let r = w.call(actor, "approveSpender", approval(Some(&spender), n));
                        if actor == h {
                            World::ok(&r);
                            approved.insert(n, SPENDER);
                        } else {
                            w.refused(&r, "Unauthorized");
                        }
                    }
                    (2, Some(h)) => {
                        let from = w.addr(h);
                        let r = w.call(SPENDER, "transferFrom", send_from(&from, &other_addr, n));
                        let may = approved.contains_key(&n) || operators.contains(&h);
                        if !may {
                            w.refused(&r, "Unauthorized");
                        } else if other == h {
                            w.refused(&r, "InvalidInput");
                        } else {
                            World::ok(&r);
                            owner.insert(n, other);
                            approved.remove(&n);
                        }
                    }
                    (3, Some(_)) => {
                        let on = !operators.contains(&actor);
                        World::ok(&w.call(actor, "setOperator", operator(&spender, on)));
                        if on {
                            operators.insert(actor);
                        } else {
                            operators.remove(&actor);
                        }
                    }
                    (_, Some(h)) => {
                        let r = w.call(actor, "burn", id(n).to_vec());
                        if actor == h {
                            World::ok(&r);
                            owner.remove(&n);
                            approved.remove(&n);
                        } else {
                            w.refused(&r, "Unauthorized");
                        }
                    }
                }
                // Each live token has the model's owner and approval; balances count them;
                // the live count is their number.
                for t in 1..4u8 {
                    prop_assert_eq!(w.exists(t), owner.contains_key(&t));
                    if let Some(h) = owner.get(&t) {
                        prop_assert_eq!(w.owner(t), w.addr(*h));
                        let expected = if approved.contains_key(&t) {
                            some_address(&w.addr(SPENDER))
                        } else {
                            vec![0]
                        };
                        prop_assert_eq!(w.approved(t), expected);
                    }
                }
                for p in people {
                    let held = owner.values().filter(|h| **h == p).count();
                    prop_assert_eq!(w.balance(p), u64::try_from(held).unwrap());
                }
                prop_assert_eq!(
                    w.count_at(w.collection),
                    u64::try_from(owner.len()).unwrap()
                );
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c13_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let (a, c) = (w.addr(OWNER_A), w.addr(OWNER_C));
    let spender = w.addr(SPENDER);
    let r = w.call(OWNER_A, "transferTo", send(&c, 1));
    World::ok(&r);
    let transfer_cost = r.eu_used;
    World::ok(&w.call(OWNER_A, "setOperator", operator(&spender, true)));
    let r = w.call(SPENDER, "transferFrom", send_from(&a, &c, 2));
    World::ok(&r);
    let transfer_from_cost = r.eu_used;
    let r = w.call(OWNER_C, "approveSpender", approval(Some(&spender), 2));
    World::ok(&r);
    let approve_cost = r.eu_used;
    let (vault, _) = w.vault(receiver_interface(), ACCEPT);
    let data = "x".repeat(256);
    let r = w.call(OWNER_C, "safeTransfer", safe(&vault.to_bytes(), 2, &data));
    World::ok(&r);
    let safe_cost = r.eu_used;
    let batch: Vec<(u8, [u8; 20])> = (100..116).map(|n| (n, c)).collect();
    let r = w.minted(&minting(&batch));
    World::ok(&r);
    let mint_cost = r.eu_used;

    let (successor, successor_package) = w.successor();
    let params = retirement(&successor, successor_package.code_hash().as_bytes());
    let r = w.governed("abs003.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let schedule_cost = r.eu_used;
    w.net.skip_slots(DELAY_MS / SLOT_MS + 1);
    World::ok(&w.call(OUTSIDER, "completeRetirement", Vec::new()));
    let r = w.call_at(
        successor,
        OUTSIDER,
        "claim",
        ids(&(100..116).collect::<Vec<u8>>()),
    );
    World::ok(&r);
    let claim_cost = r.eu_used;
    assert!(transfer_cost <= 51_000, "transferTo: {transfer_cost}");
    assert!(
        transfer_from_cost <= 48_000,
        "transferFrom: {transfer_from_cost}"
    );
    assert!(approve_cost <= 40_000, "approveSpender: {approve_cost}");
    assert!(safe_cost <= 76_000, "safeTransfer, 256 bytes: {safe_cost}");
    assert!(mint_cost <= 562_000, "mint, 16 tokens: {mint_cost}");
    assert!(
        schedule_cost <= 168_000,
        "scheduleRetirement: {schedule_cost}"
    );
    assert!(claim_cost <= 2_208_000, "claim, 16 tokens: {claim_cost}");
}
