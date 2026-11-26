//! The report "Open log" shows after a problem: everything needed to understand it, in one file a
//! player can send as is. This PC (Windows, CPU, memory, each graphics adapter with its driver
//! version), the VIctory settings the game ran with, how far the shader warm-up got (the
//! pipelines that crashed or stalled the driver), VIctory's crash report, and the launcher's log.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// At most this much of each log goes into the report (its end).
const TAIL: usize = 64 * 1024;

/// `YYYY-MM-DD HH:MM:SS UTC` for now.
pub fn utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Writes the report next to the launcher's log and returns its path.
pub fn write(outcome: &str, since: SystemTime, launcher_log: &Path) -> PathBuf {
    let path = launcher_log.with_file_name("report.txt");
    let mut r = String::new();
    let _ = writeln!(r, "VIper report: send this whole file when asking for help.");
    let _ = writeln!(r, "VIper {}, VIctory: cool_fox {}", env!("CARGO_PKG_VERSION"), crate::COOL_FOX_REV);
    let _ = writeln!(r, "Written {}", utc_now());
    let _ = writeln!(r, "\n== What happened\n{outcome}");

    let _ = writeln!(r, "\n== This PC");
    let _ = writeln!(r, "Windows: {}", windows_version());
    let _ = writeln!(r, "CPU: {}", reg_str(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_else(|| "?".into()).trim());
    let ram = crate::system::ram_gib().map_or("?".into(), |g| format!("{g} GB"));
    let commit = crate::system::commit_gib().map_or("?".into(), |(free, total)| format!("{free} of {total} GB free"));
    let _ = writeln!(r, "Memory: {ram} RAM; RAM plus paging file: {commit}");
    for (i, a) in crate::system::adapters().iter().enumerate() {
        let vendor = match a.vendor {
            0x1002 => "AMD",
            0x10DE => "NVIDIA",
            0x8086 => "Intel",
            _ => "other",
        };
        let _ = writeln!(
            r,
            "Graphics {i}: {} ({vendor} {:#06x}), {} MB, driver {}{}",
            a.name,
            a.vendor,
            a.dedicated_mb,
            a.driver.as_deref().unwrap_or("?"),
            if i == 0 { "  <- the game uses this one" } else { "" }
        );
    }

    let _ = writeln!(r, "\n== VIctory settings");
    let _ = writeln!(r, "Preset: cool_fox pareto-residency (VIper's defaults)");
    let mut own: Vec<(String, String)> = std::env::vars().filter(|(k, _)| k.starts_with("VICTORY_") || k.starts_with("VIPER_")).collect();
    own.sort();
    if own.is_empty() {
        let _ = writeln!(r, "Set by the player: none");
    }
    for (k, v) in own {
        let _ = writeln!(r, "Set by the player: {k}={v}");
    }

    let _ = writeln!(r, "\n== Shader warm-up");
    match crate::tuned::default_cache_dir() {
        None => {
            let _ = writeln!(r, "cache folder: unknown");
        }
        Some(cache) => {
            let _ = writeln!(r, "cache folder: {}", cache.display());
            let marker = std::fs::read_to_string(cache.join("viper-warm.txt")).unwrap_or_default();
            let _ = writeln!(
                r,
                "finished for this build: {} (marker: {:?}, this build: {:?})",
                if crate::warm::needed() { "no" } else { "yes" },
                marker.trim(),
                crate::warm::build_tag()
            );
            let p = cache.join("pipelines");
            let count = |f: &str| std::fs::read_to_string(p.join(f)).map_or(0, |t| t.lines().count());
            let _ = writeln!(r, "pipelines made ahead: {} (warm-done.txt)", count("warm-done.txt"));
            section(&mut r, "pipelines that crashed or stalled the driver (warm-bad.txt)", &p.join("warm-bad.txt"));
            section(&mut r, "slow pipelines (slow-pipelines.txt)", &p.join("slow-pipelines.txt"));
        }
    }

    let _ = writeln!(r, "\n== VIctory crash report");
    match crate::system::newest_crash_log(since) {
        Some((p, tail)) => {
            let _ = writeln!(r, "{}:\n{tail}", p.display());
        }
        None => {
            let _ = writeln!(r, "none written by this start");
        }
    }
    for p in newest_crash_files(since) {
        section(&mut r, "crash detail", &p);
    }

    let _ = writeln!(r, "\n== Launcher log ({})", launcher_log.display());
    r.push_str(&launcher_log_summary(launcher_log));

    let _ = std::fs::write(&path, r);
    crate::ui::log_line(&format!("report written: {}", path.display()));
    path
}

/// `== title` then the end of `file`, or a note that it isn't there.
fn section(r: &mut String, title: &str, file: &Path) {
    match std::fs::read(file) {
        Ok(b) if !b.is_empty() => {
            let tail = &b[b.len().saturating_sub(TAIL)..];
            let _ = writeln!(r, "-- {title}, {}:\n{}", file.display(), String::from_utf8_lossy(tail).trim_end());
        }
        Ok(_) => {
            let _ = writeln!(r, "-- {title}: empty");
        }
        Err(_) => {
            let _ = writeln!(r, "-- {title}: none");
        }
    }
}

/// VIctory's per-crash files (`data\<title>\temp\victory-*.crash.log`) written since `since`.
fn newest_crash_files(since: SystemTime) -> Vec<PathBuf> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return Vec::new() };
    let data = PathBuf::from(local).join("victory").join("data");
    let mut out: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|title| std::fs::read_dir(title.path().join("temp")).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log") && p.to_string_lossy().contains("crash"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .filter(|(t, _)| *t >= since)
        .collect();
    out.sort();
    out.into_iter().rev().take(2).map(|(_, p)| p).collect()
}

/// The launcher's log with VIctory's repeated warnings folded into counts (they fill thousands of
/// lines that say the same thing), keeping its end.
fn launcher_log_summary(log: &Path) -> String {
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut out = String::new();
    let mut folded: Vec<(String, usize)> = Vec::new();
    for line in text.lines() {
        let plain = strip_ansi(line);
        if let Some(at) = plain.find("a pipeline creation method that is not implemented") {
            let key = plain[at..].split(" slot=").next().unwrap_or("").to_owned();
            match folded.iter_mut().find(|(k, _)| *k == key) {
                Some((_, n)) => *n += 1,
                None => folded.push((key, 1)),
            }
            continue;
        }
        out.push_str(&plain);
        out.push('\n');
    }
    let tail = if out.len() > TAIL {
        let mut cut = out.len() - TAIL;
        while !out.is_char_boundary(cut) {
            cut += 1;
        }
        format!("(earlier lines left out)\n{}", &out[cut..])
    } else {
        out
    };
    let mut r = String::new();
    for (k, n) in folded {
        let _ = writeln!(r, "(VIctory warned {n} times: {k})");
    }
    r + &tail
}

/// Without terminal colour codes.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// "Windows 11 Pro 24H2 (build 26100.2605)".
fn windows_version() -> String {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let name = reg_str(KEY, "ProductName").unwrap_or_else(|| "Windows".into());
    let build = reg_str(KEY, "CurrentBuild").unwrap_or_default();
    // Windows 11 still names itself "Windows 10" here.
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22_000) { name.replacen("Windows 10", "Windows 11", 1) } else { name };
    let display = reg_str(KEY, "DisplayVersion").unwrap_or_default();
    let ubr = reg_dword(KEY, "UBR").map_or(String::new(), |u| format!(".{u}"));
    format!("{name} {display} (build {build}{ubr})")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A string value under `HKEY_LOCAL_MACHINE\<key>`.
fn reg_str(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let (k, v) = (wide(key), wide(value));
    let mut buf = vec![0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: plain query into a buffer of the size given.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
    } == 0;
    ok.then(|| {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    })
}

/// A DWORD value under `HKEY_LOCAL_MACHINE\<key>`.
fn reg_dword(key: &str, value: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let (k, v) = (wide(key), wide(value));
    let mut out = 0u32;
    let mut len = 4u32;
    // SAFETY: plain query into a u32.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut out as *mut u32).cast(), &mut len)
    } == 0;
    ok.then_some(out)
}
