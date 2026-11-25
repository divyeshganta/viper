//! Signed documents: the update manifest (`update-v1.toml`) and the mod store index (`store-v1.toml`).
//!
//! Both are TOML files published next to a detached Ed25519 signature (`<file>.sig`: one 64-byte
//! signature in hex per line). The signature covers the file's exact bytes. The public keys that
//! check them are built into `viper-patch` from `keys/update.pub` (one per line, so the key can be
//! rotated: a release trusting both the old and the new key is signed with the old one, everything
//! after it with the new one); the private keys never enter the repository (`docs/releasing.md`).
//!
//! Against the usual attacks on update systems:
//! * **Forged or changed documents**: the signature is checked over the raw bytes before anything
//!   is parsed, and nothing is used when it doesn't match (no fallback of any kind).
//! * **Substitution**: each document names its `kind` and `format`, so a store index can't pass
//!   for an update manifest, nor a document of a format this program doesn't know for one it does.
//! * **Freeze** (serving an old but validly signed document forever, so new releases and
//!   revocations never arrive): every document `expires`, and an expired one is refused.
//! * **Rollback**: releases install only when newer than what runs; store indexes carry a
//!   `serial` that may never go down (checked by the store).
//! * **Mix-and-match and tampered downloads**: every file a document points at carries its size and
//!   SHA-256, so a download is used only when it is exactly the file that was signed.
//! * **Path tricks**: install paths must stay inside the VIper folder.

use std::path::{Component, Path};

use ed25519_dalek::{Signature, VerifyingKey, PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The trusted release public keys, hex, one per line (`#` comments allowed): `keys/update.pub`.
pub const PUBLIC_KEYS_TEXT: &str = include_str!("../../../keys/update.pub");
/// The document format this program reads. A format change is published under a new file name
/// (`update-v2.toml`), while the old name keeps describing a release whose updater reads the new
/// one, so every installed copy can still update itself.
pub const FORMAT: u32 = 1;

/// `kind` of an update manifest.
pub const KIND_UPDATE: &str = "viper-update";
/// `kind` of a store index.
pub const KIND_STORE: &str = "viper-store";
/// The platform the release packages are built for.
pub const PLATFORM: &str = "windows-x86_64";
/// Largest signed document accepted.
pub const MAX_DOC: u64 = 1 << 20;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return Err("odd number of hex digits".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2).ok_or("not hex")?, 16).map_err(|_| "not hex".to_string()))
        .collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// A public key from its hex form.
pub fn public_key(hex_key: &str) -> Result<VerifyingKey, String> {
    let b: [u8; PUBLIC_KEY_LENGTH] = unhex(hex_key)?
        .try_into()
        .map_err(|_| format!("a public key is {PUBLIC_KEY_LENGTH} bytes"))?;
    VerifyingKey::from_bytes(&b).map_err(|e| format!("bad public key: {e}"))
}

/// Parses a key list: one hex key per line, blank lines and `#` comments ignored.
pub fn parse_keys(text: &str) -> Result<Vec<VerifyingKey>, String> {
    let keys = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(public_key)
        .collect::<Result<Vec<_>, _>>()?;
    if keys.is_empty() {
        return Err("no public key".into());
    }
    Ok(keys)
}

/// The built-in trusted keys.
pub fn release_keys() -> Vec<VerifyingKey> {
    parse_keys(PUBLIC_KEYS_TEXT).expect("keys/update.pub holds valid keys")
}

/// Checks `sig_text` (a `.sig` file: hex signatures, one per line) over `doc`: at least one must be
/// a valid signature by one of `keys`.
pub fn verify(doc: &[u8], sig_text: &[u8], keys: &[VerifyingKey]) -> Result<(), String> {
    let text = std::str::from_utf8(sig_text).map_err(|_| "the signature file is not text")?;
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        any = true;
        let Ok(b) = unhex(line) else { continue };
        let Ok(b) = <[u8; SIGNATURE_LENGTH]>::try_from(b) else { continue };
        let sig = Signature::from_bytes(&b);
        if keys.iter().any(|k| k.verify_strict(doc, &sig).is_ok()) {
            return Ok(());
        }
    }
    Err(if any {
        "the signature does not match: the file was not signed with a VIper release key, or was changed".into()
    } else {
        "the signature file is empty".into()
    })
}

/// Seconds since the Unix epoch, now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn check_header(what: &str, format: u32, expires: u64, now: u64) -> Result<(), String> {
    if format != FORMAT {
        return Err(format!("{what}: format {format}; this VIper reads format {FORMAT}"));
    }
    if now > expires {
        return Err(format!(
            "{what}: expired {} days ago, so it may be an old copy kept from you (or this computer's clock is wrong); nothing installed",
            (now - expires) / 86_400
        ));
    }
    Ok(())
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Where it goes, relative to the VIper folder (the game folder), with `/` separators.
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The user's own file (settings): only written when it doesn't exist yet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
    /// Only updated where it is installed: deleting it (a bundled mod, say) is respected.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `update-v1.toml`: a VIper release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub kind: String,
    pub format: u32,
    /// Unix seconds after which the manifest is refused.
    pub expires: u64,
    pub version: String,
    pub platform: String,
    /// The link ABI of the mods this release links (`viper_layout::ABI_VERSION`).
    pub abi: u32,
    #[serde(default)]
    pub notes: String,
    #[serde(rename = "file")]
    pub files: Vec<FileEntry>,
}

/// One mod in the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreMod {
    /// Short, unique, lower-case name (`a-z`, `0-9`, `-`).
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// The DLL's file name in `mods/`.
    pub file: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The link ABI it was built for.
    pub abi: u32,
    /// Where its source is.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub license: String,
}

/// A mod build that must not run (malicious or badly broken): every copy with this SHA-256 that
/// the store installed is disabled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revoked {
    pub sha256: String,
    pub reason: String,
}

/// `store-v1.toml`: the mod store index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreIndex {
    pub kind: String,
    pub format: u32,
    /// Unix seconds after which the index is refused.
    pub expires: u64,
    /// Grows with every published index; an older one than already seen is refused.
    pub serial: u64,
    #[serde(default, rename = "mod")]
    pub mods: Vec<StoreMod>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked: Vec<Revoked>,
}

/// Parses and checks a signed update manifest, at time `now` (Unix seconds).
pub fn parse_update(doc: &[u8], sig: &[u8], keys: &[VerifyingKey], now: u64) -> Result<UpdateManifest, String> {
    verify(doc, sig, keys)?;
    let m: UpdateManifest = toml::from_str(std::str::from_utf8(doc).map_err(|_| "manifest is not UTF-8")?)
        .map_err(|e| format!("manifest: {e}"))?;
    if m.kind != KIND_UPDATE {
        return Err(format!("manifest: kind is `{}`, expected `{KIND_UPDATE}`", m.kind));
    }
    check_header("manifest", m.format, m.expires, now)?;
    semver::Version::parse(&m.version).map_err(|e| format!("manifest: version {}: {e}", m.version))?;
    let mut seen = std::collections::BTreeSet::new();
    for f in &m.files {
        check_rel_path(&f.path)?;
        check_entry(&f.url, &f.sha256)?;
        if !seen.insert(f.path.to_ascii_lowercase()) {
            return Err(format!("manifest: {} is listed twice", f.path));
        }
    }
    Ok(m)
}

/// Parses and checks a signed store index, at time `now` (Unix seconds).
pub fn parse_store(doc: &[u8], sig: &[u8], keys: &[VerifyingKey], now: u64) -> Result<StoreIndex, String> {
    verify(doc, sig, keys)?;
    let s: StoreIndex =
        toml::from_str(std::str::from_utf8(doc).map_err(|_| "store index is not UTF-8")?).map_err(|e| format!("store index: {e}"))?;
    if s.kind != KIND_STORE {
        return Err(format!("store index: kind is `{}`, expected `{KIND_STORE}`", s.kind));
    }
    check_header("store index", s.format, s.expires, now)?;
    for r in &s.revoked {
        if r.sha256.len() != 64 || unhex(&r.sha256).is_err() {
            return Err(format!("store index: bad revoked sha256 `{}`", r.sha256));
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeSet::new();
    for m in &s.mods {
        if m.id.is_empty() || !m.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(format!("store index: bad mod id `{}`", m.id));
        }
        check_mod_file(&m.file)?;
        semver::Version::parse(&m.version).map_err(|e| format!("store index: {} version {}: {e}", m.id, m.version))?;
        check_entry(&m.url, &m.sha256)?;
        if !ids.insert(m.id.clone()) || !files.insert(m.file.to_ascii_lowercase()) {
            return Err(format!("store index: {} or its file is listed twice", m.id));
        }
    }
    Ok(s)
}

fn check_entry(url: &str, sha: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("{url}: only https URLs are used"));
    }
    if sha.len() != 64 || unhex(sha).is_err() {
        return Err(format!("{url}: bad sha256"));
    }
    Ok(())
}

/// A path inside the VIper folder: relative, `/`-separated, no `..`, no drive or stream names.
pub fn check_rel_path(p: &str) -> Result<(), String> {
    let bad = || Err(format!("refusing the path `{p}`: files must stay inside the VIper folder"));
    if p.is_empty() || p.contains('\\') || p.contains(':') || p.starts_with('/') || p.contains('\0') {
        return bad();
    }
    // Windows drops trailing dots and spaces from names, so `..` hides as `.. ` or `...` too.
    if p.split('/').any(|seg| seg.is_empty() || seg.trim_end_matches(['.', ' ']).is_empty() || seg != seg.trim_end_matches(['.', ' '])) {
        return bad();
    }
    if Path::new(p).components().any(|c| !matches!(c, Component::Normal(_))) {
        return bad();
    }
    // Windows device names, which open a device instead of a file whatever the extension.
    for seg in p.split('/') {
        let stem = seg.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
        if device {
            return bad();
        }
    }
    Ok(())
}

/// A mod's file name: `<name>.dll` with no directory part.
pub fn check_mod_file(f: &str) -> Result<(), String> {
    check_rel_path(f)?;
    if f.contains('/') || !f.to_ascii_lowercase().ends_with(".dll") || f.starts_with('.') {
        return Err(format!("`{f}` is not a mod file name (`name.dll`)"));
    }
    Ok(())
}

/// Whether `candidate` is a newer version than `current` (both semver).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (semver::Version::parse(candidate), semver::Version::parse(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const NOW: u64 = 1_800_000_000;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn keys() -> Vec<VerifyingKey> {
        vec![key().verifying_key()]
    }

    fn sign(doc: &str) -> String {
        hex(&key().sign(doc.as_bytes()).to_bytes())
    }

    const MANIFEST: &str = r#"kind = "viper-update"
format = 1
expires = 1900000000
version = "0.2.0"
platform = "windows-x86_64"
abi = 2

[[file]]
path = "viper.exe"
url = "https://example.invalid/viper.exe"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
size = 3
"#;

    const STORE: &str = "kind = \"viper-store\"\nformat = 1\nexpires = 1900000000\nserial = 1\n";

    #[test]
    fn signed_manifest_parses() {
        let m = parse_update(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), NOW).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.files.len(), 1);
    }

    #[test]
    fn tampering_is_refused() {
        let sig = sign(MANIFEST);
        let changed = MANIFEST.replace("0.2.0", "9.9.9");
        assert!(parse_update(changed.as_bytes(), sig.as_bytes(), &keys(), NOW).is_err());
        let other = SigningKey::from_bytes(&[8u8; 32]).verifying_key();
        assert!(parse_update(MANIFEST.as_bytes(), sig.as_bytes(), &[other], NOW).is_err());
        assert!(parse_update(MANIFEST.as_bytes(), b"", &keys(), NOW).is_err());
        assert!(parse_update(MANIFEST.as_bytes(), b"zz\n", &keys(), NOW).is_err());
    }

    #[test]
    fn any_trusted_key_and_any_signature_line_will_do() {
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let both = [other.verifying_key(), key().verifying_key()];
        let sigs = format!("{}\n{}\n", hex(&other.sign(b"x").to_bytes()), sign(MANIFEST));
        assert!(parse_update(MANIFEST.as_bytes(), sigs.as_bytes(), &both, NOW).is_ok());
        assert!(parse_update(MANIFEST.as_bytes(), sigs.as_bytes(), &keys(), NOW).is_ok());
        assert!(parse_keys("# rotated 2026\n\n").is_err());
        assert_eq!(parse_keys(PUBLIC_KEYS_TEXT).unwrap().len(), release_keys().len());
    }

    #[test]
    fn expired_documents_are_refused() {
        assert!(parse_update(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), 1_900_000_001).is_err());
        assert!(parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), 1_900_000_001).is_err());
    }

    #[test]
    fn unknown_formats_are_refused() {
        let v2 = MANIFEST.replace("format = 1", "format = 2");
        assert!(parse_update(v2.as_bytes(), sign(&v2).as_bytes(), &keys(), NOW).is_err());
    }

    #[test]
    fn a_store_index_is_not_a_manifest() {
        assert!(parse_update(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), NOW).is_err());
        assert!(parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), NOW).is_ok());
        assert!(parse_store(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), NOW).is_err());
    }

    #[test]
    fn paths_stay_inside() {
        for ok in ["viper.exe", "mods/viper_trainer.dll", "console.txt"] {
            assert!(check_rel_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "../x", "/etc/x", "C:/x", "a\\b", "mods/../../x", "a/./b", "x:stream", "", "a//b", "mods/.. ", "x...", "NUL",
            "con.txt", "mods/COM1.dll", "lpt9",
        ] {
            assert!(check_rel_path(bad).is_err(), "{bad}");
        }
        assert!(check_mod_file("a.dll").is_ok());
        assert!(check_mod_file("mods/a.dll").is_err());
        assert!(check_mod_file("a.exe").is_err());
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("junk", "0.1.0"));
    }

    #[test]
    fn built_in_keys_are_valid() {
        assert!(!release_keys().is_empty());
    }
}
