//! Two-stage shader & GPU PSO warm-up:
//! 1. Translates every DXBC shader container in the user's game folder into VIctory's DXIL shader
//!    cache (`cache/shaders/`), while locally extracting the containers referenced by the embedded
//!    pipeline descriptors into `cache/pipelines/known-shaders.bin` (100% from the user's own
//!    game files — zero game shader bytecode is embedded in `viper.exe`).
//! 2. Pre-compiles host GPU Pipeline State Objects (PSOs) in crash-isolated child processes
//!    (`--warm-pso <indices>`) so the GPU driver's on-disk cache already has them before the game
//!    starts. Afterwards `known-shaders.bin` is removed, keeping `known-pipelines.bin`,
//!    `early-pipelines.txt`, `warm-done.txt`, `warm-bad.txt`, and `slow-pipelines.txt`.
//!
//! It runs once per `(COOL_FOX_REV, CARGO_PKG_VERSION, known_pipelines::fingerprint())`, so a GPU
//! driver update or VIctory translator bump automatically re-warms.
//!
//! Adapted from VIctory's command-line front end (`apps/victory/src/translate.rs`, `shader.rs`,
//! and `warm.rs`, at commit f4b48ad766ddbec1a1867022cd42f7645b0dd55e of
//! https://github.com/DoubleGhosty/cool_fox), which is Copyright the VIctory contributors and
//! licensed GPL-3.0-or-later; so is this file.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use flate2::read::ZlibDecoder;
use victory_game::sgd5;
use victory_hle::known_pipelines as known;
use victory_shader::Container;

/// Files above this size are skipped (read whole into memory).
const MAX_FILE: u64 = 2 << 30;

/// Pipelines a child process makes before another takes its place: the compiler's and
/// translations' memory goes with it.
const AT_ONCE: usize = 40;
/// A pipeline that takes longer is taken for one the driver compiler hangs on.
const LONGEST: Duration = Duration::from_secs(180);
/// Pipelines slower than this (ms) are recorded in `slow-pipelines.txt`.
const SLOW_MS: f64 = 1000.0;

const KNOWN_PIPELINES_FILE: &str = "known-pipelines.bin";
const KNOWN_SHADERS_FILE: &str = "known-shaders.bin";
const EARLY_PIPELINES_FILE: &str = "early-pipelines.txt";

/// Zlib-compressed filtered `known-pipelines.bin` (pipeline metadata + shader blake3 hashes only;
/// zero shader bytecode).
const KNOWN_PIPELINES_ZLIB: &[u8] = include_bytes!("../data/known-pipelines.bin.zlib");
/// Ordered list of early pipeline keys matching `KNOWN_PIPELINES_ZLIB`.
const EARLY_PIPELINES_TXT: &str = include_str!("../data/early-pipelines.txt");

/// The build and GPU driver fingerprint the cache is warm for.
pub fn build_tag() -> String {
    build_tag_with(&known::fingerprint())
}

/// The VIctory build and the driver, not VIper's version: a VIper update with the same VIctory
/// keeps the warm cache.
pub(crate) fn build_tag_with(fingerprint: &str) -> String {
    format!("{} {}", crate::COOL_FOX_REV, fingerprint)
}

/// The cache root shared by warm-up and play.
fn cache_root() -> Result<PathBuf> {
    if let Some(dir) = crate::tuned::default_cache_dir() {
        return Ok(dir);
    }
    Ok(victory_core::Config::load()?.cache_dir)
}

/// The marker that says the warm-up is done for [`build_tag`].
fn marker() -> Result<PathBuf> {
    Ok(cache_root()?.join("viper-warm.txt"))
}

pub(crate) fn marker_matches(marker_path: &Path, expected_tag: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(marker_path) else { return false };
    let t = text.trim();
    // Markers before 0.1.6 also named the VIper version: `<rev> <version> <fingerprint>`.
    t == expected_tag
        || t.split_once(' ').is_some_and(|(rev, rest)| {
            rest.split_once(' ').is_some_and(|(_, fp)| format!("{rev} {fp}") == expected_tag)
        })
}

/// Whether the warm-up is still to do.
pub fn needed() -> bool {
    marker().map_or(true, |m| !marker_matches(&m, &build_tag()))
}

/// Decompresses a zlib-compressed `known-pipelines.bin` payload.
pub(crate) fn decompress_known_pipelines(compressed: &[u8]) -> Result<Vec<u8>> {
    let mut dec = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).context("decompressing known-pipelines.bin")?;
    Ok(out)
}

/// Parses `known-pipelines.bin` entries and returns all referenced `(shader_blake3_hash -> stage)`
/// pairs. Stops cleanly at any torn trailing entry.
pub(crate) fn referenced_shaders(pipelines_bin: &[u8]) -> HashMap<[u8; 32], u8> {
    let mut out = HashMap::new();
    let mut at = 0usize;
    while let Some(head) = pipelines_bin.get(at..at + 4) {
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(entry) = pipelines_bin.get(at + 4..at + 4 + size) else {
            break;
        };
        at += 4 + size;
        let Some(rest) = entry.get(16..) else { continue };
        let Some((&count, mut rest)) = rest.split_first() else { continue };
        for _ in 0..count {
            let Some((pair, after)) = rest.split_first_chunk::<33>() else { break };
            rest = after;
            let stage = pair[0];
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&pair[1..]);
            out.entry(hash).or_insert(stage);
        }
    }
    out
}

/// Writes one entry to `known-shaders.bin`: `[stage: u8][hash: 32B][len: u32 LE][bytes]`.
pub(crate) fn write_known_shader(
    out: &mut impl Write,
    stage: u8,
    hash: &[u8; 32],
    bytes: &[u8],
) -> std::io::Result<()> {
    out.write_all(&[stage])?;
    out.write_all(hash)?;
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(bytes)?;
    Ok(())
}

/// Reads all whole entries from a `known-shaders.bin` byte slice (for testing/verification).
#[cfg(test)]
pub(crate) fn read_known_shaders(bytes: &[u8]) -> Vec<(u8, [u8; 32], Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(head) = bytes.get(at..at + 37) {
        let stage = head[0];
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&head[1..33]);
        let size = u32::from_le_bytes([head[33], head[34], head[35], head[36]]) as usize;
        let Some(data) = bytes.get(at + 37..at + 37 + size) else {
            break;
        };
        out.push((stage, hash, data.to_vec()));
        at += 37 + size;
    }
    out
}

/// A shader container in a file: as is, or packed in an SGD5 record.
enum Source<'a> {
    Raw { data: &'a [u8] },
    Packed(sgd5::Record<'a>),
}

impl Source<'_> {
    /// The container bytes; `None` if a packed record is corrupt.
    fn bytes(&self) -> Option<Cow<'_, [u8]>> {
        match self {
            Source::Raw { data } => Some(Cow::Borrowed(data)),
            Source::Packed(r) => r.unpack().map(Cow::Owned),
        }
    }
}

/// The packed records of SGD5 data, and every container stored as is, found by its magic.
fn sources(data: &[u8]) -> Vec<Source<'_>> {
    let mut out: Vec<Source<'_>> = Vec::new();
    if sgd5::is_sgd5(data) {
        out.extend(sgd5::records(data).map(Source::Packed));
    }
    let raw = memchr::memmem::find_iter(data, b"DXBC")
        .filter(|&offset| Container::parse(&data[offset..]).is_ok())
        .map(|offset| Source::Raw { data: &data[offset..] });
    out.extend(raw);
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_line(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

/// Runs two-stage warm-up:
/// - Stage 1: CPU DXBC->DXIL translation from `game_dir` + local `known-shaders.bin` extraction.
/// - Stage 2: GPU PSO pre-compilation in crash-isolated `--warm-pso` child processes.
/// Removes `known-shaders.bin` when finished, then writes the warm marker.
pub fn run(game_dir: &Path) -> Result<()> {
    let root = cache_root()?;
    let shaders_dir = root.join("shaders");
    let pipelines_dir = root.join("pipelines");
    std::fs::create_dir_all(&shaders_dir)?;
    std::fs::create_dir_all(&pipelines_dir)?;

    let pipelines_bytes = decompress_known_pipelines(KNOWN_PIPELINES_ZLIB)?;
    let needed_shaders = referenced_shaders(&pipelines_bytes);

    std::fs::write(pipelines_dir.join(KNOWN_PIPELINES_FILE), &pipelines_bytes)
        .context("writing known-pipelines.bin")?;
    std::fs::write(pipelines_dir.join(EARLY_PIPELINES_FILE), EARLY_PIPELINES_TXT)
        .context("writing early-pipelines.txt")?;

    // Stage 1: CPU DXBC->DXIL translation + local extraction of referenced shader containers.
    emit_line("phase 1");
    victory_hle::modules::d3d12x::use_shader_cache(shaders_dir.clone());
    let known_shaders_path = pipelines_dir.join(KNOWN_SHADERS_FILE);
    let known_shaders_out = Mutex::new(BufWriter::new(
        std::fs::File::create(&known_shaders_path).context("creating known-shaders.bin")?,
    ));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let seen = Mutex::new(HashSet::new());
    let [done, refused, matched] = [const { AtomicUsize::new(0) }; 3];
    let stage1_started = Instant::now();
    for entry in walkdir::WalkDir::new(game_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
            continue;
        }
        let Ok(data) = std::fs::read(entry.path()) else {
            continue;
        };
        let jobs = sources(&data);
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..threads.min(jobs.len()) {
                s.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let Some(bytes) = job.bytes() else { continue };
                        let hash = blake3::hash(&bytes);
                        if !lock(&seen).insert(hash) {
                            continue;
                        }
                        if let Some(&stage) = needed_shaders.get(hash.as_bytes()) {
                            let mut w = lock(&known_shaders_out);
                            if write_known_shader(&mut *w, stage, hash.as_bytes(), &bytes).is_ok() {
                                matched.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let count = match victory_hle::modules::d3d12x::precompile(&bytes) {
                            Ok(_) => &done,
                            Err(_) => &refused,
                        };
                        count.fetch_add(1, Ordering::Relaxed);
                        let n = done.load(Ordering::Relaxed) + refused.load(Ordering::Relaxed);
                        if n.is_multiple_of(250) {
                            emit_line(&format!("progress {n}"));
                        }
                    }
                });
            }
        });
    }
    {
        let mut w = lock(&known_shaders_out);
        w.flush().context("flushing known-shaders.bin")?;
    }
    drop(known_shaders_out);
    emit_line(&format!(
        "warm stage1  {} translated, {} refused, {}/{} pso shaders; {:.0} s",
        done.into_inner(),
        refused.into_inner(),
        matched.into_inner(),
        needed_shaders.len(),
        stage1_started.elapsed().as_secs_f64()
    ));

    // Stage 2: GPU PSO pre-compilation in crash-isolated child processes.
    let stage2_res = warm_psos(&shaders_dir, &pipelines_dir);

    // Always remove known-shaders.bin after Stage 2 finishes (keep known-pipelines.bin,
    // early-pipelines.txt, warm-done.txt, warm-bad.txt, slow-pipelines.txt).
    let _ = std::fs::remove_file(&known_shaders_path);

    stage2_res?;
    std::fs::write(marker()?, build_tag())?;
    Ok(())
}

/// Stage 2: compiles known pipelines into the GPU driver's on-disk cache using crash-isolated
/// `--warm-pso` child processes.
fn warm_psos(shaders_dir: &Path, pipelines_dir: &Path) -> Result<()> {
    let began = Instant::now();
    known::use_translations(shaders_dir.to_path_buf());
    let fingerprint = known::fingerprint();
    let done_file = pipelines_dir.join("warm-done.txt");
    let bad_file = pipelines_dir.join("warm-bad.txt");
    let keys = known::keys(pipelines_dir);

    let listed = std::fs::read_to_string(&done_file).unwrap_or_default();
    let mut done: HashSet<&str> = HashSet::new();
    for line in listed.lines() {
        if let Some((of, key)) = line.split_once(' ') {
            if of == fingerprint {
                done.insert(key);
            }
        }
    }
    let bad_text = std::fs::read_to_string(&bad_file).unwrap_or_default();
    let bad: HashSet<&str> = bad_text.lines().filter_map(|l| l.split(' ').next()).collect();
    let early_text = std::fs::read_to_string(pipelines_dir.join(EARLY_PIPELINES_FILE)).unwrap_or_default();
    let early: HashSet<&str> = early_text.lines().collect();

    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            !done.contains(key) && !bad.contains(key)
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));

    let total = all.len();
    emit_line(&format!("phase 2 {total}"));

    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = (cores * 2 / 3).max(1);
    emit_line(&format!(
        "warm stage2  {} pipelines known, {} made before ({fingerprint}), {} bad; {total} to make, {jobs} processes",
        keys.len(),
        done.len(),
        bad.len(),
    ));
    if total == 0 {
        return Ok(());
    }

    let chunks: Vec<&[usize]> = all.chunks(AT_ONCE).collect();
    let next = AtomicUsize::new(0);
    let state = Mutex::new((Vec::<f64>::new(), 0usize, 0usize));
    let done_out = Mutex::new(
        std::fs::OpenOptions::new().create(true).append(true).open(&done_file)?,
    );
    let slow_out = Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(pipelines_dir.join("slow-pipelines.txt"))?,
    );
    let bad_out = Mutex::new(
        std::fs::OpenOptions::new().create(true).append(true).open(&bad_file)?,
    );

    std::thread::scope(|s| {
        for _ in 0..jobs.min(chunks.len()) {
            s.spawn(|| {
                while let Some(&chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let (made, ended) = pso_child(rest, |n, ms, there| {
                            if ms >= SLOW_MS {
                                let _ = writeln!(lock(&slow_out), "{} {ms:.0}", keys[n]);
                            }
                            let count = {
                                let mut st = lock(&state);
                                st.0.push(ms);
                                st.1 += usize::from(!there);
                                st.0.len() + st.2
                            };
                            let _ = writeln!(lock(&done_out), "{fingerprint} {}", keys[n]);
                            if count.is_multiple_of(10) || count == total {
                                emit_line(&format!("pso_progress {count} {total}"));
                            }
                        });
                        rest = &rest[made.min(rest.len())..];
                        match (ended, rest.split_first()) {
                            (Some(why), Some((&n, after))) => {
                                emit_line(&format!("pipeline {n} {}: {why}", keys[n]));
                                let _ = writeln!(lock(&bad_out), "{} {why}", keys[n]);
                                let count = {
                                    let mut st = lock(&state);
                                    st.2 += 1;
                                    st.0.len() + st.2
                                };
                                if count.is_multiple_of(10) || count == total {
                                    emit_line(&format!("pso_progress {count} {total}"));
                                }
                                rest = after;
                            }
                            _ => break,
                        }
                    }
                }
            });
        }
    });

    let (mut times, refused, crashed) = state.into_inner().unwrap_or_else(|e| e.into_inner());
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    emit_line(&format!(
        "warm stage2  {} made in {:.0} s ({refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len(),
        began.elapsed().as_secs_f64(),
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    ));
    Ok(())
}

/// Spawns `viper --warm-pso <indices>` for one batch; returns how many pipelines it finished and
/// why it ended if it crashed or hung.
fn pso_child(these: &[usize], mut each: impl FnMut(usize, f64, bool)) -> (usize, Option<String>) {
    let list: Vec<String> = these.iter().map(usize::to_string).collect();
    let spawned = std::env::current_exe().and_then(|exe| {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new(exe);
        cmd.args([crate::WARM_PSO_ARG, &list.join(",")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW);
        crate::tuned::apply_cache_dir(&mut cmd);
        cmd.spawn()
    });
    let Ok(mut process) = spawned else {
        return (these.len(), None);
    };
    let Some(out) = process.stdout.take() else {
        return (these.len(), None);
    };
    let process = Mutex::new(process);
    let (heard, over) = (Mutex::new(Instant::now()), AtomicBool::new(false));
    let hung = AtomicBool::new(false);
    let mut made = 0;
    std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                if lock(&heard).elapsed() > LONGEST {
                    hung.store(true, Ordering::Relaxed);
                    let _ = lock(&process).kill();
                    return;
                }
            }
        });
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            *lock(&heard) = Instant::now();
            let mut words = line.split(' ');
            if words.next() == Some("made") {
                if let (Some(n), Some(ms), Some(there)) = (words.next(), words.next(), words.next()) {
                    if let (Ok(n), Ok(ms)) = (n.parse(), ms.parse()) {
                        made += 1;
                        each(n, ms, there == "1");
                    }
                }
            }
        }
        over.store(true, Ordering::Relaxed);
    });
    let status = lock(&process).wait();
    let well = status.as_ref().is_ok_and(|s| s.success());
    if well {
        return (these.len(), None);
    }
    let why = if hung.load(Ordering::Relaxed) {
        format!("hung for {} s", LONGEST.as_secs())
    } else {
        status.map_or_else(|e| e.to_string(), |s| format!("{s}"))
    };
    (made, Some(why))
}

/// Internal child entry point (`--warm-pso <comma-separated indices>`).
pub fn run_pso(these: &str) -> Result<()> {
    let indices: Vec<usize> = these
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|n| n.parse().context("--warm-pso"))
        .collect::<Result<_>>()?;
    let root = cache_root()?;
    let shaders_dir = root.join("shaders");
    let pipelines_dir = root.join("pipelines");
    known::use_translations(shaders_dir);
    let mut out = std::io::stdout();
    known::make(&pipelines_dir, &indices, |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, there)) => writeln!(out, "made {n} {ms:.2} {}", u8::from(there)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            std::process::exit(1);
        }
    });
    let _ = out.flush();
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pipeline_entry(key: [u8; 16], shaders: &[(u8, [u8; 32])]) -> Vec<u8> {
        let mut entry = Vec::new();
        entry.extend_from_slice(&key);
        entry.push(shaders.len() as u8);
        for &(stage, hash) in shaders {
            entry.push(stage);
            entry.extend_from_slice(&hash);
        }
        entry.push(0); // has_g = false (compute)
        let mut framed = Vec::with_capacity(4 + entry.len());
        framed.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        framed.extend_from_slice(&entry);
        framed
    }

    #[test]
    fn parses_known_pipelines_and_ignores_torn_tail() {
        let h1 = [0x11u8; 32];
        let h2 = [0x22u8; 32];
        let h3 = [0x33u8; 32];
        let mut bin = Vec::new();
        bin.extend_from_slice(&make_pipeline_entry([0x01; 16], &[(0, h1), (1, h2)]));
        bin.extend_from_slice(&make_pipeline_entry([0x02; 16], &[(5, h3)]));
        // Append a torn trailing entry.
        let mut torn = make_pipeline_entry([0x03; 16], &[(0, [0x44; 32])]);
        torn.truncate(torn.len() - 5);
        bin.extend_from_slice(&torn);

        let refs = referenced_shaders(&bin);
        assert_eq!(refs.len(), 3);
        assert_eq!(refs.get(&h1), Some(&0));
        assert_eq!(refs.get(&h2), Some(&1));
        assert_eq!(refs.get(&h3), Some(&5));
        assert!(!refs.contains_key(&[0x44; 32]));
    }

    #[test]
    fn embedded_known_pipelines_decompresses_and_has_zero_dxbc() {
        let raw = decompress_known_pipelines(KNOWN_PIPELINES_ZLIB).expect("valid zlib");
        let refs = referenced_shaders(&raw);
        assert!(refs.len() > 2000, "expected >2000 referenced shaders, got {}", refs.len());
        assert!(
            memchr::memmem::find(&raw, b"DXBC").is_none(),
            "embedded known-pipelines.bin must not contain DXBC shader bytecode"
        );
        let early_count = EARLY_PIPELINES_TXT.lines().filter(|l| !l.trim().is_empty()).count();
        assert!(early_count > 2000, "expected >2000 early pipeline keys, got {early_count}");
    }

    #[test]
    fn known_shaders_roundtrip() {
        let mut buf = Vec::new();
        let h1 = *blake3::hash(b"shader-one").as_bytes();
        let h2 = *blake3::hash(b"shader-two-longer").as_bytes();
        write_known_shader(&mut buf, 0, &h1, b"shader-one").unwrap();
        write_known_shader(&mut buf, 1, &h2, b"shader-two-longer").unwrap();

        let entries = read_known_shaders(&buf);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], (0, h1, b"shader-one".to_vec()));
        assert_eq!(entries[1], (1, h2, b"shader-two-longer".to_vec()));
    }

    #[test]
    fn marker_invalidation_on_tag_or_fingerprint_change() {
        let dir = std::env::temp_dir().join(format!("viper-warm-marker-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("viper-warm.txt");

        let tag_a = build_tag_with("aaaa1111bbbb2222");
        let tag_b = build_tag_with("cccc3333dddd4444");
        assert_ne!(tag_a, tag_b);

        assert!(!marker_matches(&path, &tag_a));
        std::fs::write(&path, &tag_a).unwrap();
        assert!(marker_matches(&path, &tag_a));
        // Changing GPU driver or translator fingerprint invalidates the marker.
        assert!(!marker_matches(&path, &tag_b));
        // Changing rev/version prefix also invalidates the marker.
        assert!(!marker_matches(&path, "oldrev 0.0.1 aaaa1111bbbb2222"));
        // A marker from before 0.1.6 (with VIper's version) still counts for the same build.
        std::fs::write(&path, format!("{} 0.1.5 aaaa1111bbbb2222", crate::COOL_FOX_REV)).unwrap();
        assert!(marker_matches(&path, &tag_a));
        assert!(!marker_matches(&path, &tag_b));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
