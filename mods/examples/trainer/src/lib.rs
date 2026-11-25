//! A trainer, as an example VIper mod.
//!
//! | Action          | Default | What it does                                                         |
//! |-----------------|---------|----------------------------------------------------------------------|
//! | `spawn_vehicle` | F5      | Spawns a vehicle 5 m ahead of the player and seats them in it.        |
//! | `give_weapons`  | F6      | Gives the configured weapons with ammo and draws the first.           |
//! | `clear_wanted`  | F7      | Clears the wanted level.                                              |
//! | `never_wanted`  | F8      | Toggles "never wanted" (no wanted level, police ignore your crimes).  |
//!
//! Settings (`[mod]` in viper.toml):
//! * `vehicle`: 64-bit model hash to spawn. Default: the model of the nearest vehicle, or the first
//!   model of the game's own vehicle cheats when no vehicle is near.
//! * `weapons`: comma-separated weapon names (default `WEAPON_PISTOL`); `ammo` (default 250).
//!
//! A model that isn't streamed in is spawned through the game's vehicle cheat, which loads it: that
//! vehicle appears next to the player a moment later, unseated, and the game counts a cheat as used.

#![no_std]

extern crate alloc;

use alloc::vec::Vec;

use viper::{vehicle, weapon, Error, Game, Key, Mod, Model, Result, Weapon};

/// How far ahead of the player the vehicle appears.
const SPAWN_DISTANCE_M: f32 = 5.0;
/// How far to look for a vehicle to copy when no model is configured.
const COPY_RADIUS_M: f32 = 80.0;

viper::register!(register);

fn register(m: &mut Mod) {
    let configured: Option<Model> = m.setting_u64("vehicle").map(Model::from_hash);
    let weapons: Vec<Weapon> = match m.setting("weapons") {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Weapon::from_name)
            .collect(),
        None => alloc::vec![weapon!("WEAPON_PISTOL")],
    };
    let ammo = m.setting_u64("ammo").map_or(250, |a| a.min(9999) as u32);

    m.action("spawn_vehicle", Key::F5, move |g| {
        let me = g.player()?;
        if me.vehicle()?.is_some() {
            return Err(Error::Refused("already in a vehicle"));
        }
        let model = match configured {
            Some(m) => m,
            None => nearest_vehicle_model(g)?,
        };
        match g.spawn_vehicle(model, me.ahead(SPAWN_DISTANCE_M)?, me.heading()?) {
            Ok(car) => me.enter(&car),
            // Not streamed in: let the game's vehicle cheat load and place it.
            Err(Error::ModelStreaming) => g.spawn_vehicle_cheat(model),
            Err(e) => Err(e),
        }
    });

    m.action("give_weapons", Key::F6, move |g| {
        let me = g.player()?;
        // The last weapon given is the one drawn, so give the first one last.
        for w in weapons.iter().rev() {
            me.give_weapon(*w, ammo)?;
        }
        Ok(())
    });

    m.action("clear_wanted", Key::F7, |g| g.player()?.clear_wanted_level());

    let mut never_wanted = false;
    m.action("never_wanted", Key::F8, move |g| {
        g.player()?.never_wanted(!never_wanted)?;
        never_wanted = !never_wanted;
        viper::log!("never wanted: {}", if never_wanted { "on" } else { "off" });
        Ok(())
    });
}

/// The model of the nearest vehicle, or the first cheat-table model when none is near.
fn nearest_vehicle_model(g: &Game<'_>) -> Result<Model> {
    match g.nearest_vehicle(COPY_RADIUS_M) {
        Ok(v) => v.model(),
        Err(Error::NotFound) => Ok(vehicle::CHEAT_TABLE[0]),
        Err(e) => Err(e),
    }
}
