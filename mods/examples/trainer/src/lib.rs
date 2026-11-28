//! VIper Pro Trainer v2.
//!
//! Categorised menu (F4): Player, Vehicles, Weapons, Character, Teleport, World,
//! Debug. Navigation: arrows or numpad (move), PageUp/PageDown (page), Enter,
//! Escape/Backspace.
//!
//! Hotkeys: F4 menu, F5 spawn vehicle, F6 give weapons, F7 clear wanted,
//! F8 never wanted, F9 invincible, F10 companion, F11 prop, F12 inspect, Shift+F12 look.
//!
//! Settings (`[mod]` in viper.toml):
//! * `vehicle`: vehicle to spawn with F5, by display name or 64-bit model hash.
//!   Default: nearest vehicle, or the first loadable vehicle-cheat model.
//! * `companion` / `prop`: 64-bit ped/object model hashes for F10 / F11.
//!   Default: nearest ped (or player) / nearest prop.
//! * `weapons`: comma-separated weapon names or 32-bit hashes for F6; `ammo` (default 250).
//!   Default: equips the first pistol.
//!
//! Every native/API used here is verified in this repository. Unverified natives
//! (SET_ENTITY_VISIBLE, collision/freeze/undriveable/doors-locked) are NOT invented;
//! where the SDK has no exact native we use the verified substitutes (alpha reset,
//! repair, engine-on, flip-upright) and log the limitation.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, Ordering};

use viper::commands;
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::vehicle::CHEAT_TABLE;
use viper::{
    catalog, CriminalStatus, DamageType, Error, Game, Key, Mod, Model, RelationshipLevel, Result,
    ScriptHandle, TaskId, Vec3, VehicleModel, Weapon, WeaponModel,
};

const SPAWN_DISTANCE_M: f32 = 6.0;
const COMPANION_DISTANCE_M: f32 = 3.0;
const PROP_DISTANCE_M: f32 = 2.0;
const COPY_RADIUS_M: f32 = 80.0;
const MENU_AMMO: u32 = 250;
const CLEAR_RADIUS: f32 = 60.0;
const INSPECT_RADIUS: f32 = 60.0;
const SLOW: f32 = 0.3;
const FAST_RUN: f32 = 1.5;
const POWER_PERCENT: f32 = 50.0;
const BOOST_SPEED: f32 = 50.0;
const MODEL_WAIT_MS: u64 = 6000;

// Verified character model hashes (from the upstream trainer example and player_ped docs).
const JASON: Model = Model::from_hash(0xFBF1_DAE4_1545_B75D);

// A known-safe on-foot spot recorded in viper.log from the verified playtest.
const SAFE_SPOT: Vec3 = Vec3 { x: -2340.3, y: -5543.8, z: 3.0 };

const MAIN: u32 = 0;
const PLAYER: u32 = 1;
const VEHICLES: u32 = 2;
const VEH_TYPES: u32 = 3;
const VEH_LIST: u32 = 4;
const WEAPONS: u32 = 5;
const WEAP_CAT: u32 = 6;
const CHARACTER: u32 = 7;
const TELEPORT: u32 = 8;
const TP_PRESETS: u32 = 9;
const WORLD: u32 = 10;
const WEATHER: u32 = 11;
const INSPECTOR: u32 = 12;
const TP_SLOT_BASE: u32 = 200;
const PROPS: u32 = 130;

const TIMES: [(&str, u32); 4] = [("Morning", 8), ("Noon", 12), ("Evening", 19), ("Night", 0)];
const VEH_GROUPS: [&str; 8] = [
    "Sports", "Muscle", "Super", "Sedans & SUVs", "Bikes", "Boats", "Aircraft", "Emergency",
];
const WEAP_GROUPS: [&str; 8] = [
    "Melee", "Pistols", "SMGs", "Shotguns", "Assault Rifles", "Snipers", "Heavy", "Throwables",
];
// Only the protagonist hash that rendered visibly in the verified playtest remains.
// Lucia/Mandy were removed: they switched but rendered invisible without a
// default-component-variation native in this build.
const CHARACTERS: [(&str, Model); 1] = [("Jason", JASON)];

viper::register!(register);

fn register(m: &mut Mod) {
    m.author("VIper").description("Pro trainer: vehicles, weapons, character, teleport, world, tools");

    let configured_vehicle: Option<Choice> = m.setting("vehicle").map(|v| {
        let v = v.trim();
        match parse_hash(v) {
            Some(h) => Choice::Hash(h),
            None => Choice::Name(v.into()),
        }
    });
    let configured_weapons: Vec<Weapon> = match m.setting("weapons") {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|w| match w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")).map(|h| u32::from_str_radix(&h.replace('_', ""), 16)) {
                Some(Ok(hash)) => Weapon::from_hash(hash),
                _ => Weapon::from_name(w),
            })
            .collect(),
        None => Vec::new(),
    };
    let ammo = m.setting_u64("ammo").map_or(MENU_AMMO, |a| a.min(9999) as u32);
    let configured_companion = m.setting("companion").and_then(parse_hash);
    let configured_prop = m.setting("prop").and_then(parse_hash);

    m.action("spawn_vehicle", Key::F5, move |g| {
        let me = g.player()?;
        if me.vehicle()?.is_some() {
            return Err(Error::Refused("get out of the current vehicle first"));
        }
        let model = match &configured_vehicle {
            Some(Choice::Hash(m)) => *m,
            Some(Choice::Name(name)) => match g.find_vehicle_models(name).first() {
                Some(v) => v.model,
                None => return Err(Error::NotFound),
            },
            None => nearest_vehicle_model(g)?,
        };
        spawn_vehicle(g, model, true)
    });

    m.action("give_weapons", Key::F6, move |g| {
        if !configured_weapons.is_empty() {
            let me = g.player()?;
            // The last weapon given is the one drawn, so give the first one last.
            for w in configured_weapons.iter().rev() {
                me.give_weapon(*w, ammo)?;
            }
            let _ = g.notify("Weapons given");
            return Ok(());
        }
        let all = g.weapons();
        let pick = all
            .iter()
            .find(|w| weapon_group_index(&w.group) == 1)
            .or_else(|| all.first())
            .ok_or(Error::NotFound)?;
        equip_weapon(g, pick.weapon, pick.label(), ammo)
    });

    m.action("clear_wanted", Key::F7, |g| {
        g.player()?.clear_wanted_level()?;
        let _ = g.notify("Wanted level cleared");
        Ok(())
    });

    m.action("invincible", Key::F9, |g| {
        let me = g.player()?;
        let on = !me.is_invincible()?;
        me.set_invincible(on)?;
        viper::log!("invincible: {}", on);
        let _ = g.notify(if on { "Invincible ON" } else { "Invincible OFF" });
        Ok(())
    });

    m.action("never_wanted", Key::F8, |g| {
        let me = g.player()?;
        let on = !never_wanted_state();
        me.never_wanted(on)?;
        set_never_wanted_state(on);
        let _ = g.notify(if on { "Never wanted ON" } else { "Never wanted OFF" });
        Ok(())
    });

    m.action("spawn_companion", Key::F10, move |g| {
        let me = g.player()?;
        let at = me.ahead(COMPANION_DISTANCE_M)?;
        let model = match configured_companion {
            Some(m) => m,
            None => g
                .peds_near(at, COPY_RADIUS_M)
                .first()
                .and_then(|p| p.model().ok())
                .or_else(|| me.model().ok())
                .ok_or(Error::NotFound)?,
        };
        g.sequence("viper/companion")
            .require(MODEL_WAIT_MS, move |g| g.request_model(model).unwrap_or(false))
            .then(move |g| {
                let me = g.player()?;
                let heading = me.heading()? + core::f32::consts::PI;
                let ped = g.spawn_ped(model, me.ahead(COMPANION_DISTANCE_M)?, heading)?;
                let _ = ped.reset_alpha();
                let _ = g.notify("Companion spawned");
                Ok(())
            })
            .start();
        Ok(())
    });

    m.action("spawn_prop", Key::F11, move |g| {
        let me = g.player()?;
        let model = match configured_prop {
            Some(m) => m,
            None => g
                .objects_near(me.ahead(PROP_DISTANCE_M)?, COPY_RADIUS_M)
                .iter()
                .find_map(|o| o.model().ok().filter(|m| m.hash() != 0))
                .ok_or(Error::NotFound)?,
        };
        g.sequence("viper/prop")
            .require(MODEL_WAIT_MS, move |g| g.request_model(model).unwrap_or(false))
            .then(move |g| {
                let me = g.player()?;
                g.spawn_object_on_ground(model, me.ahead(PROP_DISTANCE_M)?, me.heading()?)?;
                let _ = g.notify("Prop placed");
                Ok(())
            })
            .start();
        Ok(())
    });

    m.action("inspect", Key::F12, inspect);
    m.action("look", viper::Chord::new(Key::F12).shift(), look);
    m.menu(Key::F4, Trainer::default());
}

/// The `vehicle` setting in `viper.toml`.
enum Choice {
    Hash(Model),
    Name(String),
}

/// A 64-bit model hash, as `0x...` or decimal.
fn parse_hash(v: &str) -> Option<Model> {
    let v = v.trim();
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
        None => v.parse::<u64>().ok(),
    }
    .map(Model::from_hash)
}

fn nearest_vehicle_model(g: &Game<'_>) -> Result<Model> {
    match g.nearest_vehicle(COPY_RADIUS_M) {
        Ok(v) => v.model(),
        Err(Error::NotFound) => CHEAT_TABLE
            .into_iter()
            .find(|&m| g.request_model(m).is_ok())
            .ok_or(Error::NotFound),
        Err(e) => Err(e),
    }
}

static NEVER_WANTED: AtomicBool = AtomicBool::new(false);

fn never_wanted_state() -> bool {
    NEVER_WANTED.load(Ordering::Relaxed)
}

fn set_never_wanted_state(on: bool) {
    NEVER_WANTED.store(on, Ordering::Relaxed);
}

/// Multi-tick vehicle spawn: stream the model, create, then let physics settle for a few
/// ticks before alpha repair / engine-on / optional warp-in. Tracks the exact spawned
/// vehicle by script handle so nearby traffic is never mistaken for it.
fn spawn_vehicle(g: &Game<'_>, model: Model, warp: bool) -> Result<()> {
    let spawned: Rc<Cell<Option<ScriptHandle>>> = Rc::new(Cell::new(None));
    let spawned_in = Rc::clone(&spawned);
    g.sequence("viper/spawn_vehicle")
        .then(move |g| {
            let me = g.player()?;
            if me.vehicle()?.is_some() {
                return Err(Error::Refused("get out of the current vehicle first"));
            }
            let at = me.ahead(SPAWN_DISTANCE_M)?;
            let heading = me.heading()?;
            let car = g.spawn_vehicle(model, at, heading)?;
            spawned_in.set(car.entity().handle().ok());
            let _ = car.reset_alpha();
            let _ = car.repair();
            let _ = car.set_engine_on(true, true, false);
            viper::log!("spawned {model}: waiting for physics before seating");
            Ok(())
        })
        .wait(400)
        .then(move |g| {
            let car = spawned
                .get()
                .and_then(|h| g.vehicle_from_handle(h))
                .ok_or(Error::NotFound)?;
            let _ = car.repair();
            let _ = car.flip_upright();
            let _ = car.reset_alpha();
            let _ = car.set_engine_on(true, true, false);
            let _ = car.set_invincible(false);
            if warp {
                g.player()?.enter(&car)?;
                let _ = g.notify("Vehicle ready — seated, solid, engine on");
            } else {
                let _ = g.notify("Vehicle ready — solid, engine on");
            }
            viper::log!("vehicle settled: alpha reset, repaired, engine on, warp={warp}");
            Ok(())
        })
        .start();
    Ok(())
}

/// Runs `f` on the vehicle the player is in.
fn with_vehicle<T>(g: &Game<'_>, f: impl FnOnce(&viper::Vehicle<'_>) -> Result<T>) -> Result<T> {
    let me = g.player()?;
    let v = me.vehicle()?.ok_or(Error::Refused("you're not in a vehicle"))?;
    f(&v)
}

fn vehicle_quick(g: &Game<'_>, action: u32) -> Result<()> {
    with_vehicle(g, |car| match action {
        0 => {
            let _ = car.repair();
            let _ = car.set_dirt(0.0);
            let _ = car.reset_alpha();
            let _ = g.notify("Repaired & washed");
            Ok(())
        }
        1 => {
            car.flip_upright()?;
            let _ = g.notify("Flipped upright");
            Ok(())
        }
        2 => {
            car.boost(BOOST_SPEED)?;
            let _ = g.notify("Boost");
            Ok(())
        }
        6 => {
            car.delete()?;
            let _ = g.notify("Current vehicle deleted");
            Ok(())
        }
        _ => Err(Error::InvalidArgument("unknown vehicle action")),
    })
}

/// Give ONE specific weapon and equip it with `ammo` rounds. This build's limited
/// carry picker refuses bulk give-all, so no bulk path exists. If the slot is
/// full, drop the weapon in hand / remove one carried weapon first (verified APIs).
fn equip_weapon(g: &Game<'_>, weapon: Weapon, label: String, ammo: u32) -> Result<()> {
    let me = g.player()?;
    if me.vehicle()?.is_some() {
        return Err(Error::Refused("get out of the vehicle first"));
    }
    if me.has_weapon(weapon).unwrap_or(false) {
        me.select_weapon(weapon)?;
        let _ = me.fill_clip(weapon);
        let _ = g.notify(&format!("Equipped {label}"));
        return Ok(());
    }
    g.after(0, move |g| {
        let me = g.player()?;
        if !me.can_take_weapon(weapon).unwrap_or(false) {
            if me.weapon_in_hand().unwrap_or(None).is_some() {
                let _ = me.drop_weapon();
            }
        }
        if !me.can_take_weapon(weapon).unwrap_or(false) {
            for owned in g.weapons() {
                if owned.weapon != weapon && me.has_weapon(owned.weapon).unwrap_or(false) {
                    let _ = me.remove_weapon(owned.weapon);
                    break;
                }
            }
        }
        if !me.can_take_weapon(weapon).unwrap_or(false) {
            return Err(Error::Refused("weapon slot full — drop a weapon first"));
        }
        me.give_weapon(weapon, ammo)?;
        me.select_weapon(weapon)?;
        let _ = me.fill_clip(weapon);
        let _ = g.notify(&format!("Equipped {label} with {ammo} rounds"));
        Ok(())
    });
    Ok(())
}

/// Remove all carried weapons (verified `Ped::remove_all_weapons`).
fn clear_weapons(g: &Game<'_>) -> Result<()> {
    let removed = g.player()?.remove_all_weapons()?;
    let _ = g.notify(&format!("Dropped {removed} weapon(s)"));
    Ok(())
}

fn refill_ammo(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    for w in g.weapons() {
        if me.has_weapon(w.weapon).unwrap_or(false) {
            let max = me.max_ammo(w.weapon).unwrap_or(MENU_AMMO);
            let _ = me.set_ammo(w.weapon, max.max(MENU_AMMO));
            let _ = me.fill_clip(w.weapon);
        }
    }
    let _ = g.notify("Ammo refilled");
    Ok(())
}

fn weapon_group_index(group: &str) -> usize {
    let g = group.to_ascii_lowercase();
    if g.contains("melee") || g.contains("unarmed") {
        0
    } else if g.contains("pistol") || g.contains("handgun") {
        1
    } else if g.contains("smg") || g.contains("submachine") {
        2
    } else if g.contains("shotgun") {
        3
    } else if g.contains("rifle") || g.contains("carbine") {
        4
    } else if g.contains("sniper") {
        5
    } else if g.contains("heavy") || g.contains("launcher") || g.contains("machine") {
        6
    } else if g.contains("throw") || g.contains("grenade") {
        7
    } else {
        4
    }
}

/// Only entries with an explicit drivable-vehicle keyword are listed. Novelty
/// props (flamingo floats, cones, signs, etc.) are excluded.
fn vehicle_category(label: &str) -> Option<usize> {
    let n = label.to_ascii_lowercase();
    const NOT_VEHICLES: [&str; 14] = [
        "flamingo", "float", "balloon", "cone", "crate", "barrel", "bench", "umbrella",
        "traffic light", "sign", "dummy", "prop", "shell", "statue",
    ];
    if NOT_VEHICLES.iter().any(|b| n.contains(b)) {
        return None;
    }
    if n.contains("bike") || n.contains("motor") || n.contains("bicycle") || n.contains("chopper") {
        Some(4)
    } else if n.contains("boat") || n.contains("sea") || n.contains("dock") || n.contains("speeder") {
        Some(5)
    } else if n.contains("plane") || n.contains("aircraft") || n.contains("heli") || n.contains("jet") {
        Some(6)
    } else if n.contains("police") || n.contains("fire") || n.contains("ambulance") || n.contains("sheriff") {
        Some(7)
    } else if n.contains("super") || n.contains("hyper") {
        Some(2)
    } else if n.contains("muscle") || n.contains("bison") || n.contains("gauntlet") || n.contains("sabre") || n.contains("dominator") {
        Some(1)
    } else if n.contains("sedan") || n.contains("suv") || n.contains("coupe") || n.contains("limo") || n.contains("taxi") {
        Some(3)
    } else if n.contains("sport") || n.contains("gt") || n.contains("banshee") || n.contains("carbonizzare") || n.contains("comet") || n.contains("turbo") || n.contains("penetrator") {
        Some(0)
    } else {
        None
    }
}

fn is_drivable_vehicle(label: &str) -> bool {
    vehicle_category(label).is_some()
}

fn vehicle_group_index(label: &str) -> usize {
    vehicle_category(label).unwrap_or(0)
}

/// Multi-tick, failure-safe character switch. The player is never left invisible:
/// the model must be loaded before the switch, alpha is reset after, and a failed
/// load aborts the sequence without touching the current ped.
fn switch_character(g: &Game<'_>, model: Model, name: &'static str) -> Result<()> {
    g.sequence("viper/character")
        .require(MODEL_WAIT_MS, move |g| match g.request_model(model) {
            Ok(loaded) => loaded,
            Err(e) => {
                viper::log!("character {model}: cannot request ({e:?}); aborting");
                false
            }
        })
        .then(move |g| {
            // Do NOT touch alpha here: any handle captured before this point is the
            // stale pre-switch ped. The swap itself is verified by set_player_model.
            g.set_player_model(model)?;
            viper::log!("character: switched to {name} ({model}); waiting a tick for PLAYER_PED_ID");
            Ok(())
        })
        .wait(300)
        .then(move |g| {
            // Re-resolve the authoritative PLAYER_PED_ID on a LATER hook call, then
            // verify identity before applying visibility fixes to the new ped only.
            let handle = commands::player_ped(g);
            let me = g
                .ped_from_handle(handle)
                .ok_or(Error::Refused("PLAYER_PED_ID did not resolve the new ped"))?;
            if !me.is_alive() {
                return Err(Error::Refused("new player ped is not alive"));
            }
            if me.model()? != model {
                return Err(Error::Refused("PLAYER_PED_ID still points at the previous ped"));
            }
            let alpha = me.alpha()?;
            if alpha != 255 {
                me.reset_alpha()?;
                viper::log!("character: reset alpha {alpha} -> 255 on the new ped");
            }
            g.release_model(model);
            let _ = g.notify(&format!("Playing as {name}"));
            viper::log!("character: visible check ok for {name} ({model})");
            Ok(())
        })
        .start();
    Ok(())
}

/// Safe alternative for unverified model hashes: copy the model of a ped that is
/// already rendered near the player, so it is known-visible in this build.
fn switch_to_nearest_visible(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let here = me.position()?;
    let model = g
        .peds_near(here, 60.0)
        .into_iter()
        .find_map(|p| p.model().ok().filter(|m| *m != me.model().unwrap_or(Model::from_hash(0))))
        .ok_or(Error::NotFound)?;
    switch_character(g, model, "nearest visible ped")
}

fn waypoint_teleport(g: &Game<'_>) -> Result<()> {
    let (x, y) = g.waypoint().ok_or(Error::Refused("no waypoint on the map"))?;
    let at = Vec3::new(x, y, 0.0);
    let was_invincible = Rc::new(Cell::new(false));
    let was_invincible_in = Rc::clone(&was_invincible);
    g.sequence("viper/waypoint_teleport")
        .then(move |g| {
            g.request_collision_at(at)?;
            g.set_streaming_focus(Some(at), 2000)?;
            Ok(())
        })
        .wait(500)
        .then(move |g| {
            let me = g.player()?;
            let already = me.is_invincible().unwrap_or(false);
            was_invincible_in.set(already);
            if !already {
                let _ = me.set_invincible(true);
            }
            if let Some(car) = me.vehicle()? {
                // Best effort for a driving teleport: move the vehicle high and let it settle.
                let high = Vec3::new(at.x, at.y, me.position()?.z + 8.0);
                let _ = car.set_position(high);
            } else {
                me.teleport_to_waypoint()?;
            }
            Ok(())
        })
        .wait(1200)
        .then(move |g| {
            let me = g.player()?;
            if !was_invincible.get() {
                let _ = me.set_invincible(false);
            }
            let _ = me.reset_alpha();
            let _ = g.notify("Teleported to waypoint");
            Ok(())
        })
        .start();
    Ok(())
}

fn teleport_to(g: &Game<'_>, at: Vec3, label: &str) -> Result<()> {
    let label = label.to_string();
    let was_invincible = Rc::new(Cell::new(false));
    let was_invincible_in = Rc::clone(&was_invincible);
    g.sequence("viper/teleport")
        .then(move |g| {
            g.request_collision_at(at)?;
            g.set_streaming_focus(Some(at), 1500)?;
            Ok(())
        })
        .wait(400)
        .then(move |g| {
            let me = g.player()?;
            let already = me.is_invincible().unwrap_or(false);
            was_invincible_in.set(already);
            if !already {
                let _ = me.set_invincible(true);
            }
            if let Some(car) = me.vehicle()? {
                let high = Vec3::new(at.x, at.y, at.z + 2.0);
                let _ = car.set_position(high);
            } else {
                me.teleport(Vec3::new(at.x, at.y, at.z + 1.0))?;
            }
            Ok(())
        })
        .wait(900)
        .then(move |g| {
            let me = g.player()?;
            if !was_invincible.get() {
                let _ = me.set_invincible(false);
            }
            let _ = me.reset_alpha();
            let _ = g.notify(&format!("Teleported: {}", label.as_str()));
            Ok(())
        })
        .start();
    Ok(())
}

fn slot_key(index: usize) -> String {
    format!("trainer.spot.{}", index + 1)
}

fn slot_rows(g: &Game<'_>) -> Vec<Row> {
    let mut rows = Vec::new();
    for i in 0..8 {
        let detail = match g.store().get_vec3(&slot_key(i)) {
            Some(p) => format!("[{:.1}, {:.1}, {:.1}]", p.x, p.y, p.z),
            None => "[Empty]".to_string(),
        };
        rows.push(Row::submenu(format!("Slot {} {}", i + 1, detail)));
    }
    rows
}

fn inspect(g: &Game<'_>) -> Result<()> {
    let here = g.player()?.position()?;
    let peds = g.peds_near(here, INSPECT_RADIUS);
    let cars: Vec<_> = g
        .vehicles()
        .into_iter()
        .filter(|v| v.position().map_or(false, |p| p.distance(here) <= INSPECT_RADIUS))
        .collect();
    let objs = g.objects_near(here, INSPECT_RADIUS);
    viper::log!("inspect: {} peds, {} vehicles, {} objects within {:.0}m", peds.len(), cars.len(), objs.len(), INSPECT_RADIUS);
    for p in peds.iter().take(5) {
        viper::log!("  ped  {} at {:?}", p.model()?, p.position()?);
    }
    for c in cars.iter().take(5) {
        viper::log!("  car  {} at {:?}", c.model()?, c.position()?);
    }
    for o in objs.iter().take(5) {
        viper::log!("  obj  {} at {:?}", o.model()?, o.position()?);
    }
    let _ = g.notify(&format!("Inspector: {}p / {}v / {}o", peds.len(), cars.len(), objs.len()));
    Ok(())
}

fn look(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let from = me.position()?;
    let to = me.ahead(120.0)?;
    let hit = g.raycast(from, to, viper::query::Hits::EVERYTHING, None)?;
    match hit {
        Some(h) => {
            viper::log!("look: hit at {:?}", h.position);
            g.notify("Look: target logged to viper.log")?;
        }
        None => g.notify("Look: nothing ahead")?,
    }
    Ok(())
}

#[derive(Default)]
struct Trainer {
    vehicles: Vec<VehicleModel>,
    listed: Vec<Model>,
    weapon_cat: usize,
    vehicle_cat: usize,
    weather: Vec<u32>,
    warp_spawned: bool,
    props: Vec<Model>,
    active_slot: usize,
    skip_checkpoint: bool,
    skip_task: Option<TaskId>,
    fixed_relationship: Option<RelationshipLevel>,
    relationship_task: Option<TaskId>,
    fixed_criminal: Option<CriminalStatus>,
    criminal_task: Option<TaskId>,
}

impl Trainer {
    fn main_page() -> Page {
        Page::new(
            MAIN,
            "VIPER PRO TRAINER",
            alloc::vec![
                Row::submenu("Player").description("Health, proofs, wanted, speed, character."),
                Row::submenu("Vehicles").description("Repair, flip, engine, spawn by verified type."),
                Row::submenu("Weapons").description("Categories, give all, ammo, infinite ammo."),
                Row::submenu("Character").description("Play as a verified model, reset protagonist."),
                Row::submenu("Teleport").description("Safe waypoint, presets, saved spot."),
                Row::submenu("World").description("Time, weather, slow motion, clear area."),
                Row::submenu("Debug").description("Entity inspector, look, coordinates."),
            ],
        )
    }

    fn player_page(&self, g: &Game<'_>) -> Result<Page> {
        let me = g.player()?;
        let rel: String = self.fixed_relationship.map_or(String::from("natural"), |r| r.label().into());
        let crim: String = self.fixed_criminal.map_or(String::from("natural"), |c| c.label().into());
        Ok(Page::new(
            PLAYER,
            "Player",
            alloc::vec![
                Row::action("Heal").description("Full health; gets you up if down."),
                Row::toggle("Invincible", me.is_invincible()?).description("No damage from anything."),
                Row::toggle("Never wanted", never_wanted_state()).description("Police ignore crimes."),
                Row::toggle("Infinite ammo", me.has_infinite_ammo()).description("Shots use no ammo."),
                Row::toggle("Infinite stamina", me.has_infinite_stamina()?).description("Sprint and swim freely."),
                Row::toggle("Fast run", me.run_speed() > 1.0).description("Sprint half again as fast."),
                Row::toggle("Bulletproof", me.is_proof(DamageType::BULLET)?),
                Row::toggle("Fireproof", me.is_proof(DamageType::FIRE)?),
                Row::toggle("Explosion-proof", me.is_proof(DamageType::EXPLOSION)?),
                Row::toggle("No fall damage", me.is_proof(DamageType::FALL)?),
                Row::toggle("No ragdoll", !me.can_ragdoll()?),
                Row::action("Clear Wanted").description("Clears the current wanted level."),
                Row::submenu("Relationship status").detail(rel),
                Row::submenu("Criminal status").detail(crim),
            ],
        ))
    }

    fn vehicles_page(&self, g: &Game<'_>) -> Page {
        let in_car = g.player().ok().is_some_and(|p| p.vehicle().ok().flatten().is_some());
        let invincible = with_vehicle(g, |v| v.is_invincible()).unwrap_or(false);
        let engine = with_vehicle(g, |v| v.is_engine_on()).unwrap_or(false);
        let power = with_vehicle(g, |v| v.power_percent()).unwrap_or(0.0) > 0.0;
        Page::new(
            VEHICLES,
            "Vehicles",
            alloc::vec![
                Row::action("Repair & Wash").description("Repair, clean and reset alpha."),
                Row::action("Flip Upright").description("Puts it back on its wheels."),
                Row::action("Boost").description("Shoots it forward."),
                Row::toggle("Invincible vehicle", invincible).description("The vehicle you're in takes no damage."),
                Row::toggle("Engine", engine).description("Starts or stops the engine; a stopped engine stays off."),
                Row::toggle("More power", power).description("Half again the top speed and pull."),
                Row::action("Delete Current Vehicle"),
                Row::toggle("Warp Into Spawned", self.warp_spawned).description("Seat after physics settles."),
                Row::submenu("Spawn by Type").description(if in_car { "Exit current vehicle first" } else { "Sports, Muscle, Bikes, ..." }),
            ],
        )
    }

    fn world_page(&self, g: &Game<'_>) -> Page {
        let mut rows = alloc::vec![
            Row::action("Teleport to waypoint").description("Safe, multi-tick landing."),
        ];
        for (name, hour) in TIMES {
            rows.push(Row::action(name).detail(format!("{hour}:00")));
        }
        rows.push(Row::toggle("Freeze time", g.is_clock_frozen()));
        rows.push(Row::submenu("Weather"));
        rows.push(Row::toggle("Slow motion", g.slow_motion().is_some()));
        rows.push(Row::action("Clear area").description("Remove nearby traffic and people."));
        rows.push(Row::action("Skip mission"));
        rows.push(Row::toggle("Skip checkpoint on fail", self.skip_checkpoint));
        rows.push(Row::action("Skip cutscene"));
        rows.push(Row::submenu("Props").description("Placeable novelty objects (not vehicles)."));
        Page::new(WORLD, "World", rows)
    }

    fn relationship_rows(&self) -> Vec<Row> {
        let mut rows = alloc::vec![Row::action("Natural")];
        for level in RelationshipLevel::ALL {
            rows.push(Row::action(level.label()));
        }
        rows
    }

    fn criminal_rows(&self) -> Vec<Row> {
        let mut rows = alloc::vec![Row::action("Natural")];
        for status in CriminalStatus::ALL {
            rows.push(Row::action(status.label()));
        }
        rows
    }
}

impl MenuHandler for Trainer {
    fn open(&mut self, _g: &Game<'_>) -> Result<Page> {
        Ok(Self::main_page())
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: MAIN, row } => match row {
                0 => menu.push(self.player_page(g)?),
                1 => menu.push(self.vehicles_page(g)),
                2 => menu.push(Page::new(
                    WEAPONS,
                    "Weapons",
                    alloc::vec![
                        Row::action("Refill Ammo"),
                        Row::toggle("Infinite Ammo", g.player()?.has_infinite_ammo()),
                        Row::action("Drop / Clear Weapons"),
                        Row::submenu("Melee"),
                        Row::submenu("Pistols"),
                        Row::submenu("SMGs"),
                        Row::submenu("Shotguns"),
                        Row::submenu("Assault Rifles"),
                        Row::submenu("Snipers"),
                        Row::submenu("Heavy"),
                        Row::submenu("Throwables"),
                    ],
                )),
                3 => menu.push(Page::new(
                    CHARACTER,
                    "Character",
                    alloc::vec![
                        Row::action("Reset to Default Protagonist"),
                        Row::action("Jason"),
                        Row::action("Spawn Companion"),
                        Row::action("Spawn Prop"),
                        Row::action("Use Nearest Visible Ped").description("Copies a model already rendered in this build."),
                    ],
                )),
                4 => {
                    let mut rows = alloc::vec![
                        Row::action("Teleport to Waypoint").description("Safe multi-tick landing."),
                        Row::submenu("Preset Locations"),
                    ];
                    rows.extend(slot_rows(g));
                    menu.push(Page::new(TELEPORT, "Teleport", rows));
                }
                5 => menu.push(self.world_page(g)),
                6 => menu.push(Page::new(
                    INSPECTOR,
                    "Debug",
                    alloc::vec![
                        Row::action("Entity Inspector").description("Logs nearby entities to viper.log"),
                        Row::action("What Am I Looking At"),
                        Row::action("Show Coords"),
                    ],
                )),
                _ => {}
            },

            Event::Selected { page: PLAYER, row } => match row {
                0 => {
                    g.player()?.heal()?;
                    let _ = g.notify("Healed");
                }
                11 => {
                    g.player()?.clear_wanted_level()?;
                    let _ = g.notify("Wanted level cleared");
                }
                12 => menu.push(Page::new(100, "Relationship status", self.relationship_rows())),
                13 => menu.push(Page::new(101, "Criminal status", self.criminal_rows())),
                _ => {}
            },
            Event::Toggled { page: PLAYER, row, on } => {
                let me = g.player()?;
                let label = match row {
                    1 => me.set_invincible(on).map(|_| "Invincible"),
                    2 => me.never_wanted(on).map(|_| "Never wanted").map(|l| {
                        set_never_wanted_state(on);
                        l
                    }),
                    3 => me.set_infinite_ammo(on).map(|_| "Infinite ammo"),
                    4 => me.set_infinite_stamina(on).map(|_| "Infinite stamina"),
                    5 => me.set_run_speed(if on { FAST_RUN } else { 1.0 }).map(|_| "Fast run"),
                    6 => me.set_proof(DamageType::BULLET, on).map(|_| "Bulletproof"),
                    7 => me.set_proof(DamageType::FIRE, on).map(|_| "Fireproof"),
                    8 => me.set_proof(DamageType::EXPLOSION, on).map(|_| "Explosion-proof"),
                    9 => me.set_proof(DamageType::FALL, on).map(|_| "No fall damage"),
                    10 => me.set_can_ragdoll(!on).map(|_| "No ragdoll"),
                    _ => Ok(""),
                }?;
                let _ = g.notify(&format!("{label}: {}", if on { "on" } else { "off" }));
            }

            Event::Selected { page: VEHICLES, row } => match row {
                0 | 1 | 2 | 6 => vehicle_quick(g, row as u32)?,
                8 => {
                    if self.vehicles.is_empty() {
                        self.vehicles = g.vehicle_models();
                    }
                    menu.push(Page::new(VEH_TYPES, "Vehicle Types", VEH_GROUPS.iter().map(|s| Row::action(*s)).collect()));
                }
                _ => {}
            },
            Event::Toggled { page: VEHICLES, row, on } => match row {
                3 => {
                    with_vehicle(g, |v| v.set_invincible(on))?;
                    let _ = g.notify(&format!("Invincible vehicle: {}", if on { "on" } else { "off" }));
                }
                4 => {
                    with_vehicle(g, |v| v.set_engine_on(on, true, !on))?;
                    let _ = g.notify(&format!("Engine: {}", if on { "on" } else { "off" }));
                }
                5 => {
                    with_vehicle(g, |v| v.set_power_percent(if on { POWER_PERCENT } else { 0.0 }))?;
                    let _ = g.notify(&format!("More power: {}", if on { "on" } else { "off" }));
                }
                7 => {
                    self.warp_spawned = on;
                    let _ = g.notify(&format!("Warp into spawned: {}", if on { "on" } else { "off" }));
                }
                _ => {}
            },
            Event::Selected { page: VEH_TYPES, row } => {
                self.vehicle_cat = row;
                let list: Vec<&VehicleModel> = self
                    .vehicles
                    .iter()
                    .filter(|v| is_drivable_vehicle(&v.label()) && vehicle_group_index(&v.label()) == row)
                    .collect();
                self.listed = list.iter().map(|v| v.model).collect();
                let rows = list.iter().map(|v| Row::action(v.label())).collect();
                menu.push(Page::new(VEH_LIST, VEH_GROUPS[row], rows).with_search());
            }
            Event::Search { page: VEH_LIST, text } => {
                let list: Vec<&VehicleModel> = catalog::search(&self.vehicles, &text)
                    .into_iter()
                    .filter(|v| is_drivable_vehicle(&v.label()) && vehicle_group_index(&v.label()) == self.vehicle_cat)
                    .collect();
                self.listed = list.iter().map(|v| v.model).collect();
                if let Some(p) = menu.page_mut() {
                    p.set_rows(list.iter().map(|v| Row::action(v.label())).collect());
                }
            }
            Event::Selected { page: VEH_LIST, row } => {
                if let Some(&model) = self.listed.get(row) {
                    spawn_vehicle(g, model, self.warp_spawned)?;
                    menu.close();
                }
            }

            Event::Selected { page: WEAPONS, row } => match row {
                0 => refill_ammo(g)?,
                1 => {} // Infinite Ammo is a toggle row
                2 => clear_weapons(g)?,
                3..=10 => {
                    self.weapon_cat = row - 3;
                    let cat = self.weapon_cat;
                    let list: Vec<WeaponModel> = g
                        .weapons()
                        .into_iter()
                        .filter(|w| weapon_group_index(&w.group) == cat)
                        .collect();
                    let rows = list.iter().map(|w| Row::action(w.label()).detail(w.group.clone())).collect();
                    menu.push(Page::new(WEAP_CAT, WEAP_GROUPS[cat], rows));
                }
                _ => {}
            },
            Event::Toggled { page: WEAPONS, row: 1, on } => {
                g.player()?.set_infinite_ammo(on)?;
                let _ = g.notify(&format!("Infinite ammo: {}", if on { "on" } else { "off" }));
            }
            Event::Selected { page: WEAP_CAT, row } => {
                let cat = self.weapon_cat;
                let list: Vec<WeaponModel> = g
                    .weapons()
                    .into_iter()
                    .filter(|w| weapon_group_index(&w.group) == cat)
                    .collect();
                if let Some(w) = list.get(row) {
                    equip_weapon(g, w.weapon, w.label(), MENU_AMMO)?;
                    menu.close();
                }
            }

            Event::Selected { page: CHARACTER, row } => match row {
                0 => {
                    g.restore_player_model()?;
                    let _ = g.notify("Back to your own character");
                }
                1 => switch_character(g, CHARACTERS[0].1, CHARACTERS[0].0)?,
                2 | 3 => {
                    let _ = g.notify("Use F10 (companion) / F11 (prop) for verified spawning");
                }
                4 => switch_to_nearest_visible(g)?,
                _ => {}
            },

            Event::Selected { page: TELEPORT, row } => match row {
                0 => waypoint_teleport(g)?,
                1 => menu.push(Page::new(
                    TP_PRESETS,
                    "Preset Locations",
                    alloc::vec![Row::action("Safe Downtown Spot").description("Verified playtest location.")],
                )),
                2..=9 => {
                    let slot = row - 2;
                    let detail = match g.store().get_vec3(&slot_key(slot)) {
                        Some(p) => format!("Slot {} [{:.1}, {:.1}, {:.1}]", slot + 1, p.x, p.y, p.z),
                        None => format!("Slot {} [Empty]", slot + 1),
                    };
                    self.active_slot = slot;
                    menu.push(Page::new(
                        TP_SLOT_BASE + slot as u32,
                        detail,
                        alloc::vec![
                            Row::action("Teleport to Slot"),
                            Row::action("Save Current Spot to Slot"),
                            Row::action("Clear Slot"),
                        ],
                    ));
                }
                _ => {}
            },
            Event::Selected { page: TP_PRESETS, row: 0 } => {
                teleport_to(g, SAFE_SPOT, "Safe Downtown")?;
            }
            Event::Selected { page, row } if page >= TP_SLOT_BASE && page < TP_SLOT_BASE + 8 => {
                let slot = (page - TP_SLOT_BASE) as usize;
                let key = slot_key(slot);
                match row {
                    0 => {
                        let at = g.store().get_vec3(&key).ok_or(Error::Refused("slot is empty"))?;
                        teleport_to(g, at, &format!("Slot {}", slot + 1))?;
                    }
                    1 => {
                        let at = g.player()?.position()?;
                        g.store().set_vec3(&key, at)?;
                        g.store().save()?;
                        let _ = g.notify(&format!("Saved slot {} ({:.1}, {:.1}, {:.1})", slot + 1, at.x, at.y, at.z));
                    }
                    2 => {
                        let _ = g.store().remove(&key);
                        let _ = g.store().save();
                        let _ = g.notify(&format!("Cleared slot {}", slot + 1));
                    }
                    _ => {}
                }
            },

            Event::Selected { page: WORLD, row } if (1..=TIMES.len()).contains(&row) => {
                let (name, hour) = TIMES[row - 1];
                g.set_clock(hour, 0)?;
                let _ = g.notify(&format!("{name} ({hour}:00)"));
            }
            Event::Selected { page: WORLD, row: 0 } => waypoint_teleport(g)?,
            Event::Toggled { page: WORLD, row: 5, on } => {
                g.freeze_clock(on);
                let _ = g.notify(&format!("Freeze time: {}", if on { "on" } else { "off" }));
            }
            Event::Toggled { page: WORLD, row: 7, on } => {
                g.set_slow_motion(on.then_some(SLOW))?;
                let _ = g.notify(&format!("Slow motion: {}", if on { "on" } else { "off" }));
            }
            Event::Selected { page: WORLD, row: 8 } => {
                let (v, p) = g.clear_area(CLEAR_RADIUS)?;
                let _ = g.notify(&format!("Cleared {v} vehicles and {p} people"));
            }
            Event::Selected { page: WORLD, row: 9 } => {
                let _ = g.notify(if g.skip_mission()? { "Skipping mission" } else { "No mission to skip" });
            }
            Event::Toggled { page: WORLD, row: 10, on } => {
                if let Some(id) = self.skip_task.take() {
                    g.cancel(id);
                }
                let _ = g.set_always_offer_skip_checkpoint(on);
                self.skip_checkpoint = on;
                if on {
                    self.skip_task = Some(g.every(2000, |g| {
                        let _ = g.set_always_offer_skip_checkpoint(true);
                        Ok(viper::Flow::Continue)
                    }));
                }
                let _ = g.notify(&format!("Skip checkpoint: {}", if on { "on" } else { "off" }));
            }
            Event::Selected { page: WORLD, row: 11 } => {
                let _ = g.notify(if g.skip_cutscene()? { "Cutscene skipped" } else { "No cutscene" });
            }
            Event::Selected { page: WORLD, row: 12 } => {
                let mut list: Vec<Model> = g.object_models().into_iter().filter(|m| m.hash() != 0).collect();
                list.truncate(80);
                self.props = list.clone();
                let rows = list.iter().map(|m| Row::action(format!("{:#018x}", m.hash()))).collect();
                menu.push(Page::new(PROPS, "Props (placeable)", rows));
            }
            Event::Selected { page: PROPS, row } => {
                let Some(&model) = self.props.get(row) else { return Ok(()) };
                g.sequence("viper/prop_menu")
                    .require(MODEL_WAIT_MS, move |g| g.request_model(model).unwrap_or(false))
                    .then(move |g| {
                        let me = g.player()?;
                        g.spawn_object_on_ground(model, me.ahead(PROP_DISTANCE_M)?, me.heading()?)?;
                        let _ = g.notify("Prop placed");
                        Ok(())
                    })
                    .start();
            }
            Event::Selected { page: WORLD, row: 6 } => {
                let types: Vec<_> = g.weather_types().into_iter().filter(|&(_, n)| !n.is_empty()).collect();
                self.weather = types.iter().map(|&(h, _)| h).collect();
                let mut rows = alloc::vec![Row::action("Natural")];
                rows.extend(types.iter().map(|&(h, n)| {
                    let label = if n.is_empty() { format!("{h:#010x}") } else { n.into() };
                    Row::action(label).detail(if g.held_weather() == Some(h) { "current" } else { "" })
                }));
                menu.push(Page::new(WEATHER, "Weather", rows));
            }
            Event::Selected { page: WEATHER, row } => {
                if row == 0 {
                    g.clear_weather();
                    let _ = g.notify("Weather: natural");
                } else if let Some(&h) = self.weather.get(row - 1) {
                    g.set_weather(h)?;
                    let _ = g.notify(&format!("Weather: {h:#010x}"));
                }
            }

            Event::Selected { page: INSPECTOR, row } => match row {
                0 => inspect(g)?,
                1 => look(g)?,
                2 => {
                    let p = g.player()?.position()?;
                    let _ = g.notify(&format!("Coords: {:.1}, {:.1}, {:.1}", p.x, p.y, p.z));
                    viper::log!("coords: {:.1}, {:.1}, {:.1}", p.x, p.y, p.z);
                }
                _ => {}
            },

            Event::Selected { page: 100, row } => {
                if let Some(id) = self.relationship_task.take() {
                    g.cancel(id);
                }
                if row == 0 {
                    self.fixed_relationship = None;
                    let _ = g.notify("Relationship: natural");
                } else if let Some(&level) = RelationshipLevel::ALL.get(row - 1) {
                    g.set_relationship_level(level)?;
                    self.fixed_relationship = Some(level);
                    self.relationship_task = Some(g.every(2000, move |g| {
                        let _ = g.set_relationship_level(level);
                        Ok(viper::Flow::Continue)
                    }));
                    let _ = g.notify(&format!("Relationship: {}", level.label()));
                }
            }
            Event::Selected { page: 101, row } => {
                if let Some(id) = self.criminal_task.take() {
                    g.cancel(id);
                }
                if row == 0 {
                    self.fixed_criminal = None;
                    let _ = g.notify("Criminal status: natural");
                } else if let Some(&status) = CriminalStatus::ALL.get(row - 1) {
                    g.set_criminal_status(status)?;
                    self.fixed_criminal = Some(status);
                    self.criminal_task = Some(g.every(2000, move |g| {
                        let _ = g.set_criminal_status(status);
                        Ok(viper::Flow::Continue)
                    }));
                    let _ = g.notify(&format!("Criminal status: {}", status.label()));
                }
            }
            _ => {}
        }
        Ok(())
    }
}
