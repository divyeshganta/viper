use std::path::PathBuf;
use std::process::exit;

use viper_layout::game::SUPPORTED;
use viper_patch::{check_game, config_text, inspect, patch, resolve_imports};
use viper_rt::config::Config;

const HELP: &str = "\
viper-patch: link a VIper mod into your own copy of the game executable

USAGE:
  viper-patch <game.exe> -o <out.exe> [--mod <mod.dll>] [--config <viper.toml>] [--set KEY=VALUE]...
  viper-patch --info <game.exe or patched.exe>

Supports Xbox Series game_scarlett_master.exe 1.0.2.1. The input file is never modified.

OPTIONS:
  -o, --out FILE       Where to write the patched executable
  --mod DLL            The mod to link in (a cdylib built with the viper SDK for
                       x86_64-pc-windows-msvc). Default: the example trainer, if this
                       patcher was built with it
  --config FILE        Embed settings from a viper.toml file
  --set KEY=VALUE      Embed one setting, e.g. --set keys.spawn_vehicle=Ctrl+F5
                       (applied after --config)
  --info FILE          For an original executable: check it is the supported build.
                       For a patched one: show what it carries

At run time, a viper.toml next to the game (if the loader lets the game read it) overrides the
embedded settings. VIper logs to viper.log there.
";

fn fail(m: impl std::fmt::Display) -> ! {
    eprintln!("error: {m}");
    exit(1)
}

fn usage(m: impl std::fmt::Display) -> ! {
    eprintln!("error: {m}\n\n{HELP}");
    exit(2)
}

#[cfg(viper_default_mod)]
fn default_mod() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_DEFAULT_MOD_PATH")))
}
#[cfg(not(viper_default_mod))]
fn default_mod() -> Option<&'static [u8]> {
    None
}

fn read(p: &PathBuf) -> Vec<u8> {
    std::fs::read(p).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", p.display())))
}

fn info(path: &PathBuf) {
    let exe = read(path);
    match inspect(&exe) {
        Ok(i) => {
            println!("{}: patched with VIper", path.display());
            println!("  game timestamp  {:#010x}", i.game_timestamp);
            println!(
                "  .viper section  RVA {:#x}; mod image at {:#x}, {:#x} bytes",
                i.section_rva, i.mod_rva, i.mod_size
            );
            println!(
                "  hook resumes at RVA {:#x} (VIper hooks the game's cheat-input handler)",
                i.hook_resume
            );
            println!("  imports         {} borrowed from the game", i.imports.len());
            for (name, slot) in &i.imports {
                println!("    {name:<60} slot RVA {slot:#x}");
            }
            if i.config.is_empty() {
                println!("  config          (none embedded)");
            } else {
                println!("  config:");
                for l in i.config.lines() {
                    println!("    {l}");
                }
            }
        }
        Err(_) => {
            let pe = check_game(&exe, &SUPPORTED).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
            let imports = resolve_imports(&pe, &exe).unwrap_or_else(|e| fail(e));
            println!(
                "{}: {} (all {} signatures match, {} imports found)",
                path.display(),
                SUPPORTED.name,
                SUPPORTED.sites.iter().filter(|s| s.is_known()).count(),
                imports.len()
            );
            println!(
                "  hook: {} at RVA {:#x}",
                SUPPORTED.input_dispatch.site.name, SUPPORTED.input_dispatch.site.rva
            );
            let pending: Vec<&str> = std::iter::once(&SUPPORTED.input_dispatch.site)
                .chain(SUPPORTED.sites)
                .filter(|s| !s.is_known())
                .map(|s| s.name)
                .collect();
            if !pending.is_empty() {
                println!("  not identified yet in this build: {}", pending.join(", "));
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut input, mut out, mut mod_path, mut info_path): (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) =
        (None, None, None, None);
    let mut cfg = Config::default();
    let mut sets: Vec<(String, String)> = Vec::new();
    while let Some(a) = args.next() {
        let mut val = |n: &str| args.next().unwrap_or_else(|| usage(format!("{n} needs a value")));
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return;
            }
            "-o" | "--out" => out = Some(val("--out").into()),
            "--mod" => mod_path = Some(val("--mod").into()),
            "--info" => info_path = Some(val("--info").into()),
            "--config" => {
                let p = PathBuf::from(val("--config"));
                let text = String::from_utf8(read(&p)).unwrap_or_else(|_| fail(format!("{} is not UTF-8", p.display())));
                let (c, problems) = Config::parse(&text);
                if let Some(p0) = problems.first() {
                    fail(format!("{}: {p0}", p.display()));
                }
                cfg.merge(c);
            }
            "--set" => {
                let kv = val("--set");
                let (k, v) = kv.split_once('=').unwrap_or_else(|| usage("--set takes KEY=VALUE"));
                sets.push((k.trim().into(), v.trim().into()));
            }
            s if s.starts_with('-') => usage(format!("unknown option {s}")),
            _ if input.is_none() => input = Some(a.into()),
            _ => usage("more than one input file"),
        }
    }
    if let Some(p) = info_path {
        info(&p);
        return;
    }
    let input = input.unwrap_or_else(|| usage("no input executable"));
    let out = out.unwrap_or_else(|| usage("no output file (-o)"));
    if out.canonicalize().ok().is_some_and(|o| Some(o) == input.canonicalize().ok()) {
        fail("the output would overwrite the input; write to a new file");
    }
    for (k, v) in sets {
        let key = if k.contains('.') { k } else { format!("viper.{k}") };
        cfg.set(&key, &v);
    }
    let config = config_text(&cfg).unwrap_or_else(|e| fail(e));
    let exe = read(&input);
    let dll = match &mod_path {
        Some(p) => read(p),
        None => default_mod()
            .map(<[u8]>::to_vec)
            .unwrap_or_else(|| usage("no --mod given and no default mod built into this patcher")),
    };
    let (bytes, r) = patch(&exe, &dll, &config, &SUPPORTED).unwrap_or_else(|e| fail(e));
    std::fs::write(&out, &bytes).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", out.display())));
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    println!(
        "  mod: {}",
        mod_path
            .as_ref()
            .map_or("built-in example trainer".into(), |p| p.display().to_string())
    );
    println!(
        "  .viper section at RVA {:#x} ({:#x} bytes; mod image {:#x})",
        r.section_rva, r.section_size, r.mod_size
    );
    println!(
        "  hook: {} (RVA {:#x}) -> hook entry {:#x}, resuming at {:#x}",
        SUPPORTED.input_dispatch.site.name, r.hook_site, r.hook_entry, r.hook_resume
    );
    if let Some(t) = r.trampoline {
        println!(
            "  trampoline at {:#x}: {} relocated bytes{}",
            t.rva,
            t.relocated,
            if t.unwind { ", with the function's unwind data" } else { "" }
        );
    }
    println!(
        "  {} imports borrowed, {} relocations and {} unwind entries added",
        r.imports.len(),
        r.relocs_added,
        r.unwind_entries_added
    );
}
