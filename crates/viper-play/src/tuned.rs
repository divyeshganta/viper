//! The VIctory settings the game starts with: `cool_fox`'s `Play-VIctory.cmd` `pareto-residency`
//! preset at the pinned commit. A setting already in the environment wins, so any of them can be
//! changed per start.

use std::path::PathBuf;
use std::process::Command;

/// `Play-VIctory.cmd`'s `pareto-residency` settings.
const SET: &[(&str, &str)] = &[
    ("VICTORY_AMBIENT_AIR", "1.5"),
    ("VICTORY_TEXTURE_NO_WAIT", "1"),
    ("VICTORY_RELAY", "2"),
    ("VICTORY_WIDE_BACK", "1"),
    ("VICTORY_CARD_REHASH_RUNS", "1"),
    ("VICTORY_JOIN_COPIES", "1"),
    ("VICTORY_INDIRECT_WINDOW", "1"),
    ("VICTORY_RELAY_COPY", "1"),
    ("VICTORY_CARD_STEPS", "2"),
    ("VICTORY_INDIRECT_BATCH", "2"),
    ("VICTORY_MAP_THREADS", "1"),
    ("VICTORY_CARD_AWAKE", "1"),
    ("VICTORY_SHOW_AFTER", "1"),
    ("VICTORY_AMBIENT", "0.8"),
    ("VICTORY_THIN", "1"),
    ("VICTORY_JOIN_PARTS", "8"),
    ("VICTORY_UPLOAD_AHEAD", "1"),
    ("VICTORY_LEVELS_ON_DEMAND", "1"),
    ("VICTORY_CARD_BUFFERS_MIN_KB", "64"),
];

/// `VICTORY_CACHE_DIR` if already set in the environment, else `%LOCALAPPDATA%\VIctory\cache-pareto`.
pub fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("VICTORY_CACHE_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("VIctory").join("cache-pareto"))
}

/// Sets `VICTORY_CACHE_DIR` on `cmd` when not already in the environment.
pub fn apply_cache_dir(cmd: &mut Command) {
    if std::env::var_os("VICTORY_CACHE_DIR").is_none() {
        if let Some(dir) = default_cache_dir() {
            cmd.env("VICTORY_CACHE_DIR", dir);
        }
    }
}

/// Adds the `pareto-residency` set to `cmd`, leaving settings the environment already has alone.
pub fn apply(cmd: &mut Command) {
    apply_cache_dir(cmd);
    for &(name, value) in SET {
        if std::env::var_os(name).is_some() {
            continue;
        }
        cmd.env(name, value);
    }
    println!("VIctory settings: cool_fox pareto-residency preset");
}
