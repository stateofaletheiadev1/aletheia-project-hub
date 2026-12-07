//! ABS-026 Smart Account, end to end: `Abs026SmartAccount.arno` compiled by the real compiler
//! and driven by signed transactions on a devnet running protocol version 4. Signers are
//! synthetic Ed25519 keys; the account is also a governor of an ABS-016 register, to show it
//! acting in an ABS approval set. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-026.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::calls::Refusal;
use aletheia_abs::digest::{Encoder, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{AceReader, Address, AssetId, ErrorCode, Hash32, Payload};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const RELAYER: usize = 1;
const GUARD1: usize = 2;
const GUARD2: usize = 3;
const GUARD3: usize = 4;
const DELEGATE: usize = 5;
const PAYEE: usize = 6;
const OUTSIDER: usize = 7;
const G2: usize = 8;
const G3: usize = 9;
const ACCOUNTS: usize = 10;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const PAY: u16 = 0;
const APPROVE: u16 = 1;
const WITHDRAW: u16 = 2;
const PAYMENTS: u16 = 0;
const APPROVALS: u16 = 1;

const DAY_MS: u64 = 86_400_000;
const HOUR_MS: u64 = 3_600_000;
const RECOVERY_DELAY: u64 = 2 * DAY_MS;
const PER_PAYMENT: u128 = 5 * ONE_AEY;
const PER_PERIOD: u128 = 8 * ONE_AEY;

const ACCOUNT_SOURCE: &str = "contracts/standards/abs-026-smart-account/Abs026SmartAccount.arno";
const DOCUMENT_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";

fn key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x90 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    key(n).public_key().to_bytes()
}

// ---------------------------------------------------------------- encodings

fn signers(entries: &[(u8, u16)]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(entries.len());
    for (k, w) in entries {
        e.fixed(&public(*k)).u16(*w);
    }
    e.finish()
}

fn guardians(list: &[[u8; 20]], threshold: u8, delay: u64) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(list.len());
    for g in list {
        e.address(g);
    }
    e.u8(threshold).u64(delay);
    e.finish()
}

fn policy(
    asset: u16,
    per_payment: u128,
    per_period: u128,
    period: u64,
    allowed: &[[u8; 20]],
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.variant(asset)
        .u128(per_payment)
        .u128(per_period)
        .u64(period);
    e.count(allowed.len());
    for a in allowed {
        e.address(a);
    }
    e.finish()
}

fn pay(asset: u16, amount: u128, to: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.variant(PAY)
        .variant(asset)
        .u128(amount)
        .address(to)
        .hash(&[0; 32]);
    e.finish()
}

fn approval(kind: u16, register: &Address, action: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.variant(kind)
        .variant(AEY)
        .u128(0)
        .address(&register.to_bytes())
        .hash(action);
    e.finish()
}

fn list(items: &[Vec<u8>]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(items.len());
    for item in items {
        e.raw(item);
    }
    e.finish()
}

fn delegation(delegate: &[u8; 20], scope: u16, register: &[u8; 20], expires: u64) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(delegate)
        .variant(scope)
        .address(register)
        .u64(expires);
    e.finish()
}

fn plan(entries: &[(u8, u16)], threshold: u16) -> Vec<u8> {
    cat(&[&signers(entries), &threshold.to_le_bytes()])
}

fn constructor_args(
    entries: &[(u8, u16)],
    threshold: u16,
    guards: &[u8],
    policies: &[Vec<u8>],
) -> Vec<u8> {
    cat(&[
        &signers(entries),
        &threshold.to_le_bytes(),
        guards,
        &list(policies),
    ])
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    account: Address,
    package: Package,
    register: Address,
    register_package: Package,
    /// Keys 1 and 2 weigh 1, key 3 weighs 2; threshold 2.
    reference: u8,
}

const SIGNERS: [(u8, u16); 3] = [(1, 1), (2, 1), (3, 2)];

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let guards: Vec<[u8; 20]> = [GUARD1, GUARD2, GUARD3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let payee = net.address(PAYEE).to_bytes();
    let _ = payee;
    let (account, package) = support::deploy(
        &mut net,
        &support::source(ACCOUNT_SOURCE),
        constructor_args(
            &SIGNERS,
            2,
            &guardians(&guards, 2, RECOVERY_DELAY),
            &[policy(AEY, PER_PAYMENT, PER_PERIOD, DAY_MS, &[])],
        ),
    )
    .unwrap();
    // An ABS-016 register whose governors are the account, G2 and G3, threshold 2.
    let mut e = Encoder::new();
    e.count(3)
        .address(&account.to_bytes())
        .address(&net.address(G2).to_bytes())
        .address(&net.address(G3).to_bytes());
    e.u8(2).u64(20).address(&[7; 20]);
    let (register, register_package) =
        support::deploy(&mut net, &support::source(DOCUMENT_SOURCE), e.finish()).unwrap();
    let mut w = World {
        net,
        account,
        package,
        register,
        register_package,
        reference: 0,
    };
    World::ok(&w.deposit(RELAYER, AssetId::AEY, 50 * ONE_AEY));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let account = self.account;
        support::call(&mut self.net, from, account, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.account, routine, args)
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.account), r),
            error,
            "{r:?}"
        );
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn deposit(&mut self, from: usize, asset: AssetId, amount: u128) -> Receipt {
        let routine = if asset == AssetId::AEY {
            "deposit"
        } else {
            "depositAlnt"
        };
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: self.account,
                routine: routine.to_owned(),
                args: Vec::new(),
                attach: Some(Attachment { asset, amount }),
            })),
        )
    }

    fn nonce(&self) -> u64 {
        u64::from_le_bytes(self.view("nextNonce", Vec::new()).try_into().unwrap())
    }

    fn epoch(&self) -> u64 {
        u64::from_le_bytes(self.view("signerEpochOf", Vec::new()).try_into().unwrap())
    }

    /// The digest signers sign, computed off chain.
    fn digest(&self, operation: &str, params: &[u8; 32], nonce: u64, expires: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs026.operation")
            .u32(CHAIN_ID)
            .address(&self.account.to_bytes())
            .u64(self.epoch())
            .u64(nonce)
            .u64(expires)
            .text(operation)
            .hash(params);
        hash_of(&e.finish())
    }

    /// A grant for `operation` over `params_hash`, signed by `keys`, at the next nonce,
    /// expiring in an hour.
    fn grant(&self, operation: &str, params_hash: &[u8; 32], keys: &[u8]) -> Vec<u8> {
        self.grant_at(
            operation,
            params_hash,
            keys,
            self.nonce(),
            next_block_ms(&self.net) + HOUR_MS,
        )
    }

    fn grant_at(
        &self,
        operation: &str,
        params_hash: &[u8; 32],
        keys: &[u8],
        nonce: u64,
        expires: u64,
    ) -> Vec<u8> {
        let digest = self.digest(operation, params_hash, nonce, expires);
        let mut e = Encoder::new();
        e.u64(nonce).u64(expires).count(keys.len());
        for k in keys {
            let signature = key(*k).sign(&Hash32::from_bytes(digest)).to_bytes();
            e.fixed(&public(*k)).fixed(&signature);
        }
        e.finish()
    }

    /// Submits `operation` with `params`, signed by `keys`, relayed by RELAYER.
    fn signed(&mut self, operation: &str, params: &[u8], keys: &[u8]) -> Receipt {
        let grant = self.grant(operation, &hash_of(params), keys);
        self.call(RELAYER, operation, cat(&[params, &grant]))
    }

    fn aey(&self, who: usize) -> u128 {
        self.net
            .balance(&self.net.address(who), AssetId::AEY)
            .available
    }

    fn held(&self, asset: u16) -> u128 {
        u128::from_le_bytes(
            self.view("balanceOf", asset.to_le_bytes().to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn spent(&self, asset: u16) -> (u64, u128) {
        let bytes = self.view("spendingOf", asset.to_le_bytes().to_vec());
        let mut r = AceReader::new(&bytes);
        (r.u64().unwrap(), r.u128().unwrap())
    }

    fn signer_set(&self) -> Vec<([u8; 32], u16)> {
        let bytes = self.view("signerSet", Vec::new());
        let mut r = AceReader::new(&bytes);
        let n = r.u32().unwrap();
        (0..n)
            .map(|_| (r.array().unwrap(), r.u16().unwrap()))
            .collect()
    }

    fn register_action(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn register_approvals(&self, action: &[u8; 32]) -> u8 {
        support::view(&self.net, self.register, "approvalOf", action.to_vec())[0]
    }
}

fn single_hash(bytes: &[u8]) -> [u8; 32] {
    hash_of(bytes)
}

// ---------------------------------------------------------------- deployment

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 26, &Codes::load().unwrap()).is_empty());
    let set = w.signer_set();
    assert_eq!(set, vec![(public(1), 1), (public(2), 1), (public(3), 2)]);
    assert_eq!(
        w.view("thresholdOf", Vec::new()),
        2u16.to_le_bytes().to_vec()
    );
    assert_eq!((w.nonce(), w.epoch()), (0, 1));
    assert_eq!(w.held(AEY), 50 * ONE_AEY);
    let mut info = Encoder::new();
    info.u16(26)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 26, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
}

#[test]
fn c02_creation_refuses_unreachable_thresholds_and_bad_guardians_or_policies() {
    let mut w = world();
    let g = [w.addr(GUARD1), w.addr(GUARD2)];
    let good_g = guardians(&g, 1, DAY_MS);
    let good_p = policy(AEY, 1, 1, 60_000, &[]);
    let source = support::source(ACCOUNT_SOURCE);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (constructor_args(&[], 1, &good_g, &[]), "InvalidInput"),
        (constructor_args(&[(1, 0)], 1, &good_g, &[]), "InvalidInput"),
        (
            constructor_args(&[(1, 1), (1, 1)], 1, &good_g, &[]),
            "AlreadyExists",
        ),
        (
            constructor_args(&[(1, 1)], 0, &good_g, &[]),
            "ThresholdUnreachable",
        ),
        (
            constructor_args(&[(1, 1), (2, 2)], 4, &good_g, &[]),
            "ThresholdUnreachable",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&[g[0], g[0]], 1, DAY_MS), &[]),
            "AlreadyExists",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&[g[0], [0; 20]], 1, DAY_MS), &[]),
            "ZeroAddress",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&g, 3, DAY_MS), &[]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&g, 0, DAY_MS), &[]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&g, 1, DAY_MS - 1), &[]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&g, 1, 30 * DAY_MS + 1), &[]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &guardians(&[], 1, DAY_MS), &[]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &good_g, &[policy(AEY, 0, 1, 60_000, &[])]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &good_g, &[policy(AEY, 2, 1, 60_000, &[])]),
            "InvalidInput",
        ),
        (
            constructor_args(&[(1, 1)], 1, &good_g, &[policy(AEY, 1, 1, 59_999, &[])]),
            "InvalidInput",
        ),
        (
            constructor_args(
                &[(1, 1)],
                1,
                &good_g,
                &[policy(AEY, 1, 1, 60_000, &[[0; 20]])],
            ),
            "ZeroAddress",
        ),
    ];
    for (args, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // No guardians at all is allowed: the account then has no recovery.
    support::deploy(
        &mut w.net,
        &source,
        constructor_args(&[(1, 1)], 1, &guardians(&[], 0, 0), &[good_p]),
    )
    .unwrap();
}

// ---------------------------------------------------------------- authorisation

#[test]
fn c03_the_digest_binds_chain_account_signer_set_nonce_expiry_and_operation() {
    let w = world();
    let params = single_hash(&pay(AEY, 1, &w.addr(PAYEE)));
    let expires = next_block_ms(&w.net) + HOUR_MS;
    let mut args = Encoder::new();
    args.text("execute").hash(&params).u64(0).u64(expires);
    assert_eq!(
        w.view("operationDigest", args.finish()),
        w.digest("execute", &params, 0, expires).to_vec()
    );
    let base = w.digest("execute", &params, 0, expires);
    for other in [
        w.digest("executeBatch", &params, 0, expires),
        w.digest("execute", &[1; 32], 0, expires),
        w.digest("execute", &params, 1, expires),
        w.digest("execute", &params, 0, expires + 1),
    ] {
        assert_ne!(other, base);
    }
}

#[test]
fn c04_execution_needs_signatures_weighing_the_threshold_once() {
    let mut w = world();
    let to = w.addr(PAYEE);
    let before = w.aey(PAYEE);
    let call = pay(AEY, ONE_AEY, &to);
    // Two keys of weight 1, or the one key of weight 2.
    World::ok(&w.signed("execute", &call, &[1, 2]));
    World::ok(&w.signed("execute", &call, &[3]));
    assert_eq!(w.aey(PAYEE), before + 2 * ONE_AEY);
    assert_eq!(w.nonce(), 2);
    let r = w.signed("execute", &call, &[1]);
    w.refused(&r, "Unauthorized");
    let r = w.signed("execute", &call, &[1, 9]);
    w.refused(&r, "SignerUnknown");
    let r = w.signed("execute", &call, &[3, 3]);
    w.refused(&r, "AlreadyExists");

    let params = hash_of(&call);
    // A signature over other parameters, a stale or future nonce, or an expired grant.
    let other = w.grant("execute", &hash_of(&pay(AEY, 2, &to)), &[3]);
    let r = w.call(RELAYER, "execute", cat(&[&call, &other]));
    w.refused(&r, "InvalidSignature");
    let now = next_block_ms(&w.net);
    for (nonce, expires, wanted) in [
        (1, now + HOUR_MS, "Replay"),
        (3, now + HOUR_MS, "Replay"),
        (2, now, "Expired"),
        (2, now + 31 * DAY_MS, "InvalidInput"),
    ] {
        let grant = w.grant_at("execute", &params, &[3], nonce, expires);
        let r = w.call(RELAYER, "execute", cat(&[&call, &grant]));
        w.refused(&r, wanted);
    }
    // A signed grant runs once, whoever relays it.
    let grant = w.grant("execute", &params, &[3]);
    World::ok(&w.call(OUTSIDER, "execute", cat(&[&call, &grant])));
    let r = w.call(RELAYER, "execute", cat(&[&call, &grant]));
    w.refused(&r, "Replay");
    // A flipped bit in a signature.
    let mut bad = w.grant("execute", &params, &[3]);
    let last = bad.len() - 1;
    bad[last] ^= 1;
    let r = w.call(RELAYER, "execute", cat(&[&call, &bad]));
    w.refused(&r, "InvalidSignature");
    assert_eq!(w.nonce(), 3);
}

// ---------------------------------------------------------------- policies

#[test]
fn c05_payments_follow_the_assets_policy() {
    let mut w = world();
    let to = w.addr(PAYEE);
    // ALnT has no policy: refused even though the account holds some.
    World::ok(&w.deposit(RELAYER, AssetId::ALNT, 100 * ONE_ALNT));
    assert_eq!(w.held(ALNT), 100 * ONE_ALNT);
    let r = w.signed("execute", &pay(ALNT, ONE_ALNT, &to), &[3]);
    w.refused(&r, "NoPolicy");
    let r = w.signed("execute", &pay(AEY, PER_PAYMENT + 1, &to), &[3]);
    w.refused(&r, "LimitExceeded");
    let r = w.signed("execute", &pay(AEY, 0, &to), &[3]);
    w.refused(&r, "ZeroAmount");
    let r = w.signed("execute", &pay(AEY, 1, &[0; 20]), &[3]);
    w.refused(&r, "ZeroAddress");
    let at = next_block_ms(&w.net);
    World::ok(&w.signed("execute", &pay(AEY, PER_PAYMENT, &to), &[3]));
    assert_eq!(w.spent(AEY), (at, PER_PAYMENT));
    let r = w.signed(
        "execute",
        &pay(AEY, PER_PERIOD - PER_PAYMENT + 1, &to),
        &[3],
    );
    w.refused(&r, "LimitExceeded");
    World::ok(&w.signed("execute", &pay(AEY, PER_PERIOD - PER_PAYMENT, &to), &[3]));
    let r = w.signed("execute", &pay(AEY, 1, &to), &[3]);
    w.refused(&r, "LimitExceeded");
    // A new period starts a day after the first payment of the last one.
    w.net.skip_slots(DAY_MS / SLOT_MS);
    World::ok(&w.signed("execute", &pay(AEY, 1, &to), &[3]));
    assert_eq!(w.spent(AEY).1, 1);

    // A policy with listed recipients, for ALnT; a bigger payment than the balance.
    let only = policy(ALNT, 200 * ONE_ALNT, 400 * ONE_ALNT, HOUR_MS, &[to]);
    World::ok(&w.signed("setPolicy", &only, &[3]));
    let r = w.signed("execute", &pay(ALNT, ONE_ALNT, &w.addr(OUTSIDER)), &[3]);
    w.refused(&r, "RecipientNotAllowed");
    let r = w.signed("execute", &pay(ALNT, 101 * ONE_ALNT, &to), &[3]);
    w.refused(&r, "InsufficientBalance");
    World::ok(&w.signed("execute", &pay(ALNT, 100 * ONE_ALNT, &to), &[3]));
    assert_eq!(w.held(ALNT), 0);
    let r = w.signed("setPolicy", &policy(AEY, 2, 1, HOUR_MS, &[]), &[3]);
    w.refused(&r, "InvalidInput");
    // A deposit without coins never reaches the account: the protocol refuses it.
    let r = w.call(RELAYER, "deposit", Vec::new());
    assert_eq!(r.error(), Some(ErrorCode::TxAttachmentInvalid));
}

#[test]
fn c06_a_batch_runs_all_its_calls_or_none() {
    let mut w = world();
    let to = w.addr(PAYEE);
    let before = w.aey(PAYEE);
    let failing = list(&[pay(AEY, ONE_AEY, &to), pay(AEY, PER_PERIOD, &to)]);
    let r = w.signed("executeBatch", &failing, &[3]);
    w.refused(&r, "LimitExceeded");
    assert_eq!((w.aey(PAYEE), w.nonce()), (before, 0), "nothing kept");
    let r = w.signed("executeBatch", &list(&[]), &[3]);
    w.refused(&r, "InvalidInput");
    let good = list(&[pay(AEY, ONE_AEY, &to), pay(AEY, 2 * ONE_AEY, &to)]);
    World::ok(&w.signed("executeBatch", &good, &[1, 2]));
    assert_eq!(w.aey(PAYEE), before + 3 * ONE_AEY);
    assert_eq!(w.nonce(), 1, "one nonce for the batch");
}

// ---------------------------------------------------------------- approvals

#[test]
fn c07_the_account_approves_in_an_abs_governor_set() {
    let mut w = world();
    let register = w.register;
    let action = w.register_action();
    let r = w.signed("execute", &approval(APPROVE, &register, &action), &[1, 2]);
    World::ok(&r);
    assert_eq!(w.register_approvals(&action), 1);
    let approved = r.events.last().unwrap();
    assert_eq!(approved.emitter, register);
    assert_eq!(
        &approved.data[42..62],
        &w.account.to_bytes(),
        "the register saw the account"
    );
    // The register's refusal reaches the receipt (ABS-030 rule 3) and undoes the operation,
    // nonce included.
    let before = w.nonce();
    let r = w.signed("execute", &approval(APPROVE, &register, &action), &[3]);
    assert_eq!(w.nonce(), before);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, register.to_bytes());
    assert_eq!(
        refusal.error(&w.register_package).unwrap().name,
        "AlreadyExists"
    );
    World::ok(&w.signed("execute", &approval(WITHDRAW, &register, &action), &[3]));
    assert_eq!(w.register_approvals(&action), 0);

    // A batch: approve and pay together.
    let second = w.register_action();
    let batch = list(&[
        approval(APPROVE, &register, &second),
        pay(AEY, 1, &w.addr(PAYEE)),
    ]);
    World::ok(&w.signed("executeBatch", &batch, &[3]));
    assert_eq!(w.register_approvals(&second), 1);
}

// ---------------------------------------------------------------- signers

#[test]
fn c08_signer_changes_need_the_threshold_and_void_older_signatures() {
    let mut w = world();
    let entry = cat(&[&public(4), &1u16.to_le_bytes()]);
    let r = w.signed("addSigner", &entry, &[1]);
    w.refused(&r, "Unauthorized");
    // A grant signed now for the next nonce, to be used after the signer set changes.
    let call = pay(AEY, 1, &w.addr(PAYEE));
    let early = w.grant_at(
        "execute",
        &hash_of(&call),
        &[3],
        1,
        next_block_ms(&w.net) + HOUR_MS,
    );
    World::ok(&w.signed("addSigner", &entry, &[1, 2]));
    assert_eq!(w.epoch(), 2);
    let r = w.call(RELAYER, "execute", cat(&[&call, &early]));
    w.refused(&r, "InvalidSignature");
    World::ok(&w.signed("execute", &call, &[2, 4]));
    let r = w.signed("addSigner", &entry, &[3]);
    w.refused(&r, "AlreadyExists");
    let r = w.signed("addSigner", &cat(&[&public(5), &0u16.to_le_bytes()]), &[3]);
    w.refused(&r, "InvalidInput");

    // Threshold: between 1 and the total weight (now 5).
    for (t, wanted) in [(0u16, "ThresholdUnreachable"), (6, "ThresholdUnreachable")] {
        let r = w.signed("setThreshold", &t.to_le_bytes(), &[3]);
        w.refused(&r, wanted);
    }
    World::ok(&w.signed("setThreshold", &5u16.to_le_bytes(), &[3]));
    let r = w.signed("execute", &call, &[3]);
    w.refused(&r, "Unauthorized");
    // Removing key 3 would leave a total weight of 3 under threshold 5.
    let r = w.signed("removeSigner", &public(3), &[1, 2, 3, 4]);
    w.refused(&r, "ThresholdUnreachable");
    World::ok(&w.signed("setThreshold", &2u16.to_le_bytes(), &[1, 2, 3, 4]));
    World::ok(&w.signed("removeSigner", &public(3), &[1, 2]));
    let r = w.signed("execute", &call, &[3]);
    w.refused(&r, "SignerUnknown");
    let r = w.signed("removeSigner", &public(3), &[1, 2]);
    w.refused(&r, "NotFound");
    assert_eq!(
        w.signer_set(),
        vec![(public(1), 1), (public(2), 1), (public(4), 1)]
    );
}

// ---------------------------------------------------------------- delegations

#[test]
fn c09_delegates_act_within_their_scope_policies_and_expiry() {
    let mut w = world();
    let to = w.addr(PAYEE);
    let register = w.register;
    let call = pay(AEY, ONE_AEY, &to);
    let r = w.call(DELEGATE, "executeAsDelegate", call.clone());
    w.refused(&r, "NotFound");
    let expires = next_block_ms(&w.net) + DAY_MS;
    let d = delegation(&w.addr(DELEGATE), PAYMENTS, &[0; 20], expires);
    World::ok(&w.signed("delegate", &d, &[3]));
    let before = w.aey(PAYEE);
    World::ok(&w.call(DELEGATE, "executeAsDelegate", call.clone()));
    assert_eq!(w.aey(PAYEE), before + ONE_AEY);
    let action = w.register_action();
    let r = w.call(
        DELEGATE,
        "executeAsDelegate",
        approval(APPROVE, &register, &action),
    );
    w.refused(&r, "OutsideDelegation");
    // The delegate shares the account's period limit.
    World::ok(&w.signed("execute", &pay(AEY, PER_PAYMENT, &to), &[3]));
    let r = w.call(DELEGATE, "executeAsDelegate", pay(AEY, 3 * ONE_AEY, &to));
    w.refused(&r, "LimitExceeded");

    // An approvals delegate, for one register only.
    let a = delegation(&w.addr(OUTSIDER), APPROVALS, &register.to_bytes(), expires);
    World::ok(&w.signed("delegate", &a, &[3]));
    World::ok(&w.call(
        OUTSIDER,
        "executeAsDelegate",
        approval(APPROVE, &register, &action),
    ));
    assert_eq!(w.register_approvals(&action), 1);
    let r = w.call(OUTSIDER, "executeAsDelegate", call.clone());
    w.refused(&r, "OutsideDelegation");
    let r = w.call(
        OUTSIDER,
        "executeAsDelegate",
        approval(APPROVE, &w.account.clone(), &action),
    );
    w.refused(&r, "OutsideDelegation");

    // Expiry and withdrawal.
    w.net.skip_slots(DAY_MS / SLOT_MS);
    let r = w.call(DELEGATE, "executeAsDelegate", pay(AEY, 1, &to));
    w.refused(&r, "Expired");
    let gone = w.addr(OUTSIDER);
    World::ok(&w.signed("undelegate", &gone, &[3]));
    let r = w.call(
        OUTSIDER,
        "executeAsDelegate",
        approval(WITHDRAW, &register, &action),
    );
    w.refused(&r, "NotFound");
    let r = w.signed("undelegate", &gone, &[3]);
    w.refused(&r, "NotFound");
    let past = delegation(&w.addr(DELEGATE), PAYMENTS, &[0; 20], next_block_ms(&w.net));
    let r = w.signed("delegate", &past, &[3]);
    w.refused(&r, "InvalidInput");
    let unscoped = delegation(&w.addr(DELEGATE), APPROVALS, &[0; 20], expires + DAY_MS);
    let r = w.signed("delegate", &unscoped, &[3]);
    w.refused(&r, "ZeroAddress");
}

// ---------------------------------------------------------------- recovery

#[test]
fn c10_guardians_recover_after_a_delay_the_signers_can_cancel() {
    let mut w = world();
    let replacement = plan(&[(7, 1)], 1);
    let r = w.call(OUTSIDER, "supportRecovery", replacement.clone());
    w.refused(&r, "Unauthorized");
    let r = w.call(GUARD1, "supportRecovery", plan(&[(7, 1)], 2));
    w.refused(&r, "ThresholdUnreachable");
    World::ok(&w.call(GUARD1, "supportRecovery", replacement.clone()));
    let r = w.call(GUARD1, "supportRecovery", replacement.clone());
    w.refused(&r, "AlreadyExists");
    let r = w.call(OUTSIDER, "finaliseRecovery", Vec::new());
    w.refused(&r, "NotFound");
    let ready = next_block_ms(&w.net) + RECOVERY_DELAY;
    World::ok(&w.call(GUARD2, "supportRecovery", replacement.clone()));
    let pending = w.view("pendingRecovery", Vec::new());
    assert_eq!(pending[0], 1);
    assert!(pending.ends_with(&ready.to_le_bytes()));
    let r = w.call(GUARD3, "supportRecovery", plan(&[(8, 1)], 1));
    w.refused(&r, "InvalidState");
    let r = w.call(OUTSIDER, "finaliseRecovery", Vec::new());
    w.refused(&r, "TimelockActive");

    // The signers cancel; every support is voided.
    let none = [0u8; 32];
    let grant = w.grant("cancelRecovery", &none, &[3]);
    World::ok(&w.call(RELAYER, "cancelRecovery", grant));
    assert_eq!(w.view("pendingRecovery", Vec::new()), vec![0]);
    World::ok(&w.call(GUARD1, "supportRecovery", replacement.clone()));
    assert_eq!(
        w.view("pendingRecovery", Vec::new()),
        vec![0],
        "one support is not enough"
    );

    // A delegate exists before recovery and is gone after it.
    let d = delegation(
        &w.addr(DELEGATE),
        PAYMENTS,
        &[0; 20],
        next_block_ms(&w.net) + 10 * DAY_MS,
    );
    World::ok(&w.signed("delegate", &d, &[3]));
    World::ok(&w.call(GUARD3, "supportRecovery", replacement.clone()));
    w.net.skip_slots(RECOVERY_DELAY / SLOT_MS);
    World::ok(&w.call(OUTSIDER, "finaliseRecovery", Vec::new()));
    assert_eq!(w.signer_set(), vec![(public(7), 1)]);
    assert_eq!(
        w.view("thresholdOf", Vec::new()),
        1u16.to_le_bytes().to_vec()
    );
    let call = pay(AEY, 1, &w.addr(PAYEE));
    let r = w.signed("execute", &call, &[3]);
    w.refused(&r, "SignerUnknown");
    World::ok(&w.signed("execute", &call, &[7]));
    let r = w.call(DELEGATE, "executeAsDelegate", call);
    w.refused(&r, "NotFound");
    let r = w.call(OUTSIDER, "finaliseRecovery", Vec::new());
    w.refused(&r, "NotFound");
}

#[test]
fn c11_replacing_guardians_voids_a_recovery_and_is_checked() {
    let mut w = world();
    let replacement = plan(&[(7, 1)], 1);
    World::ok(&w.call(GUARD1, "supportRecovery", replacement.clone()));
    World::ok(&w.call(GUARD2, "supportRecovery", replacement.clone()));
    let only = guardians(&[w.addr(GUARD3)], 1, DAY_MS);
    let r = w.signed("setGuardians", &only, &[1]);
    w.refused(&r, "Unauthorized");
    World::ok(&w.signed("setGuardians", &only, &[3]));
    assert_eq!(w.view("pendingRecovery", Vec::new()), vec![0]);
    let r = w.call(GUARD1, "supportRecovery", replacement.clone());
    w.refused(&r, "Unauthorized");
    let r = w.signed(
        "setGuardians",
        &guardians(&[w.addr(GUARD3)], 2, DAY_MS),
        &[3],
    );
    w.refused(&r, "InvalidInput");
    // Without guardians, there is no recovery.
    World::ok(&w.signed("setGuardians", &guardians(&[], 0, 0), &[3]));
    let r = w.call(GUARD3, "supportRecovery", replacement);
    w.refused(&r, "Unauthorized");
}

// ---------------------------------------------------------------- invariants

#[test]
fn c12_random_payment_sequences_match_the_policy_model() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 5,
        rng_seed: RngSeed::Fixed(26_026),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, amount in AEY tenths 1..70, hours to skip 1..30)
    let op = (0u8..3, 1u128..70, 1u64..30);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let to = w.addr(PAYEE);
            let mut window: u64 = 0;
            let mut spent: u128 = 0;
            let mut held = 50 * ONE_AEY;
            let mut nonce = 0u64;
            for (kind, tenths, hours) in ops {
                let amount = tenths * ONE_AEY / 10;
                match kind {
                    0 | 1 => {
                        let now = next_block_ms(&w.net);
                        let r = if kind == 0 {
                            w.signed("execute", &pay(AEY, amount, &to), &[3])
                        } else {
                            w.call(RELAYER, "executeAsDelegate", pay(AEY, amount, &to))
                        };
                        let (start, used) = if now >= window + DAY_MS {
                            (now, 0)
                        } else {
                            (window, spent)
                        };
                        if kind == 1 {
                            w.refused(&r, "NotFound");
                        } else if amount > PER_PAYMENT || used + amount > PER_PERIOD {
                            w.refused(&r, "LimitExceeded");
                        } else if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            window = start;
                            spent = used + amount;
                            held -= amount;
                            nonce += 1;
                        }
                    }
                    _ => w.net.skip_slots(hours * HOUR_MS / SLOT_MS),
                }
                // The model: only accepted payments move coins or consume a nonce, and the
                // period's spending never exceeds the limit.
                prop_assert_eq!(w.held(AEY), held);
                prop_assert_eq!(w.nonce(), nonce);
                if nonce > 0 {
                    prop_assert_eq!(w.spent(AEY), (window, spent));
                }
                prop_assert!(spent <= PER_PERIOD);
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c13_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let to = w.addr(PAYEE);
    // Eight signers of weight 1, threshold 8: the most signatures a grant verifies.
    for k in 4..=8u8 {
        World::ok(&w.signed("addSigner", &cat(&[&public(k), &1u16.to_le_bytes()]), &[3]));
    }
    World::ok(&w.signed("setThreshold", &9u16.to_le_bytes(), &[3]));
    let allowed: Vec<[u8; 20]> = (0..7u8).map(|n| [n + 1; 20]).chain([to]).collect();
    World::ok(&w.signed(
        "setPolicy",
        &policy(AEY, PER_PAYMENT, PER_PERIOD, DAY_MS, &allowed),
        &[1, 2, 3, 4, 5, 6, 7, 8],
    ));
    let keys = [1, 2, 3, 4, 5, 6, 7, 8];
    let r = w.signed("execute", &pay(AEY, 1, &to), &keys);
    World::ok(&r);
    let single = r.eu_used;
    let batch: Vec<Vec<u8>> = (0..8).map(|_| pay(AEY, 1, &to)).collect();
    let r = w.signed("executeBatch", &list(&batch), &keys);
    World::ok(&r);
    let full_batch = r.eu_used;
    let register = w.register;
    let action = w.register_action();
    let r = w.signed("execute", &approval(APPROVE, &register, &action), &keys);
    World::ok(&r);
    let approve = r.eu_used;
    let r = w.call(GUARD1, "supportRecovery", plan(&[(7, 1)], 1));
    World::ok(&r);
    let support = r.eu_used;
    assert!(single <= 105_000, "execute, 8 signatures: {single}");
    assert!(
        full_batch <= 235_000,
        "executeBatch, 8 payments, 8 signatures: {full_batch}"
    );
    assert!(
        approve <= 133_000,
        "execute an approval, 8 signatures: {approve}"
    );
    assert!(support <= 44_000, "supportRecovery: {support}");
}
