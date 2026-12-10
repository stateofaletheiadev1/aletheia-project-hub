//! Prints the constructor arguments of an ABS platform or service contract as base16, for
//! `aletheia-cli contract deploy --args`. The encodings are `aletheia_abs::constructors`, the
//! ones the deployment tests deploy with.
//!
//! ```text
//! abs-constructor-args <standard> [--network mainnet] [options]
//!   14            --governors A,B,C --threshold M --window BLOCKS --delay BLOCKS
//!   13 15 16 17 21 29  --governors ... --threshold M --window BLOCKS --registry ADDRESS
//!   27            --governors ... --threshold M --window BLOCKS --publishers A,B
//!   28            --council A,B --threshold M --pausers A,B --pauser-threshold M --window BLOCKS
//!   18            --registry ADDRESS
//!   19            --governors ... --threshold M --window BLOCKS --registry ADDRESS
//!                 --treasury ADDRESS --approvers N
//!   6             --name TEXT --fee-bps N [--collector ADDRESS]
//!   11            --name TEXT --payments A,B --resolvers A,B
//!   7 8 9 10 12 20  (no arguments)
//! ```

use std::collections::BTreeMap;
use std::process::ExitCode;

use aletheia_abs::constructors::{self, Address, Governors};
use aletheia_core::{NetworkKind, base16};

struct Options {
    network: NetworkKind,
    values: BTreeMap<String, String>,
}

impl Options {
    fn text(&self, name: &str) -> Result<&str, String> {
        self.values
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("--{name} is required for this standard"))
    }

    fn number<T: core::str::FromStr>(&self, name: &str) -> Result<T, String> {
        self.text(name)?
            .parse()
            .map_err(|_| format!("--{name} must be a whole number in range"))
    }

    fn address_text(&self, text: &str, name: &str) -> Result<Address, String> {
        aletheia_core::Address::parse(text.trim(), self.network)
            .map(|a| *a.as_bytes())
            .map_err(|e| format!("--{name}: {}", e.detail()))
    }

    fn address(&self, name: &str) -> Result<Address, String> {
        self.address_text(self.text(name)?, name)
    }

    fn addresses(&self, name: &str) -> Result<Vec<Address>, String> {
        self.text(name)?
            .split(',')
            .map(|a| self.address_text(a, name))
            .collect()
    }

    fn governors(&self, members: &str) -> Result<Governors, String> {
        Ok(Governors {
            members: self.addresses(members)?,
            threshold: self.number("threshold")?,
            window_blocks: self.number("window")?,
        })
    }
}

fn parse(args: &[String]) -> Result<(u16, Options), String> {
    let (standard, rest) = args.split_first().ok_or(
        "usage: abs-constructor-args <standard> [options] (see the source for each standard)",
    )?;
    let standard: u16 = standard
        .parse()
        .map_err(|_| format!("'{standard}' is not a standard number"))?;
    let mut values = BTreeMap::new();
    let mut items = rest.iter();
    while let Some(flag) = items.next() {
        let name = flag
            .strip_prefix("--")
            .ok_or_else(|| format!("expected an option, found '{flag}'"))?;
        let value = items
            .next()
            .ok_or_else(|| format!("--{name} needs a value"))?;
        if values.insert(name.to_owned(), value.clone()).is_some() {
            return Err(format!("--{name} is given twice"));
        }
    }
    let network = match values.remove("network").as_deref() {
        None | Some("mainnet") => NetworkKind::Mainnet,
        Some("devnet") => NetworkKind::Devnet,
        Some("private-validation") => NetworkKind::PrivateValidation,
        Some(other) => return Err(format!("unknown network '{other}'")),
    };
    Ok((standard, Options { network, values }))
}

fn encode(standard: u16, o: &Options) -> Result<Vec<u8>, String> {
    Ok(match standard {
        14 => constructors::institutional_registry(&o.governors("governors")?, o.number("delay")?),
        13 | 15 | 16 | 17 | 21 | 29 => constructors::governed_with_registry(
            &o.governors("governors")?,
            &o.address("registry")?,
        ),
        27 => constructors::interface_registry(
            &o.governors("governors")?,
            &o.addresses("publishers")?,
        ),
        28 => constructors::upgrade_register(
            &o.addresses("council")?,
            o.number("threshold")?,
            &o.addresses("pausers")?,
            o.number("pauser-threshold")?,
            o.number("window")?,
        ),
        18 => constructors::procurement(&o.address("registry")?),
        19 => constructors::revenue(
            &o.governors("governors")?,
            &o.address("registry")?,
            &o.address("treasury")?,
            o.number("approvers")?,
        ),
        6 => {
            let collector = match o.values.get("collector") {
                Some(text) => o.address_text(text, "collector")?,
                None => [0; 20],
            };
            constructors::payments(o.text("name")?, o.number("fee-bps")?, &collector)
        }
        11 => constructors::refunds(
            o.text("name")?,
            &o.addresses("payments")?,
            &o.addresses("resolvers")?,
        ),
        7 | 8 | 9 | 10 | 12 | 20 => Vec::new(),
        other => {
            return Err(format!(
                "ABS-{other:03} is not a platform or service contract this tool encodes"
            ));
        }
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args).and_then(|(standard, options)| encode(standard, &options)) {
        Ok(bytes) => {
            #[allow(clippy::print_stdout)]
            {
                println!("{}", base16::encode(&bytes));
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("abs-constructor-args: {message}");
            }
            ExitCode::FAILURE
        }
    }
}
