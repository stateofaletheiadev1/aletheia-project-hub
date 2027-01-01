//! Arno contract commands: deploy a package, call a routine, show a deployed contract.
//!
//! ```text
//! contract deploy --keystore k.json --package escrow.arnobc [--args HEX] [--attach 1.5 --attach-asset AEY]
//! contract call   --keystore k.json --address <alt:…> --routine fund [--args HEX] [--attach …]
//! contract show   <alt:…>
//! ```
//!
//! `--args` is the routine's arguments after the `Signer`, each in its type's canonical
//! encoding and concatenated (Section 27), as base16. The package is checked with the VM's own
//! verifier before anything is signed, and the contract's address is derived exactly as the
//! chain derives it (deployer, nonce, code hash), so the address printed is the one created.

use std::path::PathBuf;

use aletheia_core::monetary::{
    Attachment, ContractCall, ContractDeploy, MAX_CALL_ARGS, MAX_DEPLOY_PACKAGE, MAX_ROUTINE_NAME,
};
use aletheia_core::{Address, NetworkIdentity, Payload, base16};
use aletheia_wallet::{HttpRpc, Rpc, WalletError, parse_amount};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::registry::{Fees, failed_on_chain, report, submit};
use crate::{checked_network, fail, open_account, out, rows, s};

/// A protocol byte limit as a length; a `u32` always fits in `usize` on supported targets.
fn limit(bytes: u32) -> usize {
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// Coins sent with a deploy or call; the routine receives them as its `Coins of …` argument.
#[derive(Debug, Args)]
pub(crate) struct Attach {
    /// Amount in the asset's units, e.g. 1.5.
    #[arg(long)]
    attach: Option<String>,
    #[arg(long, default_value = "AEY", requires = "attach")]
    attach_asset: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ContractCommand {
    /// Deploy a compiled Arno package (.arnobc) and run its constructor.
    Deploy {
        #[arg(long)]
        keystore: PathBuf,
        #[arg(long)]
        package: PathBuf,
        /// Constructor arguments after the Signer, canonical encoding, base16.
        #[arg(long, default_value = "")]
        args: String,
        #[command(flatten)]
        attach: Attach,
        #[command(flatten)]
        fees: Fees,
    },
    /// Call an entry routine of a deployed contract.
    Call {
        #[arg(long)]
        keystore: PathBuf,
        #[arg(long)]
        address: String,
        #[arg(long)]
        routine: String,
        /// Arguments after the Signer, canonical encoding, base16.
        #[arg(long, default_value = "")]
        args: String,
        #[command(flatten)]
        attach: Attach,
        #[command(flatten)]
        fees: Fees,
    },
    /// A deployed contract: code hash, deployer, Arno version and its routines.
    Show { address: String },
}

/// The argument bytes, refused here when the node would refuse them.
pub(crate) fn call_args(text: &str) -> Result<Vec<u8>, WalletError> {
    let bytes = base16::decode(text.trim())
        .map_err(|e| fail(format!("--args: {} (base16 expected)", e.detail())))?;
    if bytes.len() > limit(MAX_CALL_ARGS) {
        return Err(fail(format!(
            "--args is {} bytes; a call carries at most {MAX_CALL_ARGS}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

fn attachment(attach: &Attach) -> Result<Option<Attachment>, WalletError> {
    let Some(amount) = &attach.attach else {
        return Ok(None);
    };
    let asset = crate::asset(&attach.attach_asset)?;
    let amount = parse_amount(amount, aletheia_wallet::asset_decimals(asset))?;
    if amount == 0 {
        return Err(fail("--attach must be above 0"));
    }
    Ok(Some(Attachment { asset, amount }))
}

/// Reads and verifies a package: the bytes, and its code hash as the chain computes it.
pub(crate) fn package(
    path: &std::path::Path,
) -> Result<(Vec<u8>, aletheia_core::Hash32), WalletError> {
    let bytes =
        std::fs::read(path).map_err(|e| fail(format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() > limit(MAX_DEPLOY_PACKAGE) {
        return Err(fail(format!(
            "{} is {} bytes; a package is at most {MAX_DEPLOY_PACKAGE}",
            path.display(),
            bytes.len()
        )));
    }
    // Any format this VM reads: whether the chain's protocol version accepts the format is the
    // chain's answer, which the simulation before signing reports.
    let verified = aletheia_vm::verify_bytes_with(&bytes, aletheia_vm::package::LATEST_FORMAT)
        .and_then(|p| aletheia_vm::vaults_start_empty(&p).map(|()| p))
        .map_err(|e| {
            fail(format!(
                "{} is not a package the chain accepts: {}",
                path.display(),
                e.detail()
            ))
        })?;
    Ok((bytes, verified.code_hash()))
}

fn contract_address(network: &NetworkIdentity, text: &str) -> Result<Address, WalletError> {
    Address::parse(text, network.network_kind())
        .map_err(|e| fail(format!("--address: {}", e.detail())))
}

pub(crate) async fn contract(
    rpc: &HttpRpc,
    expected: Option<&str>,
    json_out: bool,
    command: ContractCommand,
) -> Result<(), WalletError> {
    let network = checked_network(rpc, expected).await?;
    let kind = network.network_kind();
    match command {
        ContractCommand::Deploy {
            keystore,
            package: path,
            args,
            attach,
            fees,
        } => {
            let (bytes, code_hash) = package(&path)?;
            let args = call_args(&args)?;
            let attach = attachment(&attach)?;
            let account = open_account(&keystore, &network)?;
            let sender = account.address();
            let what = format!(
                "deploy {} (code hash {}, {} bytes)",
                path.display(),
                base16::encode(code_hash.as_bytes()),
                bytes.len()
            );
            let (nonce, shown) = submit(rpc, &account, &fees, json_out, &what, |_| {
                Payload::ContractDeploy(Box::new(ContractDeploy {
                    package: bytes,
                    args,
                    attach,
                }))
            })
            .await?;
            if let Err(error) = failed_on_chain(&shown) {
                report(json_out, &shown);
                return Err(error);
            }
            let address =
                aletheia_crypto::address::contract_account(&network, &sender, nonce, &code_hash)
                    .to_text(kind);
            if json_out {
                out(&serde_json::to_string_pretty(&json!({
                    "address": address,
                    "codeHash": base16::encode(code_hash.as_bytes()),
                    "transaction": shown,
                }))
                .unwrap_or_default());
            } else {
                report(false, &shown);
                out(&rows(&[
                    ("Contract", address),
                    ("Code hash", base16::encode(code_hash.as_bytes())),
                ]));
            }
        }
        ContractCommand::Call {
            keystore,
            address,
            routine,
            args,
            attach,
            fees,
        } => {
            let contract = contract_address(&network, &address)?;
            if routine.is_empty() || routine.len() > limit(MAX_ROUTINE_NAME) {
                return Err(fail(format!("--routine is 1 to {MAX_ROUTINE_NAME} bytes")));
            }
            let args = call_args(&args)?;
            let attach = attachment(&attach)?;
            let account = open_account(&keystore, &network)?;
            let what = format!("call {routine} on {address}");
            let (_, shown) = submit(rpc, &account, &fees, json_out, &what, |_| {
                Payload::ContractCall(Box::new(ContractCall {
                    contract,
                    routine,
                    args,
                    attach,
                }))
            })
            .await?;
            report(json_out, &shown);
            failed_on_chain(&shown)?;
        }
        ContractCommand::Show { address } => {
            contract_address(&network, &address)?;
            let shown = rpc
                .call("getContract", json!({ "address": address }))
                .await?;
            if json_out {
                out(&serde_json::to_string_pretty(&shown).unwrap_or_default());
            } else {
                let routines = shown
                    .get("routines")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|r| format!("{} ({})", s(r, &["name"]), s(r, &["kind"])))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                out(&rows(&[
                    ("Contract", address),
                    ("Code hash", s(&shown, &["codeHash"])),
                    ("Deployer", s(&shown, &["deployer"])),
                    ("Arno version", s(&shown, &["arnoVersion"])),
                    ("Routines", routines),
                ]));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_base16_within_the_call_limit() {
        assert_eq!(call_args("").unwrap(), Vec::<u8>::new());
        assert_eq!(call_args(" 0a0b ").unwrap(), vec![10, 11]);
        assert!(call_args("0x0a").is_err());
        assert!(call_args("abc").is_err());
        let too_long = "00".repeat(limit(MAX_CALL_ARGS) + 1);
        assert!(call_args(&too_long).is_err());
    }

    #[test]
    fn a_package_the_verifier_refuses_is_refused_before_signing() {
        let dir = std::env::temp_dir().join(format!("aletheia-cli-pkg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.arnobc");
        std::fs::write(&path, b"not a package").unwrap();
        let error = package(&path).unwrap_err();
        assert!(
            error.0.contains("not a package the chain accepts"),
            "{}",
            error.0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
