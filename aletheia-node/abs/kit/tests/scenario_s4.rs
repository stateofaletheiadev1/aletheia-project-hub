//! Integration scenario S4, government revenue (ABS-010, ABS-017, ABS-019): a licensing
//! authority bills a licensee with an `Abs010Invoices.arno` invoice and assesses the licence fee
//! in an `Abs019Revenue.arno` register that cites it; the licensee pays the fee in part and then
//! in full; the authority's approvers refund part of it; once the hold has passed the collection
//! is allocated by rule to two `Abs017Treasury.arno` accounts; a withdrawn application's invoice
//! is cancelled and its fee written off. Every contract is compiled by the real compiler and
//! driven by signed transactions on a devnet running protocol version 4.
//!
//! ABS-006 is listed for S4 in the commissioning prompt, but ABS-019 holds its payments on the
//! ABS-006 model itself and makes no ABS-006 call, so S4 does not exercise it. An ABS-010
//! invoice pays its payee directly and cannot credit an ABS-019 item, so the invoice here is
//! the bill and the fee is paid through ABS-019.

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
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// Assessor of the licensing authority, who also issues its invoices.
const ASSESSOR: usize = 4;
/// Approvers of the licensing authority are accounts APPROVER and APPROVER + 1.
const APPROVER: usize = 5;
const LICENSEE: usize = 7;
/// An applicant who withdraws before paying.
const APPLICANT: usize = 8;
const ACCOUNTS: usize = 9;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const YEAR: u32 = 2027;
const FEE: u128 = 1_000_000;
const FIRST_PART: u128 = 400_000;
const REFUND: u128 = 100_000;
const WITHDRAWN_FEE: u128 = 500_000;
const TO_FINANCE_BPS: u16 = 7000;
const TO_AUTHORITY_BPS: u16 = 3000;

const LICENCE_FEE: u16 = 2;
const PARTIALLY_PAID: u16 = 1;
const PAID: u16 = 2;
const REFUNDED: u16 = 3;
const WRITTEN_OFF: u16 = 4;
const WRITE_OFF: u16 = 0;
const REFUND_DECISION: u16 = 1;
const INVOICE_ISSUED: u16 = 0;
const INVOICE_CANCELLED: u16 = 4;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const TREASURY_SOURCE: &str = "contracts/standards/abs-017-public-treasury/Abs017Treasury.arno";
const REVENUE_SOURCE: &str = "contracts/standards/abs-019-government-revenue/Abs019Revenue.arno";
const INVOICES_SOURCE: &str = "contracts/standards/abs-010-invoice/Abs010Invoices.arno";

fn approver(k: usize) -> usize {
    APPROVER + k
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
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

fn u128_at(b: &[u8], at: usize) -> u128 {
    u128::from_le_bytes(b[at..at + 16].try_into().unwrap())
}

fn u16_last(b: &[u8]) -> u16 {
    u16::from_le_bytes(b[b.len() - 2..].try_into().unwrap())
}

fn decision(item: &[u8; 32], kind: u16, amount: u128, recipient: &[u8; 20], reason: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(item).variant(kind).u128(amount).address(recipient);
    cite(&mut e, reason);
    e.finish()
}

/// An item as `itemOf` returns it: (invoice, paid, allocated, refunded, written off, status).
#[derive(Debug, PartialEq)]
struct Item {
    invoice: Option<[u8; 32]>,
    paid: u128,
    allocated: u128,
    refunded: u128,
    written_off: u128,
    status: u16,
}

fn item(b: &[u8]) -> Item {
    // authority, reference, class, period, payer reference, amount, asset (kind, contract),
    // rule, then the optional invoice.
    let mut at = 32 + 32 + 2 + 4 + 32 + 16 + 2 + 20 + 32;
    let invoice = if b[at] == 1 {
        let i = b[at + 1..at + 33].try_into().unwrap();
        at += 33;
        Some(i)
    } else {
        at += 1;
        None
    };
    // assessor, assessed at, due at.
    at += 20 + 8 + 8;
    let out = Item {
        invoice,
        paid: u128_at(b, at),
        allocated: u128_at(b, at + 16),
        refunded: u128_at(b, at + 32),
        written_off: u128_at(b, at + 48),
        status: u16_last(b),
    };
    // last paid at, status.
    assert_eq!(b.len(), at + 64 + 8 + 2);
    out
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    registry: Address,
    treasury: Address,
    revenue: Address,
    revenue_package: Package,
    invoices: Address,
    invoices_package: Package,
    authority: [u8; 32],
    finance_account: [u8; 32],
    authority_account: [u8; 32],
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
    let mut t = Encoder::new();
    addresses_into(&mut t, &governors);
    t.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (treasury, _) =
        support::deploy(&mut net, &support::source(TREASURY_SOURCE), t.finish()).unwrap();
    let mut r = Encoder::new();
    addresses_into(&mut r, &governors);
    r.u8(2)
        .u64(WINDOW)
        .address(&registry.to_bytes())
        .address(&treasury.to_bytes())
        .u8(2);
    let (revenue, revenue_package) =
        support::deploy(&mut net, &support::source(REVENUE_SOURCE), r.finish()).unwrap();
    let (invoices, invoices_package) =
        support::deploy(&mut net, &support::source(INVOICES_SOURCE), Vec::new()).unwrap();
    let mut w = World {
        net,
        registry,
        treasury,
        revenue,
        revenue_package,
        invoices,
        invoices_package,
        authority: [0; 32],
        finance_account: [0; 32],
        authority_account: [0; 32],
        reference: 0,
    };

    // The licensing authority with its assessor and approvers; the finance ministry.
    let revenue_role = |name: &str| blake3_text(&format!("abs.role.revenue.{name}"));
    w.authority = w.institution(
        "LIC",
        &[
            (ASSESSOR, revenue_role("assessor")),
            (approver(0), revenue_role("approver")),
            (approver(1), revenue_role("approver")),
        ],
    );
    let finance = w.institution("MOF", &[]);
    let authority = w.authority;
    w.finance_account = w.open_account(&finance, "consolidated-fund");
    w.authority_account = w.open_account(&authority, "licensing-operations");
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, at: Address, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x54; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn aey(&self, i: usize) -> u128 {
        self.net
            .balance(&self.net.address(i), AssetId::AEY)
            .available
    }

    /// G1 and G2 approve an action at `at`; G3 carries it out.
    fn governed(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        // The ABS-014 registry keeps its registrars at epoch 1 and has no epoch view.
        let read = support::simulate(&self.net, at, "governorEpoch", Vec::new());
        let epoch = if read.status == ReceiptStatus::Success {
            u64::from_le_bytes(read.return_data.try_into().unwrap())
        } else {
            1
        };
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        for who in [G1, G2] {
            ok(&self.call(who, at, "approve", action.to_vec()));
        }
        self.call(G3, at, routine, cat(&[params, &reference]))
    }

    fn institution(&mut self, short: &str, reps: &[(usize, [u8; 32])]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Institution {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[31; 32]);
        e.u8(1).count(reps.len() + 1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        for (who, role) in reps {
            e.address(&self.addr(*who)).hash(role).u64(0).nothing();
        }
        let registry = self.registry;
        ok(&self.governed(registry, "abs014.register", "register", &e.finish()));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn open_account(&mut self, owner: &[u8; 32], name: &str) -> [u8; 32] {
        let code = blake3_text(name);
        let mut e = Encoder::new();
        e.hash(owner).hash(&code);
        e.variant(0).address(&[0; 20]);
        e.u8(2).u64(DAY_MS);
        cite(&mut e, 40);
        let treasury = self.treasury;
        ok(&self.governed(treasury, "abs017.openAccount", "openAccount", &e.finish()));
        let mut k = Encoder::new();
        k.text("abs017.account")
            .u32(CHAIN_ID)
            .address(&treasury.to_bytes())
            .hash(owner)
            .hash(&code);
        hash_of(&k.finish())
    }

    fn treasury_balance(&self, account: &[u8; 32]) -> u128 {
        let b = support::view(&self.net, self.treasury, "accountOf", account.to_vec());
        u128_at(&b, 95)
    }

    // ---- ABS-019

    fn rule(&self, shares: &[([u8; 32], u16)], code: [u8; 32]) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&code).hash(&self.authority);
        e.variant(0).address(&[0; 20]);
        e.count(shares.len());
        for (account, bps) in shares {
            e.hash(account).u16(*bps);
        }
        e.u64(DAY_MS)
            .hash(&[44; 32])
            .text("https://law.example/licensing-act")
            .text("abs.source/v1");
        e.finish()
    }

    fn rule_id(&self, code: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs019.rule")
            .u32(CHAIN_ID)
            .address(&self.revenue.to_bytes())
            .hash(code);
        hash_of(&e.finish())
    }

    /// The assessor assesses a licence fee against `payer`'s pseudonym, citing `invoice`.
    fn assess(
        &mut self,
        rule: &[u8; 32],
        payer: usize,
        amount: u128,
        invoice: &[u8; 32],
    ) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&self.authority)
            .hash(&reference)
            .variant(LICENCE_FEE)
            .u32(YEAR)
            .hash(&blake3_text(&format!("licensee-{payer}")))
            .u128(amount)
            .hash(rule)
            .u64(next_block_ms(&self.net) + 30 * DAY_MS)
            .some()
            .hash(invoice)
            .hash(&[45; 32])
            .text("https://law.example/licence-fees")
            .text("abs.source/v1");
        let revenue = self.revenue;
        ok(&self.call(ASSESSOR, revenue, "assess", e.finish()));
        let mut k = Encoder::new();
        k.text("abs019.item")
            .u32(CHAIN_ID)
            .address(&revenue.to_bytes())
            .hash(&self.authority)
            .hash(&reference);
        hash_of(&k.finish())
    }

    fn item(&self, id: &[u8; 32]) -> Item {
        item(&support::view(
            &self.net,
            self.revenue,
            "itemOf",
            id.to_vec(),
        ))
    }

    fn pay_item(&mut self, from: usize, id: &[u8; 32], amount: u128) -> Receipt {
        self.attach(from, self.revenue, "payAey", id.to_vec(), amount)
    }

    fn attach(
        &mut self,
        from: usize,
        at: Address,
        routine: &str,
        args: Vec<u8>,
        amount: u128,
    ) -> Receipt {
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args,
                attach: Some(Attachment {
                    asset: AssetId::AEY,
                    amount,
                }),
            })),
        )
    }

    /// Both approvers support decision `d`; anyone carries it out.
    fn decide(&mut self, d: &[u8]) -> Receipt {
        let revenue = self.revenue;
        for k in 0..2 {
            ok(&self.call(approver(k), revenue, "approveDecision", d.to_vec()));
        }
        self.call(LICENSEE, revenue, "executeDecision", d.to_vec())
    }

    /// (assessed, collected, allocated, held, refunded, written off, items) for licence fees.
    fn report(&self) -> (u128, u128, u128, u128, u128, u128, u32) {
        let mut e = Encoder::new();
        e.hash(&self.authority).variant(LICENCE_FEE).u32(YEAR);
        let b = support::view(&self.net, self.revenue, "report", e.finish());
        assert_eq!(b.len(), 6 * 16 + 4);
        (
            u128_at(&b, 0),
            u128_at(&b, 16),
            u128_at(&b, 32),
            u128_at(&b, 48),
            u128_at(&b, 64),
            u128_at(&b, 80),
            u32::from_le_bytes(b[96..100].try_into().unwrap()),
        )
    }

    // ---- ABS-010

    /// The assessor bills `recipient` for `amount` of AEY, due in 30 days; the invoice id.
    fn bill(&mut self, recipient: usize, amount: u128) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.address(&self.addr(recipient))
            .address(&self.addr(ASSESSOR))
            .variant(0)
            .address(&[0; 20])
            .hash(&[0; 32])
            .u128(amount)
            .u64(next_block_ms(&self.net) + 30 * DAY_MS)
            .nothing()
            .hash(&[46; 32])
            .text("https://licensing.example/bills/2027")
            .text("abs.invoice-lines/v1")
            .hash(&reference)
            .boolean(true);
        let invoices = self.invoices;
        ok(&self.call(ASSESSOR, invoices, "issueInvoice", e.finish()));
        let mut k = Encoder::new();
        k.text("abs010.invoice")
            .u32(CHAIN_ID)
            .address(&invoices.to_bytes())
            .address(&self.addr(ASSESSOR))
            .hash(&reference);
        hash_of(&k.finish())
    }

    fn invoice_status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            support::view(&self.net, self.invoices, "statusOf", id.to_vec())
                .try_into()
                .unwrap(),
        )
    }
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s4_a_licence_fee_is_billed_paid_in_parts_refunded_in_part_and_allocated() {
    let mut w = world();
    let revenue = w.revenue;
    let (finance, authority) = (w.finance_account, w.authority_account);

    // Negative: an allocation rule whose shares do not add up to the whole.
    let code = w.next_reference();
    let unbalanced = w.rule(
        &[(finance, TO_FINANCE_BPS), (authority, TO_AUTHORITY_BPS - 1)],
        code,
    );
    let r = w.governed(revenue, "abs019.defineRule", "defineRule", &unbalanced);
    refused(&w.revenue_package, revenue, &r, "InvalidInput");

    // The rule: 70% to the consolidated fund, 30% to the authority, held a day.
    let code = w.next_reference();
    let shares = w.rule(
        &[(finance, TO_FINANCE_BPS), (authority, TO_AUTHORITY_BPS)],
        code,
    );
    ok(&w.governed(revenue, "abs019.defineRule", "defineRule", &shares));
    let rule = w.rule_id(&code);

    // The licensee is billed, and the fee assessed citing the bill.
    let invoice = w.bill(LICENSEE, FEE);
    assert_eq!(w.invoice_status(&invoice), INVOICE_ISSUED);
    let fee = w.assess(&rule, LICENSEE, FEE, &invoice);
    assert_eq!(w.item(&fee).invoice, Some(invoice));

    // Paid in part, then in full.
    let licensee0 = w.aey(LICENSEE);
    let r = w.pay_item(LICENSEE, &fee, FIRST_PART);
    ok(&r);
    assert_eq!(event_named(&r, "RevenuePaid").len(), 1);
    assert_eq!(
        (w.item(&fee).paid, w.item(&fee).status),
        (FIRST_PART, PARTIALLY_PAID)
    );
    // Negative: more than is outstanding.
    let r = w.pay_item(LICENSEE, &fee, FEE - FIRST_PART + 1);
    refused(&w.revenue_package, revenue, &r, "AmountExceedsOutstanding");
    ok(&w.pay_item(LICENSEE, &fee, FEE - FIRST_PART));
    assert_eq!((w.item(&fee).paid, w.item(&fee).status), (FEE, PAID));
    assert_eq!(w.aey(LICENSEE), licensee0 - FEE);
    let r = w.pay_item(LICENSEE, &fee, 1);
    refused(&w.revenue_package, revenue, &r, "InvalidState");

    // On review the fee is reduced: the approvers refund part of it.
    let licensee = w.addr(LICENSEE);
    // Negative: a refund above what the licensee paid.
    let too_much = decision(&fee, REFUND_DECISION, FEE + 1, &licensee, 47);
    let r = w.call(approver(0), revenue, "approveDecision", too_much);
    refused(&w.revenue_package, revenue, &r, "RefundExceedsAvailable");
    let licensee1 = w.aey(LICENSEE);
    let r = w.decide(&decision(&fee, REFUND_DECISION, REFUND, &licensee, 48));
    ok(&r);
    assert_eq!(event_named(&r, "RevenueRefunded").len(), 1);
    assert_eq!(w.aey(LICENSEE), licensee1 + REFUND);
    let i = w.item(&fee);
    assert_eq!((i.refunded, i.status), (REFUND, REFUNDED));

    // The rest is allocated by the rule once the hold has passed.
    let r = w.call(LICENSEE, revenue, "allocate", fee.to_vec());
    refused(&w.revenue_package, revenue, &r, "TimelockActive");
    w.net.skip_slots(DAY_MS / SLOT_MS);
    let r = w.call(LICENSEE, revenue, "allocate", fee.to_vec());
    ok(&r);
    let held = FEE - REFUND;
    let to_finance = held * u128::from(TO_FINANCE_BPS) / 10_000;
    assert_eq!(w.treasury_balance(&finance), to_finance);
    assert_eq!(w.treasury_balance(&authority), held - to_finance);
    let i = w.item(&fee);
    assert_eq!((i.paid, i.allocated, i.refunded), (FEE, held, REFUND));
    assert_eq!(
        w.net.balance(&revenue, AssetId::AEY).available,
        0,
        "the register holds nothing once allocated and refunded"
    );
    let r = w.call(LICENSEE, revenue, "allocate", fee.to_vec());
    refused(&w.revenue_package, revenue, &r, "NothingToAllocate");

    // A withdrawn application: its bill is cancelled and its fee written off.
    let bill = w.bill(APPLICANT, WITHDRAWN_FEE);
    let withdrawn = w.assess(&rule, APPLICANT, WITHDRAWN_FEE, &bill);
    let invoices = w.invoices;
    ok(&w.call(
        ASSESSOR,
        invoices,
        "cancelInvoice",
        cat(&[&bill, &[49; 32]]),
    ));
    assert_eq!(w.invoice_status(&bill), INVOICE_CANCELLED);
    let zero = [0u8; 20];
    ok(&w.decide(&decision(&withdrawn, WRITE_OFF, WITHDRAWN_FEE, &zero, 50)));
    let i = w.item(&withdrawn);
    assert_eq!((i.written_off, i.status), (WITHDRAWN_FEE, WRITTEN_OFF));

    // Negative: payment to the cancelled bill, and to the written-off fee.
    let applicant0 = w.aey(APPLICANT);
    let r = w.attach(
        APPLICANT,
        invoices,
        "payInvoiceAey",
        bill.to_vec(),
        WITHDRAWN_FEE,
    );
    refused(&w.invoices_package, invoices, &r, "InvalidState");
    let r = w.pay_item(APPLICANT, &withdrawn, WITHDRAWN_FEE);
    refused(&w.revenue_package, revenue, &r, "InvalidState");
    assert_eq!(w.aey(APPLICANT), applicant0);

    // The totals reconcile: collected = allocated + held + refunded.
    let (assessed, collected, allocated, held_now, refunded, written_off, items) = w.report();
    assert_eq!(assessed, FEE + WITHDRAWN_FEE);
    assert_eq!(collected, FEE);
    assert_eq!(collected, allocated + held_now + refunded);
    assert_eq!(
        (allocated, held_now, refunded, written_off, items),
        (FEE - REFUND, 0, REFUND, WITHDRAWN_FEE, 2)
    );
    assert_eq!(
        w.treasury_balance(&finance) + w.treasury_balance(&authority),
        allocated
    );
}
