# VIper

An open-source modding framework for **GTA VI**, in Rust. Think of it as a ScriptHook-style SDK:
you write a mod as a small Rust crate, register **actions bound to hotkeys**, and act on the game
through typed, checked handles.

```rust
use viper::{vehicle, weapon, Key};

viper::register!(|m: &mut viper::Mod| {
    m.action("spawn_vehicle", Key::F5, |g| {
        let me = g.player()?;
        let car = g.spawn_vehicle(vehicle!(0x0123_4567_89AB_CDEF), me.ahead(5.0)?, me.heading()?)?;
        me.enter(&car)
    });
    m.action("give_weapons", Key::F6, |g| g.player()?.give_weapon(weapon!("WEAPON_PISTOL"), 250));
    m.action("clear_wanted", Key::F7, |g| g.player()?.clear_wanted_level());
});
```

Supported build: the Xbox Series executable `game_scarlett_master.exe` **1.0.2.1**, run on PC
through a compatibility layer. `viper-patch` refuses every other build.

## Status

This is the first version. Nothing has been run in the game yet: every address is checked
against the supported executable, but behaviour in the game still has to be confirmed.

| Area | Status |
|---|---|
| Patcher: build check, linking a mod into the executable, `--info` | Done; tested on synthetic images, and patches the supported build |
| Runtime: heap, locks, threads, clock, files, `viper.log`, `viper.toml` | Done |
| SDK: actions, hotkeys rebindable from the config, typed handles, errors | Done |
| Where actions run | **VIper hooks the game's cheat-input handler to run trainer actions** |
| Hotkeys | Read from the game's own keyboard table |
| Spawn a vehicle, seat the player, give weapons with ammo, player position/heading | Implemented on the game's own code paths |
| Models that aren't loaded | Spawned through the game's own vehicle cheat (it loads the model; counts as a cheat used) |
| Wanted level: get, set, clear, maximum, "never wanted", ignored by police | Implemented on the game's own functions |

To confirm in the game (see `docs/architecture.md`): which thread runs the cheat-input handler
(VIper only runs actions on the first thread it sees there, and logs every other one), and that the
platform running the game delivers keyboard input to it (otherwise no hotkey fires).

## Bring your own copy

VIper contains **no game code or data** and downloads none. It does not include, and will not
include, game executables, encryption keys, or instructions for extracting or decrypting game
files. You patch **your own, legally obtained copy** of the executable on your own machine; the
patcher only checks short byte signatures to make sure it is looking at the supported build, and it
never modifies the input file.

VIper is an independent project. It is not affiliated with, endorsed by or sponsored by Rockstar
Games or Take-Two Interactive. Grand Theft Auto and GTA are their trademarks.

## Build

Needs a Rust toolchain (stable). Works on macOS, Linux or Windows; no MSVC or Windows SDK is
needed, since mods link with `rust-lld` against no system libraries.

```sh
./build.sh              # → dist/viper_trainer.dll (the example mod) and dist/viper-patch
cargo test              # host-side tests: layout checks, config, hotkeys, hashing, the patcher
```

`build.sh` adds the `x86_64-pc-windows-msvc` target with `rustup` if needed, cross-builds the
example mod, then builds `viper-patch` with that mod built in as its default.

## Use

On Windows, download `viper-<version>-windows.zip` from the releases page and put `viper.exe` in the
game folder. Double-clicking it finds the supported build by its contents (or asks you to pick the
`.exe`), writes `<game>_viper.exe` next to it with the trainer and its hotkeys, and runs it with
[VIctory](https://github.com/Marvisak/VIctory), which is built into `viper.exe`
(`crates/viper-play`; GPL-3.0-or-later as a whole). Details: `docs/install-windows.txt` (the
README.txt in the zip). Releases are built by `.github/workflows/release.yml`.

From a terminal:

```sh
dist/viper-patch --info game_scarlett_master.exe          # is this the supported build?
dist/viper-patch                                          # find the game, patch it
dist/viper-patch game_scarlett_master.exe -o game_modded.exe \
    [--mod path/to/your_mod.dll] [--config viper.toml] [--set keys.spawn_vehicle=Ctrl+F5]
dist/viper-patch --info game_modded.exe                   # what a patched executable carries
```

Run the patched executable with whatever runs the original. Settings embedded by the patcher can be
overridden by a `viper.toml` next to the game (see `mods/examples/trainer/viper.toml`). VIper logs to
`viper.log` there and to the debugger output.

## Layout

| Path | What |
|---|---|
| `crates/viper` | The mod SDK: `register!`, `Mod`, `Game`, `Player`, `Ped`, `Vehicle`, `Model`, `Weapon`, `Error` |
| `crates/viper-rt` | The `no_std` runtime inside the game: OS access through the game's imports, logging, config, hotkeys, raw engine calls |
| `crates/viper-layout` | The supported build: addresses, signatures, struct offsets, and the link-block ABI |
| `crates/viper-patch` | The patcher (library + CLI) |
| `mods/examples/trainer` | Example mod: spawn a vehicle, give weapons, clear the wanted level, never wanted |
| `docs/` | [Architecture](docs/architecture.md), [writing a mod](docs/writing-a-mod.md) |

## License

Licensed under the [GNU Lesser General Public License, version 2.1](LICENSE) or (at your option)
any later version (`LGPL-2.1-or-later`). Contributions are accepted under the same terms.

The menu font is DejaVu Sans; its license is in `crates/viper/menu/DejaVu-LICENSE`.
