//! The platform and service deployment, end to end on a devnet: the 19 contracts deployed in
//! dependency order with the constructor arguments `aletheia_abs::constructors` encodes, each
//! answering `absInfo` with its standard before anything is built on it (ABS-030 rule 1 for
//! fixed targets). The fees stay inside the deployer's budget.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

mod support;

use aletheia_abs::constructors::{self, Governors};
use aletheia_core::monetary::ContractDeploy;
use aletheia_core::{Address, Payload};
use aletheia_execution::ReceiptStatus;
use aletheia_test_harness::Devnet;
use aletheia_vm::Package;
use support::{DEPLOYER, submit, upgraded, view};

/// The deployer's budget on Mainnet Beta, in EU (1 EU costs one ALnT base unit).
const BUDGET_EU: u64 = 20_000_000;

struct Deployed {
    address: Address,
    eu: u64,
}

fn deploy(net: &mut Devnet, path: &str, args: Vec<u8>) -> Deployed {
    let bytes = aletheia_abs::compile("contract.arno", &support::source(path)).unwrap();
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
    assert_eq!(r.status, ReceiptStatus::Success, "{path}: {r:?}");
    let address = aletheia_crypto::address::contract_account(
        &net.network,
        &net.address(DEPLOYER),
        nonce,
        &package.code_hash(),
    );
    Deployed {
        address,
        eu: r.eu_used,
    }
}

/// The standard number `absInfo` reports: the record's first field.
fn standard(net: &Devnet, at: &Deployed) -> u16 {
    let info = view(net, at.address, "absInfo", Vec::new());
    u16::from_le_bytes([info[0], info[1]])
}

#[test]
fn the_platform_and_service_contracts_deploy_in_order_within_the_budget() {
    let mut net = upgraded(4);
    let members: Vec<[u8; 20]> = (1..=3).map(|i| *net.address(i).as_bytes()).collect();
    let g = Governors {
        members: members.clone(),
        threshold: 2,
        window_blocks: 172_800,
    };
    let zero = [0u8; 20];
    let mut all = Vec::new();
    let mut put = |net: &mut Devnet, n: u16, path: &str, args: Vec<u8>| {
        let d = deploy(net, path, args);
        assert_eq!(standard(net, &d), n, "{path} reports its standard");
        all.push((n, d.eu));
        d.address
    };

    let s = "contracts/standards";
    let registry = put(
        &mut net,
        14,
        &format!("{s}/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno"),
        constructors::institutional_registry(&g, 345_600),
    );
    let reg = *registry.as_bytes();
    put(
        &mut net,
        27,
        &format!("{s}/abs-027-interface-registry/Abs027InterfaceRegistry.arno"),
        constructors::interface_registry(&g, &members),
    );
    for (n, path) in [
        (
            29,
            "abs-029-oracle-attestation/Abs029OracleAttestation.arno",
        ),
        (
            15,
            "abs-015-authority-permission/Abs015AuthorityPermission.arno",
        ),
    ] {
        put(
            &mut net,
            n,
            &format!("{s}/{path}"),
            constructors::governed_with_registry(&g, &reg),
        );
    }
    put(
        &mut net,
        28,
        &format!("{s}/abs-028-contract-upgrade/Abs028ContractUpgrade.arno"),
        constructors::upgrade_register(&members, 2, &members, 2, 172_800),
    );
    for (n, path) in [
        (
            13,
            "abs-013-government-identity/Abs013GovernmentIdentity.arno",
        ),
        (
            16,
            "abs-016-government-document/Abs016GovernmentDocument.arno",
        ),
    ] {
        put(
            &mut net,
            n,
            &format!("{s}/{path}"),
            constructors::governed_with_registry(&g, &reg),
        );
    }
    let treasury = put(
        &mut net,
        17,
        &format!("{s}/abs-017-public-treasury/Abs017Treasury.arno"),
        constructors::governed_with_registry(&g, &reg),
    );
    put(
        &mut net,
        18,
        &format!("{s}/abs-018-public-procurement/Abs018Procurement.arno"),
        constructors::procurement(&reg),
    );
    put(
        &mut net,
        19,
        &format!("{s}/abs-019-government-revenue/Abs019Revenue.arno"),
        constructors::revenue(&g, &reg, treasury.as_bytes(), 2),
    );
    let disputes = put(
        &mut net,
        21,
        &format!("{s}/abs-021-dispute-resolution/Abs021Disputes.arno"),
        constructors::governed_with_registry(&g, &reg),
    );
    let payments = put(
        &mut net,
        6,
        &format!("{s}/abs-006-universal-payment/Abs006Payments.arno"),
        constructors::payments("Aletheia Payments", 0, &zero),
    );
    for (n, path) in [
        (7, "abs-007-universal-escrow/Abs007Escrow.arno"),
        (
            8,
            "abs-008-conditional-payment/Abs008ConditionalPayment.arno",
        ),
        (9, "abs-009-multi-party-settlement/Abs009Settlement.arno"),
        (10, "abs-010-invoice/Abs010Invoices.arno"),
    ] {
        put(&mut net, n, &format!("{s}/{path}"), Vec::new());
    }
    put(
        &mut net,
        11,
        &format!("{s}/abs-011-refund/Abs011Refunds.arno"),
        constructors::refunds(
            "Aletheia Refunds",
            &[*payments.as_bytes()],
            &[*disputes.as_bytes()],
        ),
    );
    for (n, path) in [
        (12, "abs-012-recurring-payment/Abs012Mandates.arno"),
        (20, "abs-020-digital-agreement/Abs020Agreement.arno"),
    ] {
        put(&mut net, n, &format!("{s}/{path}"), Vec::new());
    }

    assert_eq!(all.len(), 19);
    let total: u64 = all.iter().map(|(_, eu)| eu).sum();
    assert!(
        total < BUDGET_EU,
        "the deployment uses {total} EU, over the {BUDGET_EU} EU budget: {all:?}"
    );
}

/// The command-line tool prints exactly the encodings deployed above, from `alt:` addresses.
#[test]
fn the_constructor_args_tool_prints_the_deployed_encodings() {
    let net = upgraded(4);
    let text: Vec<String> = (1..=3)
        .map(|i| net.address(i).to_text(aletheia_core::NetworkKind::Devnet))
        .collect();
    let members: Vec<[u8; 20]> = (1..=3).map(|i| *net.address(i).as_bytes()).collect();
    let run = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_abs-constructor-args"))
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap().trim().to_owned(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let list = text.join(",");
    let (ok, out, err) = run(&[
        "14",
        "--network",
        "devnet",
        "--governors",
        &list,
        "--threshold",
        "2",
        "--window",
        "172800",
        "--delay",
        "345600",
    ]);
    assert!(ok, "{err}");
    let g = Governors {
        members: members.clone(),
        threshold: 2,
        window_blocks: 172_800,
    };
    assert_eq!(
        out,
        aletheia_core::base16::encode(&constructors::institutional_registry(&g, 345_600))
    );
    let (ok, out, err) = run(&[
        "11",
        "--network",
        "devnet",
        "--name",
        "Aletheia Refunds",
        "--payments",
        &text[0],
        "--resolvers",
        &text[1],
    ]);
    assert!(ok, "{err}");
    assert_eq!(
        out,
        aletheia_core::base16::encode(&constructors::refunds(
            "Aletheia Refunds",
            &[members[0]],
            &[members[1]]
        ))
    );
    // A missing option and a standard it does not encode are refused, with the reason.
    let (ok, _, err) = run(&["14", "--network", "devnet", "--governors", &list]);
    assert!(!ok && err.contains("--threshold is required"), "{err}");
    let (ok, _, err) = run(&["1"]);
    assert!(
        !ok && err.contains("not a platform or service contract"),
        "{err}"
    );
}
