---
name: viper-modding
description: Complete guide to developing, building, testing, configuring (with custom launcher HTML UIs), and publishing GTA VI mods for the VIper framework in Rust. Read this skill whenever creating, modifying, debugging, or packaging a VIper mod.
---

# VIper Modding Skill

VIper is a Rust modding framework for GTA VI (Xbox Series build `1.0.2.1` running on PC via VIctory). Every mod is a freestanding `#![no_std]` Rust `cdylib` built for `x86_64-pc-windows-msvc` that links cleanly into a separate modded copy of the game (`<game>.viper`), leaving the user's original game files untouched.

---

## Quick Start: Creating a New Mod

1. **Create a crate** (e.g. `mods/my-mod/`):

`Cargo.toml`:
```toml
[package]
name = "viper_my_mod"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
viper = { path = "../../crates/viper" }

[profile.release]
panic = "abort"
opt-level = "z"
lto = true
```

`src/lib.rs`:
```rust
#![no_std]
extern crate alloc;

use viper::{Error, Key};

viper::register!(|m: &mut viper::Mod| {
    m.action("spawn_banshee", Key::F5, |g| {
        let banshee = g.find_vehicle_models("Banshee").into_iter().next().ok_or(Error::NotFound)?;
        let me = g.player()?;
        let car = g.spawn_vehicle(banshee.model, me.ahead(5.0)?, me.heading()?)?;
        me.enter(&car)
    });
});
```

2. **Build a clean release DLL** (works on macOS, Linux, and Windows — no Windows SDK or MSVC needed; links via `rust-lld`):
```sh
./build.sh mods/my-mod
```
This outputs `dist/viper_my_mod.dll` and automatically strips local machine paths (`--remap-path-prefix`) and verifies none leaked.

3. **Reference examples**: Browse `mods/examples/` (`trainer`, `character-swap`, `waypoint`, `photo-mode`, `bodyguard`, `world-editor`, `outfit-editor`, `spotify-radio`, `loadouts`, `billboard`, `console`, `teleports`, `filters`, `cutscene-skip`) and `docs/writing-a-mod.md`.

---

## 1. VIper Framework APIs

All public modules live in `crates/viper/src/`. Always prefer typed VIper handles over raw memory access.

| Module / Type | What it is used for |
|---|---|
| `viper::register!` & `Mod` (`registry.rs`) | Entry point. Register hotkey `action(name, key, fn)`, `unbound_action`, `on_start(fn)` (runs once when player enters world), `menu(key, impl MenuHandler)`, `setting(key)` (reads `[mod]` from TOML), `on(...)` event handlers, and `export(...)` inter-mod bus exports. |
| `Game`, `Player`, `Ped`, `Vehicle`, `Object`, `Entity` (`game.rs`, `entity.rs`, `player_ped.rs`, `ped_state.rs`, `vehicles.rs`) | Core typed, checked handles passed to every action/callback. Read/set position, heading, velocity, health, armor, wanted level, invincibility, enter/exit vehicles, vehicle doors/seats, entity pools, and damage/death state. |
| `catalog`, `spawn`, `streaming`, `ids` | Look up vehicle & weapon models by in-game display name (`g.find_vehicle_models`, `g.weapons()`), spawn peds/vehicles/props (`spawn_vehicle`, `spawn_ped`, `spawn_object`), and manage asset streaming (`Asset`, `AssetKind`). |
| `appearance` | Character model replacement (`redirect_all_peds`), forced outfits (`ModelOutfit::default_for`), and ped clothing/component editing. |
| `weapons`, `items`, `stats` | Give/remove/refill weapons, infinite ammo, save/restore loadouts, inventory items, and player stats. |
| `world`, `interior`, `cutscene`, `camera`, `files` | Time of day, date, weather (`weather::*`, `WeatherState`), rain/snow, traffic density, interiors, cutscene control/skipping, scripted cameras (`Camera`, `CameraView`, `Ease`), and loading custom game data files / timecycle filters (`DataFile`, `DataFileKind`). |
| `tasks`, `groups`, `schedule` | AI behavior (`Task`, `TaskSequence`, `DrivingStyle`, `Gait`), squads/bodyguards (`Squad`, `RelationshipGroup`, `Formation`), and multi-frame async/delayed flows (`Flow`, `Sequence`, `TaskId`). |
| `menu`, `hud`, `prompt`, `audio`, `textures` | In-game overlay menus (`MenuHandler`, `Page`, `Row` — handles arrow/numpad navigation & search automatically), HUD subtitles & map blips (`Blip`, `Subtitle`), on-screen help prompts, audio playback, and runtime textures/billboards. |
| `events`, `console`, `commands`, `storage`, `story`, `scripts`, `profile` | Game & inter-mod events (`GameEvent`, `ModEvent`, `Zone`), in-game debug console & slash commands, persistent key-value `Store` & `Settings`, story/criminal status (`CriminalStatus`), script threads, and player profile. |
| `controls`, `Key`, `Chord` | Rebindable keyboard hotkeys & chords (e.g. `Chord::new(Key::F5).ctrl()`) and game control inputs. |
| `viper::log!(...)` | Writes formatted lines to `viper.log` in the game folder (your primary debugging tool). |

---

## 2. How to Reload / Iterate Fast ("Hot Reload" Workflow)

VIper links every `.dll` in `<game>/mods/` into `<game>.viper` when the game launches:
- **Rebuilding a mod**: Run `./build.sh <mod-dir>` (~1–2 seconds incremental build).
- **Installing the updated DLL**: Copy `dist/<mod>.dll` into `<game>/mods/`.
- **Re-linking**:
  - Run `viper.exe` (or `viper patch` to only re-link without launching).
  - VIper automatically hashes `mods/*.dll` and `mods/*.toml` and remakes `<game>.viper` whenever anything changed. Subsequent launches skip shader warm-up so startup is fast.
- **Limitation to know**: Because mods are statically linked into `<game>.viper` inside the Xbox runtime, swapping compiled Rust code requires restarting the game process (there is no live `FreeLibrary`/`LoadLibrary` DLL reload yet).
- **How to get instant in-game iteration without restarting**:
  1. Put tunable parameters in `mods/<mod>.toml` (`[keys]` and `[mod]` sections).
  2. Expose live toggles, sliders, and actions in an in-game `MenuHandler` (`m.menu(Key::F8, ...)`) or `commands` console command so you can test parameter changes immediately in-game.
  3. Use `viper::log!` and tail `<game>/viper.log` live while testing.

---

## 3. Custom Launcher Configuration UI (`<mod>.ui.html`)

Every mod can define its own HTML configuration page that renders inside the VIper Launcher's **Installed Mods** tab!

- **File path**: Place `<stem>.ui.html` next to `<stem>.dll` (e.g. `mods/viper_my_mod.ui.html` for `mods/viper_my_mod.dll`).
- **Unified `window.viperMod` API** (automatically injected by the launcher into the sandboxed iframe):
  - `window.viperMod.name` — mod stem name (e.g. `"viper_my_mod"`).
  - `await window.viperMod.getConfig()` — returns the raw TOML string from `mods/<stem>.toml`.
  - `await window.viperMod.getParsed()` — returns parsed TOML sections as `{ keys: { ... }, mod: { ... } }`.
  - `window.viperMod.save(tomlString)` — writes raw TOML directly to `mods/<stem>.toml`.
  - `window.viperMod.saveParsed(obj)` — serializes `{ section: { key: value } }` to TOML and saves to `mods/<stem>.toml`.
  - `window.viperMod.onConfig(callback)` — called whenever the config loads or updates.
- **Styling**: Use a transparent background (`background: transparent; color: #f4f6fb;`) so the page blends seamlessly into the dark VIper launcher. See `mods/examples/character-swap/viper_character_swap.ui.html` and `mods/examples/trainer/viper_trainer.ui.html` for reference.

---

## 4. Practical Modding Tips

1. **Never bind actions to `Key::F1`**: VIctory reserves `F1` for its built-in in-game settings overlay and intercepts the keypress before the game or VIper receives it. Use `F3`–`F12`, numpad keys, or modifier chords (`Chord::new(Key::F4).shift()`) instead.
2. **Never panic**: Mods compile with `panic = "abort"`. A panic logs to `viper.log` and terminates the entire game. Always return `viper::Result<()>` and propagate errors with `?`.
3. **Expect `Error::ModelStreaming`**: Models stream asynchronously in GTA VI. If `spawn_vehicle`, `spawn_ped`, or model swap returns `Error::ModelStreaming`, return it directly from your action — VIper automatically retries the action once streaming finishes. Never spin-wait!
4. **Always `#![no_std]`**: Use `core::*` and `alloc::*` (`alloc::string::String`, `alloc::vec::Vec`, `alloc::format!`). Do not pull in `std`-only crates.
5. **Default global overrides to OFF or togglable**: If your mod alters all peds, weather, or physics (e.g. character swaps), default it to `enabled = false` or behind a clear menu toggle so installing the mod doesn't hijack a player's game unexpectedly.
6. **Respect player controls**: Only intercept navigation keys inside `MenuHandler` while the menu is open; never swallow `WASD` or mouse input during normal gameplay.
7. **Check all 3 log files when debugging**:
   - `<game>/viper.log` — mod registration, `viper::log!`, panics, and action errors.
   - `%LOCALAPPDATA%\VIper\launcher.log` — launcher steps, GPU selection, and VIctory runtime output.
   - `%LOCALAPPDATA%\victory\data\<title>\crashes.log` — emulator crash reports.
8. **Keep binaries clean**: Always export release DLLs via `./build.sh <mod-dir>` so no local home-directory paths leak into the `.dll`.
9. **Avoid naming collisions**: Name your crate `viper_<your_mod>` (producing `viper_<your_mod>.dll`) and use lower-case snake_case action names (`a-z`, `0-9`, `_`).
10. **Never guess GTA V timecycle tag names**: When using `DataFileKind::TimecycleModifiers` + `g.set_timecycle_modifier(...)`, GTA VI has its own variable names (unknown XML tags are silently ignored!). For example, vignette is `postfx_vignette_intensity` (NOT `postfx_vignetting_intensity`), and DoF uses a physical camera lens model (`postfx_dof_override_fnumber_blend`, `postfx_dof_fnumber`, `postfx_dof_max_plane_coc`, `postfx_ptfx_dof` — NOT `postfx_dof_blur_near/mid/far`). Read [`references/timecycle-variables.md`](references/timecycle-variables.md) before writing any timecycle XML.

---

## 5. How Uploading / Sharing a Mod Works (Tell the User When Done!)

When you finish building and testing a mod for a user:

1. **Export the release artifacts**:
   - Run `./build.sh <mod-dir>` to produce the clean, path-stripped release DLL at `dist/<mod>.dll`.
   - If you created a custom launcher UI, include `<mod>.ui.html` alongside it (plus an optional thumbnail image and demo video link).
2. **Tell the user how to submit it directly in the VIper Launcher**:
   - Open the **Upload Mod** tab in the VIper Launcher drawer.
   - Fill in the mod's **name**, **version**, **description**, **author name** (plus optional social links), select the exported **`.dll`** (and optional `.ui.html`, thumbnail, and demo video link), and click **Submit Mod Suggestion**.
   - The launcher uploads it directly to the VIper Mod Library under the **`Suggestion`** tag (hidden from regular users until moderators review and approve it, and automatically announced to moderators in Discord).

---

## 6. Requesting Missing VIper APIs / Features

If `crates/viper` lacks a typed API you need while building a mod, **submit a structured feature request** before falling back to raw workarounds or giving up. No login or API key is required — requests are deduplicated and upvoted automatically by normalized API name.

### Check existing requests first
```sh
curl -sS "https://viper-marketplace.viper-mods.workers.dev/api/feature-requests?status=open"
```

### Submit (or upvote) a feature request
```sh
curl -sS -X POST "https://viper-marketplace.viper-mods.workers.dev/api/feature-requests" \
  -H "Content-Type: application/json" \
  -d '{
    "api": "Vehicle::set_neon_color(r: u8, g: u8, b: u8) -> Result<()>",
    "module": "vehicles",
    "use_case": "Under-glow customization in tuning mod",
    "mod": "viper_tuning",
    "native_or_hint": "SET_VEHICLE_NEON_COLOUR",
    "severity": "blocker",
    "workaround": "None"
  }'
```

- **Required fields**: `api` (proposed Rust method signature) and `use_case` (what the mod needs it for).
- **Optional fields**: `module` (`vehicles`, `ped_state`, `world`, `controls`, `hud`, etc.), `mod` (your crate name), `native_or_hint` (RAGE native name, `INPUT_*` name, or struct/RVA hint if known), `severity` (`blocker`, `workaround_exists`, or `nice_to_have`), `workaround`, `agent`.
- **Browse in browser**: `https://viper-marketplace.viper-mods.workers.dev/feature-requests`
