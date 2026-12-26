//! `oryxis-plugin-signer`, sign a plugin binary with the Ed25519
//! plugin-signing key and compute the SHA-256 the manifest needs.
//!
//! Two subcommands:
//!
//! - `keygen` generates a fresh ed25519 keypair. Use this once to
//!   produce the production keypair; bake the public half into
//!   `oryxis-app::plugins::verify::PROD_PUBKEY` and store the
//!   private half in the CI secret `ORYXIS_SIGNING_KEY`.
//! - `sign <binary>` signs a binary and prints the SHA-256, the
//!   base64 Ed25519 signature, and the size in bytes, the three
//!   fields the plugin manifest needs. The signing key comes from
//!   `ORYXIS_SIGNING_KEY` (32-byte hex) by default; pass `--dev`
//!   to sign with the committed development seed instead (accepted
//!   only by debug builds of the app). With `--product`, `--version`
//!   and `--target` it also prints the release signature, which says
//!   what the binary was published as
//!   (`oryxis_plugin_protocol::release`). `--already <file>` is for a
//!   binary published before release signatures existed: it signs only
//!   if `<file>` holds our signature over those very bytes.

use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey};
use sha2::{Digest, Sha256};

use oryxis_plugin_protocol::{ReleaseClaim, DEV_PLUGIN_SIGNING_SEED};

const USAGE: &str = "\
usage:
  oryxis-plugin-signer keygen
  oryxis-plugin-signer sign <binary> [--dev]
      [--product <name> --version <version> --target <target>]
      [--already <signature file>]

`sign` reads the signing key from the ORYXIS_SIGNING_KEY environment
variable (32 bytes hex, 64 chars). Pass --dev to use the committed
development seed instead; the dev key is only accepted by debug
builds of the app.";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let Some(cmd) = args.get(1) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match cmd.as_str() {
        "keygen" => {
            keygen();
            ExitCode::SUCCESS
        }
        "sign" => match sign(&args[2..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("unknown subcommand: {cmd}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Generate a fresh production keypair and print both halves so the
/// caller can bake the public half + store the private half in CI.
fn keygen() {
    // ed25519-dalek 3 takes an RNG implementing rand_core 0.10's
    // `CryptoRng`, which `rand 0.8`'s `OsRng` is not. `generate` is just
    // `fill_bytes` into a 32-byte secret followed by `from_bytes`, so the
    // seed is taken straight from the OS instead, same entropy without
    // dragging a second `rand` line in for one call.
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).expect("OS RNG unavailable");
    let sk = SigningKey::from_bytes(&secret);
    let pk = sk.verifying_key();
    println!("# Fresh ed25519 plugin-signing keypair.");
    println!("#");
    println!("# Bake the public half into PROD_PUBKEY in");
    println!("# crates/oryxis-app/src/plugins/verify.rs:");
    println!("public_hex   = {}", hex(&pk.to_bytes()));
    println!("public_bytes = {}", rust_array(&pk.to_bytes()));
    println!("#");
    println!("# Store the private half in the ORYXIS_SIGNING_KEY CI secret.");
    println!("# Keep it OUT of source control.");
    println!("private_hex  = {}", hex(&sk.to_bytes()));
}

fn sign(args: &[String]) -> Result<(), String> {
    let Some(binary) = args.first() else {
        return Err("missing <binary> argument".into());
    };
    let options = Options::parse(&args[1..])?;
    let dev = options.dev;

    let sk = if dev {
        SigningKey::from_bytes(&DEV_PLUGIN_SIGNING_SEED)
    } else {
        let key_hex = env::var("ORYXIS_SIGNING_KEY").map_err(|_| {
            "ORYXIS_SIGNING_KEY not set; pass --dev to sign with the development seed".to_string()
        })?;
        let bytes = decode_hex(&key_hex)
            .ok_or_else(|| "ORYXIS_SIGNING_KEY must be hex (only 0-9 a-f)".to_string())?;
        if bytes.len() != 32 {
            return Err(format!(
                "ORYXIS_SIGNING_KEY: expected 32 bytes, got {}",
                bytes.len()
            ));
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&bytes);
        SigningKey::from_bytes(&seed)
    };

    let path = Path::new(binary);
    let data = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if let Some(file) = &options.already {
        let signature = fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
        already_signed(&sk, &data, &signature).map_err(|e| format!("{file}: {e}"))?;
    }
    let signature = sk.sign(&data);
    let digest = Sha256::digest(&data);
    let release = options.release_signature(&sk, &hex(&digest))?;

    // Three fields the manifest needs, one per line so a workflow can
    // grep them out without parsing.
    println!("sha256        = {}", hex(&digest));
    println!("signature_b64 = {}", STANDARD.encode(signature.to_bytes()));
    println!("size          = {}", data.len());
    if let Some(release) = release {
        println!("release_b64   = {release}");
    }
    Ok(())
}

/// What follows the binary on a `sign` command line.
#[derive(Debug, Default)]
struct Options {
    dev: bool,
    product: Option<String>,
    version: Option<String>,
    target: Option<String>,
    already: Option<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut out = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let slot = match arg.as_str() {
                "--dev" => {
                    out.dev = true;
                    continue;
                }
                "--product" => &mut out.product,
                "--version" => &mut out.version,
                "--target" => &mut out.target,
                "--already" => &mut out.already,
                other => return Err(format!("unknown argument: {other}")),
            };
            *slot = Some(args.next().ok_or_else(|| format!("{arg} takes a value"))?.clone());
        }
        Ok(out)
    }

    /// The release signature for a binary hashing to `sha256`, if one was
    /// asked for. Naming only part of the release is an error: a workflow
    /// that lost a variable must not publish without the signature.
    fn release_signature(&self, sk: &SigningKey, sha256: &str) -> Result<Option<String>, String> {
        let (product, version, target) = match (&self.product, &self.version, &self.target) {
            (None, None, None) => return Ok(None),
            (Some(p), Some(v), Some(t)) => (p, v, t),
            _ => return Err("--product, --version and --target go together".into()),
        };
        let claim = ReleaseClaim { product, version, target, sha256 };
        let bytes = claim.signed_bytes().ok_or_else(|| format!("not a release name: {claim:?}"))?;
        Ok(Some(STANDARD.encode(sk.sign(&bytes).to_bytes())))
    }
}

/// Check that `signature` is this key's own over `data`.
fn already_signed(sk: &SigningKey, data: &[u8], signature: &str) -> Result<(), String> {
    let bytes = STANDARD.decode(signature.trim()).map_err(|e| format!("not base64: {e}"))?;
    let signature = Signature::from_slice(&bytes).map_err(|e| format!("not a signature: {e}"))?;
    sk.verifying_key()
        .verify_strict(data, &signature)
        .map_err(|_| "not our signature over this binary".to_string())
}

/// Lowercase hex encoding, rolled by hand to avoid a `hex` crate dep.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Render `bytes` as a Rust array literal `[0xAA, 0xBB, ...]` for
/// pasting straight into a `const [u8; 32]`.
fn rust_array(bytes: &[u8]) -> String {
    let mut s = String::from("[");
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&format!("0x{b:02x}"));
    }
    s.push(']');
    s
}

/// Decode lowercase or uppercase hex into raw bytes. `None` on any
/// invalid character or odd length.
fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_release_is_signed_whole_or_not_at_all() {
        let sk = SigningKey::from_bytes(&DEV_PLUGIN_SIGNING_SEED);
        let sha256 = "ab".repeat(32);
        let sign = |args: &[&str]| options(args)?.release_signature(&sk, &sha256);
        assert_eq!(sign(&["--dev"]), Ok(None));
        assert!(sign(&["--product", "aws", "--version", "1.0.0"]).is_err());
        // An empty workflow variable.
        assert!(sign(&["--product", "aws", "--version", "", "--target", "linux-x86_64"]).is_err());
        assert!(options(&["--version"]).is_err());
        assert!(options(&["--verison", "1"]).is_err());

        let signature =
            sign(&["--product", "aws", "--version", "1.0.0", "--target", "linux-x86_64"]).unwrap().unwrap();
        let claim = ReleaseClaim { product: "aws", version: "1.0.0", target: "linux-x86_64", sha256: &sha256 };
        assert_eq!(already_signed(&sk, &claim.signed_bytes().unwrap(), &signature), Ok(()));
        let newer = ReleaseClaim { version: "2.0.0", ..claim };
        assert!(already_signed(&sk, &newer.signed_bytes().unwrap(), &signature).is_err());
    }

    #[test]
    fn only_our_own_signature_counts_as_already_signed() {
        let sk = SigningKey::from_bytes(&DEV_PLUGIN_SIGNING_SEED);
        let ours = STANDARD.encode(sk.sign(b"binary").to_bytes());
        assert_eq!(already_signed(&sk, b"binary", &format!("{ours}\n")), Ok(()));
        assert!(already_signed(&sk, b"changed", &ours).is_err());
        let theirs = STANDARD.encode(SigningKey::from_bytes(&[9; 32]).sign(b"binary").to_bytes());
        assert!(already_signed(&sk, b"binary", &theirs).is_err());
        assert!(already_signed(&sk, b"binary", "").is_err());
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(hex(&[0xab, 0x10, 0x00, 0xff]), "ab1000ff");
        assert_eq!(decode_hex("ab1000ff"), Some(vec![0xab, 0x10, 0x00, 0xff]));
        assert_eq!(decode_hex(""), Some(vec![]));
    }

    #[test]
    fn decode_hex_rejects_garbage() {
        assert!(decode_hex("xyz").is_none()); // non-hex chars
        assert!(decode_hex("abc").is_none()); // odd length
    }

    #[test]
    fn rust_array_format() {
        assert_eq!(rust_array(&[0x01, 0xff]), "[0x01, 0xff]");
        assert_eq!(rust_array(&[]), "[]");
    }
}
