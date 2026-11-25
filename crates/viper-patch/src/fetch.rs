//! Downloads, through the `curl` that ships with Windows 10 and later (and with macOS and most
//! Linux systems). Nothing downloaded is trusted for what the transport says: signed documents are
//! checked against the release key and files against the SHA-256 the signed document gives.

use std::path::Path;
use std::process::Command;

use crate::signed::sha256_hex;

/// Downloads `url` (https only) into memory, refusing more than `max` bytes. The limit holds
/// while the data arrives (a server that never stops sending can't fill memory or disk), and a
/// transfer that stalls (under 1 KiB/s for 30 s) is abandoned.
pub fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::process::Stdio;
    if !url.starts_with("https://") {
        return Err(format!("{url}: only https URLs are fetched"));
    }
    let mut child = Command::new(curl())
        .args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "5"])
        .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
        .args(["--connect-timeout", "15", "--max-time", "900", "--retry", "2"])
        .args(["--speed-limit", "1024", "--speed-time", "30"])
        .args(["--max-filesize", &max.to_string()])
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run curl ({e}); it comes with Windows 10 and later"))?;
    let mut out = Vec::new();
    let mut stdout = child.stdout.take().expect("piped");
    let read = (&mut stdout).take(max + 1).read_to_end(&mut out);
    if out.len() as u64 > max {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{url}: larger than {max} bytes; refusing it"));
    }
    drop(stdout);
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| format!("curl: {e}"))?;
    read.map_err(|e| format!("download of {url} failed: {e}"))?;
    if !status.success() {
        return Err(format!("download of {url} failed: {}", err.trim()));
    }
    Ok(out)
}

/// Downloads a file that must be exactly `size` bytes with SHA-256 `sha256`.
pub fn get_checked(url: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let data = get(url, size)?;
    if data.len() as u64 != size || !sha256_hex(&data).eq_ignore_ascii_case(sha256) {
        return Err(format!("{url}: the download is not the file that was signed (size or SHA-256 differs)"));
    }
    Ok(data)
}

fn curl() -> std::ffi::OsString {
    // Windows' own copy, so a curl.exe dropped into the game folder is never the one that runs.
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = Path::new(&root).join("System32").join("curl.exe");
            if p.exists() {
                return p.into_os_string();
            }
        }
    }
    "curl".into()
}

/// Writes `data` to `path` through a temporary file beside it, so a failure never leaves half a
/// file. Creates the parent folder.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".download");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, data).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}
