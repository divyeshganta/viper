//! `viper.exe`: the whole of VIper for players, in one file.
//!
//! Double-click it: it finds your copy of the game (by its contents, next to itself, in the
//! current folder, the parent folder or their subfolders; otherwise it asks you to pick the
//! `.exe`), writes `<game>_viper.exe` next to it with the built-in mod and its settings (only when
//! that file is missing or out of date; the original is never changed), and runs it with VIctory
//! in this process.
//!
//! Every DLL in the `mods` folder next to the game is linked in (see `viper_patch::mods`); the
//! folder is created with the built-in trainer in it on the first start. Before the game starts,
//! a newer signed VIper release and newer versions of store mods are installed
//! (`viper_patch::update`), unless `viper.toml` says `update = false`.
//!
//! Command line: `viper [<game.exe or patched.exe>] [-- <arguments for the game>]`, plus the
//! `mods`, `store ...` and `update` commands. The game restarts itself by starting this program
//! again with the same arguments, so that form must keep working.

#[cfg(windows)]
mod launch;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::exit;

use viper_patch::{easy, find, inspect};

const HELP: &str = "\
viper: patch your own copy of the game with VIper and run it with VIctory

USAGE:
  viper                         (or double-click it) find the game, patch it, run it
  viper <game.exe>              the same, for this file (or drop the file onto viper.exe)
  viper --no-mods               run your original copy, unmodified
  viper ... -- <arguments>      pass arguments to the game
  viper --license               licenses, and where the source code is

viper.exe is VIper (LGPL-2.1-or-later) linked with VIctory (GPL-3.0-or-later); as a whole it is
GPL-3.0-or-later. Settings: viper.toml next to the game. Logs: viper.log next to the game.
";

/// The VIctory commit built in (the rev in Cargo.toml).
const VICTORY_REV: &str = "13f91caee25f2fdf2c062be5f7a27f058e51cbca";

/// `viper --license`: what the GPL asks to go with the program, since it ships as viper.exe alone.
fn license() -> String {
    format!(
        "viper.exe {version}: VIper (LGPL-2.1-or-later) linked with VIctory (GPL-3.0-or-later); as a whole\n\
         it is licensed under the GNU General Public License, version 3 or (at your option) any later\n\
         version, without any warranty. Complete source code:\n\
         \x20 VIper:   https://github.com/blu3j4ne/viper/tree/v{version}\n\
         \x20 VIctory: https://github.com/Marvisak/VIctory/tree/{VICTORY_REV} (unmodified)\n\
         The menu font is DejaVu Sans (license below).\n\n\
         ==== GNU General Public License, version 3 ====\n\n{gpl}\n\
         ==== VIper: GNU Lesser General Public License, version 2.1 ====\n\n{lgpl}\n\
         ==== DejaVu fonts ====\n\n{dejavu}",
        version = env!("CARGO_PKG_VERSION"),
        gpl = include_str!("../LICENSE-GPL-3.0"),
        lgpl = include_str!("../../../LICENSE"),
        dejavu = include_str!("../../viper/menu/DejaVu-LICENSE"),
    )
}

/// Set by VIctory when the game restarts itself through this program.
const RELAUNCH_ENV: &str = "VICTORY_RELAUNCHED_FROM";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Asked by the updater before it installs this program: can it start and update itself?
    if std::env::args().nth(1).as_deref() == Some(viper_patch::update::SELF_TEST_ARG) {
        match viper_patch::update::self_test(env!("CARGO_PKG_VERSION")) {
            Ok(line) => {
                println!("{line}");
                exit(0)
            }
            Err(e) => {
                eprintln!("self-test failed: {e}");
                exit(1)
            }
        }
    }
    // `viper mods`, `viper store ...`, `viper update`.
    if args.first().and_then(|a| a.to_str()).is_some_and(|a| matches!(a, "mods" | "store" | "update")) {
        let text: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        if let Some(code) = viper_patch::cli::dispatch(&text) {
            exit(code);
        }
    }
    // Double-clicked: keep the window open if something goes wrong.
    let interactive = args.is_empty();
    let code = match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            if interactive {
                eprint!("\nPress Enter to close.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            1
        }
    };
    exit(code)
}

fn run(args: &[OsString]) -> Result<i32, String> {
    let ours: Vec<&OsString> = args.iter().take_while(|a| *a != "--").collect();
    let mut game: Option<PathBuf> = None;
    let mut no_mods = false;
    for a in ours {
        match a.to_str() {
            Some("--no-mods") => no_mods = true,
            Some("--license") => {
                print!("{}", license());
                return Ok(0);
            }
            Some("-h" | "--help") => {
                print!("{HELP}\n{}", viper_patch::cli::HELP);
                return Ok(0);
            }
            Some(s) if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{HELP}")),
            _ if game.is_some() => return Err(format!("more than one game file\n\n{HELP}")),
            _ => game = Some(PathBuf::from(a)),
        }
    }
    if std::env::var_os(RELAUNCH_ENV).is_none() {
        if let Some(code) = update(args)? {
            return Ok(code);
        }
    }
    if no_mods {
        let original = match game {
            Some(p) => p,
            None => find::game()?,
        };
        let original = std::path::absolute(&original).unwrap_or(original);
        println!("running {} without mods", original.display());
        return play(&original);
    }
    let patched = match game {
        // Already patched (how the game names itself when it restarts): run it as it is.
        Some(p) if std::fs::read(&p).is_ok_and(|b| inspect(&b).is_ok()) => p,
        Some(p) => easy::ensure_patched(&p)?,
        None => {
            let game = find::game()?;
            println!("game: {}", game.display());
            easy::ensure_patched(&game)?
        }
    };
    let patched = std::path::absolute(&patched).unwrap_or(patched);
    println!("running {}", patched.display());
    play(&patched)
}

/// Installs a newer signed release (and store mod updates) into the folder of this program.
/// When this program itself was replaced, runs the new one with the same arguments and returns
/// its exit code. A failed check is reported and the installed version runs.
fn update(args: &[OsString]) -> Result<Option<i32>, String> {
    use viper_patch::update::{check_and_apply, Options, Outcome};
    let dir = viper_patch::cli::program_dir();
    let opts = Options {
        ask: viper_patch::prompt::ask,
        ..Options::default()
    };
    match check_and_apply(&dir, &opts) {
        Ok(Outcome::Updated { version, restart: true }) => {
            println!("VIper {version} installed; starting it");
            let exe = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
            // The updater set VIPER_NO_UPDATE, so the new program doesn't check again.
            let status = std::process::Command::new(exe)
                .args(args)
                .status()
                .map_err(|e| format!("cannot start the updated VIper: {e}"))?;
            Ok(Some(status.code().unwrap_or(1)))
        }
        Ok(Outcome::Updated { version, restart: false }) => {
            println!("VIper {version} installed");
            Ok(None)
        }
        Ok(Outcome::UpToDate | Outcome::Disabled | Outcome::Skipped) => Ok(None),
        Err(e) => {
            eprintln!("VIper: no update installed: {e}");
            Ok(None)
        }
    }
}

#[cfg(windows)]
fn play(exe: &std::path::Path) -> Result<i32, String> {
    victory_core::logging::init("info");
    let code = launch::run(exe, launch::Unimplemented::Trap, false, true, launch::Console::SeriesX)
        .map_err(|e| format!("{e:#}"))?;
    // All 32 bits of the Windows process status, as VIctory does.
    Ok(code as i32)
}

#[cfg(not(windows))]
fn play(_: &std::path::Path) -> Result<i32, String> {
    Err("running the game needs Windows; the patched file is ready".into())
}
