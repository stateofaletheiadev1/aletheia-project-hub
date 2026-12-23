//! Founding Member certificates, issued and checked on AletheiaChain: a local preview of the two
//! pages a customer would use. The register is a throwaway in-process devnet running the real
//! ABS-014 and ABS-016 contracts (see `common/register.rs`); nothing touches Mainnet Beta.
//! NON-PRODUCTION: a preview server with no authentication, bound to localhost only.
//!
//! ```text
//! cargo run -p aletheia-abs --example certificate_portal -- [port]
//! ```
//!
//! - `/issue`  the Founding Register's page: enter a member's name, and the server draws the
//!   certificate (an SVG file with a random serial and its certificate id printed on it), records
//!   the file's BLAKE3 fingerprint with ABS-016 `issueDocument`, and offers the file for download.
//!   Issued certificates can be revoked from the same page.
//! - `/`       the public check: drop a certificate file; the page reads the id printed in it and
//!   asks ABS-016 `verify` whether this exact file is the one issued, and whether it is in force.
//!
//! In this preview the file is sent to the server, which hashes it. A production page hashes the
//! file in the browser and sends only the fingerprint, so the document never leaves the holder.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::print_stdout,
    clippy::print_stderr,
    dead_code
)]

#[path = "common/register.rs"]
mod register;
#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use aletheia_core::base16;
use register::Register;

const INSTITUTION: &str = "State of Aletheia, Founding Register";
const TYPE_CODE: &str = "aletheia.doc.founding-member-certificate";
/// The marker before the certificate id inside a certificate file.
const ID_MARKER: &str = "aletheia-certificate-id:";
const MAX_BODY: usize = 5 * 1024 * 1024;

const ARMS: &[u8] = include_bytes!("../../../../aletheia-explorer/static/brand/arms-360.png");
const VERIFY_PAGE: &str = include_str!("portal/verify.html");
const ISSUE_PAGE: &str = include_str!("portal/issue.html");
const STYLE: &str = include_str!("portal/style.css");

struct Issued {
    id: [u8; 32],
    member_number: String,
    name: String,
    date: String,
    height: u64,
    fingerprint: [u8; 32],
    svg: Vec<u8>,
    revoked: bool,
}

struct Portal {
    register: Register,
    issued: Vec<Issued>,
}

// ------------------------------------------------------------------ certificates

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(
                    ALPHABET[usize::try_from((n >> (18 - 6 * i)) & 63).unwrap()],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn json_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

/// A random serial, so the file's fingerprint cannot be confirmed by guessing its contents
/// (ABS-016, data classification).
fn random_serial() -> String {
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("the OS random source");
    base16::encode(&bytes).to_uppercase()
}

/// Today's date from the system clock, as "23 December 2026". Display only.
fn today() -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = i64::try_from(secs / 86_400).unwrap() + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{day} {} {year}",
        MONTHS[usize::try_from(month - 1).unwrap()]
    )
}

fn certificate_svg(
    name: &str,
    member_number: &str,
    date: &str,
    serial: &str,
    id: &[u8; 32],
) -> Vec<u8> {
    let id_hex = base16::encode(id);
    let (id_a, id_b) = id_hex.split_at(32);
    format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="1123" height="794" viewBox="0 0 1123 794">
<!-- {marker}{id_hex} -->
<title>Founding Member Certificate {member_number}</title>
<rect width="1123" height="794" fill="#F4EEDF"/>
<rect x="28" y="28" width="1067" height="738" fill="none" stroke="#15294A" stroke-width="3"/>
<rect x="40" y="40" width="1043" height="714" fill="none" stroke="#C49A4E" stroke-width="1.5"/>
<image x="501" y="70" width="120" height="120" href="data:image/png;base64,{arms}"/>
<g font-family="Manrope, sans-serif" text-anchor="middle" fill="#15294A">
<text x="561.5" y="232" font-size="15" letter-spacing="5" font-weight="700">SOVEREIGN COVENANT STATE OF ALETHEIA</text>
<text x="561.5" y="292" font-size="40" font-weight="700">Founding Member Certificate</text>
<text x="561.5" y="350" font-size="17">This certifies that</text>
<text x="561.5" y="412" font-size="38" font-weight="600">{name}</text>
<line x1="311" y1="436" x2="812" y2="436" stroke="#C49A4E" stroke-width="1.5"/>
<text x="561.5" y="476" font-size="17">is entered in the Founding Register of Aletheia as Founding Member {member_number}</text>
<text x="561.5" y="502" font-size="17">on {date}.</text>
<text x="561.5" y="566" font-size="13" fill="#2F6B4F" font-weight="700" letter-spacing="2">RECORDED ON ALETHEIACHAIN</text>
<text x="561.5" y="590" font-size="12.5">Certificate ID</text>
<text x="561.5" y="610" font-size="12.5" font-family="monospace">{id_a}</text>
<text x="561.5" y="628" font-size="12.5" font-family="monospace">{id_b}</text>
<text x="561.5" y="668" font-size="13">Check this certificate: drop this file on the Aletheia verification page.</text>
<text x="561.5" y="720" font-size="11" fill="#5b6475">Serial {serial} · A record of founding membership. It is not citizenship, a passport, a security or a token.</text>
</g>
</svg>
"##,
        marker = ID_MARKER,
        arms = base64(ARMS),
        name = xml_escape(name),
    )
    .into_bytes()
}

/// The certificate id printed in a file after `ID_MARKER`, if any.
fn id_in(bytes: &[u8]) -> Option<[u8; 32]> {
    let marker = ID_MARKER.as_bytes();
    let at = bytes.windows(marker.len()).position(|w| w == marker)? + marker.len();
    let hex = std::str::from_utf8(bytes.get(at..at + 64)?).ok()?;
    base16::decode(hex).ok()?.try_into().ok()
}

// ------------------------------------------------------------------ API

impl Portal {
    fn issue(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err("Enter the member's name (at most 80 characters).".to_owned());
        }
        let n = self.issued.len() + 1;
        let member_number = format!("FM-{:05}", n);
        let file_number = format!("SOA/FR/{member_number}");
        let date = today();
        let id = self.register.document_id(&file_number);
        let svg = certificate_svg(name, &member_number, &date, &random_serial(), &id);
        let fingerprint = *blake3::hash(&svg).as_bytes();
        let (issued_id, height) = self.register.issue(&file_number, TYPE_CODE, &fingerprint);
        assert_eq!(
            issued_id, id,
            "the id printed on the certificate is the one issued"
        );
        self.issued.push(Issued {
            id,
            member_number,
            name: name.to_owned(),
            date,
            height,
            fingerprint,
            svg,
            revoked: false,
        });
        Ok(self.issued_json(self.issued.len() - 1))
    }

    fn issued_json(&self, i: usize) -> String {
        let c = &self.issued[i];
        format!(
            r#"{{"id":"{}","memberNumber":"{}","name":"{}","date":"{}","height":{},"fingerprint":"{}","revoked":{},"download":"/certificate/{}.svg"}}"#,
            base16::encode(&c.id),
            c.member_number,
            json_escape(&c.name),
            c.date,
            c.height,
            base16::encode(&c.fingerprint),
            c.revoked,
            base16::encode(&c.id),
        )
    }

    fn list(&self) -> String {
        let items: Vec<String> = (0..self.issued.len())
            .rev()
            .map(|i| self.issued_json(i))
            .collect();
        format!(
            r#"{{"institution":"{}","registry":"{}","documents":"{}","issued":[{}]}}"#,
            INSTITUTION,
            self.register.address_text(&self.register.registry),
            self.register.address_text(&self.register.documents),
            items.join(",")
        )
    }

    fn revoke(&mut self, id_text: &str) -> Result<String, String> {
        let id = parse_id(id_text)?;
        let i = self
            .issued
            .iter()
            .position(|c| c.id == id)
            .ok_or("No certificate with that ID was issued here.")?;
        if self.issued[i].revoked {
            return Err("That certificate is already revoked.".to_owned());
        }
        self.register.revoke(&id);
        self.issued[i].revoked = true;
        Ok(self.issued_json(i))
    }

    fn verify(&self, id_text: &str, file: &[u8]) -> Result<String, String> {
        if file.is_empty() {
            return Err("Choose a certificate file to check.".to_owned());
        }
        let id = if id_text.trim().is_empty() {
            id_in(file).ok_or(
                "This file has no Aletheia certificate ID in it. Enter the ID printed on the certificate.",
            )?
        } else {
            parse_id(id_text)?
        };
        let fingerprint = *blake3::hash(file).as_bytes();
        let Some(v) = self.register.verify(&id, &fingerprint) else {
            return Ok(format!(
                r#"{{"outcome":"unknown","id":"{}","fingerprint":"{}"}}"#,
                base16::encode(&id),
                base16::encode(&fingerprint)
            ));
        };
        let outcome = if v.valid {
            "genuine"
        } else if v.status_name() == "Valid" {
            "mismatch"
        } else {
            "not-in-force"
        };
        let holder = self.issued.iter().find(|c| c.id == id);
        Ok(format!(
            r#"{{"outcome":"{outcome}","status":"{}","issuer":"{}","version":{},"id":"{}","fingerprint":"{}","memberNumber":"{}","issuedAtHeight":{},"documents":"{}"}}"#,
            v.status_name(),
            json_escape(self.register.issuer_name(&v.issuer)),
            v.revision,
            base16::encode(&id),
            base16::encode(&fingerprint),
            holder.map_or("", |c| c.member_number.as_str()),
            holder.map_or(0, |c| c.height),
            self.register.address_text(&self.register.documents),
        ))
    }
}

fn parse_id(text: &str) -> Result<[u8; 32], String> {
    base16::decode(text.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| "A certificate ID is 64 characters, 0-9 and a-f.".to_owned())
}

// ------------------------------------------------------------------ HTTP

struct Request {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(
                    std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""),
                    16,
                ) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().ok()?;
        }
    }
    if length > MAX_BODY {
        return None;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let (path, query_text) = target.split_once('?').unwrap_or((&target, ""));
    let query = query_text
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    Some(Request {
        method,
        path: path.to_owned(),
        query,
        body,
    })
}

fn respond(mut stream: TcpStream, status: &str, content_type: &str, extra: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn json_result(stream: TcpStream, result: Result<String, String>) {
    match result {
        Ok(json) => respond(stream, "200 OK", "application/json", "", json.as_bytes()),
        Err(message) => respond(
            stream,
            "400 Bad Request",
            "application/json",
            "",
            format!(r#"{{"error":"{}"}}"#, json_escape(&message)).as_bytes(),
        ),
    }
}

fn page(template: &str) -> Vec<u8> {
    template.replace("{{STYLE}}", STYLE).into_bytes()
}

fn handle(portal: &mut Portal, stream: TcpStream) {
    let Some(req) = read_request(&stream) else {
        respond(stream, "400 Bad Request", "text/plain", "", b"bad request");
        return;
    };
    let q = |k: &str| req.query.get(k).cloned().unwrap_or_default();
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => respond(
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            "",
            &page(VERIFY_PAGE),
        ),
        ("GET", "/issue") => respond(
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            "",
            &page(ISSUE_PAGE),
        ),
        ("GET", "/arms.png") => respond(stream, "200 OK", "image/png", "", ARMS),
        ("GET", "/api/issued") => respond(
            stream,
            "200 OK",
            "application/json",
            "",
            portal.list().as_bytes(),
        ),
        ("POST", "/api/issue") => {
            let result = portal.issue(&q("name"));
            json_result(stream, result);
        }
        ("POST", "/api/revoke") => {
            let result = portal.revoke(&q("id"));
            json_result(stream, result);
        }
        ("POST", "/api/verify") => {
            let result = portal.verify(&q("id"), &req.body);
            json_result(stream, result);
        }
        ("GET", path) if path.starts_with("/certificate/") => {
            let id = path
                .trim_start_matches("/certificate/")
                .trim_end_matches(".svg");
            match parse_id(id)
                .ok()
                .and_then(|id| portal.issued.iter().find(|c| c.id == id))
            {
                Some(c) => {
                    let disposition = format!(
                        "Content-Disposition: attachment; filename=\"aletheia-founding-member-{}.svg\"\r\n",
                        c.member_number
                    );
                    respond(stream, "200 OK", "image/svg+xml", &disposition, &c.svg);
                }
                None => respond(
                    stream,
                    "404 Not Found",
                    "text/plain",
                    "",
                    b"no such certificate",
                ),
            }
        }
        _ => respond(stream, "404 Not Found", "text/plain", "", b"not found"),
    }
}

fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8088);
    eprintln!(
        "Starting a local test chain with the Institutional Registry and Document Register..."
    );
    let register = Register::new(INSTITUTION, "SOA-FR");
    eprintln!(
        "Document Register at {} (local test chain, not Mainnet Beta)",
        register.address_text(&register.documents)
    );
    let mut portal = Portal {
        register,
        issued: Vec::new(),
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("the port is free");
    eprintln!("Verify page:  http://127.0.0.1:{port}/");
    eprintln!("Issuing page: http://127.0.0.1:{port}/issue");
    for stream in listener.incoming().flatten() {
        handle(&mut portal, stream);
    }
}
