//! A trainer, as an example VIper mod.
//!
//! **F4** opens the trainer menu: *Spawn vehicle* (every vehicle the game has, by name, with a
//! search field: type to filter, Enter to spawn) and *Invincible*. Arrows or the numpad move, Enter
//! selects, Backspace or Escape goes back.
//!
//! | Action          | Default | What it does                                                         |
//! |-----------------|---------|----------------------------------------------------------------------|
//! | `spawn_vehicle` | F5      | Spawns a vehicle 5 m ahead of the player and seats them in it.        |
//! | `give_weapons`  | F6      | Gives the configured weapons with ammo and draws the first.           |
//! | `clear_wanted`  | F7      | Clears the wanted level.                                              |
//! | `never_wanted`  | F8      | Toggles "never wanted" (no wanted level, police ignore your crimes).  |
//! | `invincible`    | F9      | Toggles invincibility (the player takes no damage).                   |
//!
//! Settings (`[mod]` in viper.toml):
//! * `vehicle`: the vehicle to spawn, by the name the game shows (`"Banshee"`, `"Bravado Banshee"`;
//!   the best search match is used) or by 64-bit model hash. Default: the model of the nearest
//!   vehicle, or the first model of the game's own vehicle cheats when no vehicle is near.
//! * `weapons`: comma-separated weapons, by name or by 32-bit hash (`0x63701876`); `ammo` (default
//!   250). No default: GTA VI's weapon names differ from earlier games'.
//!
//! A model that isn't streamed in is spawned through the game's vehicle cheat, which loads it: that
//! vehicle appears next to the player a moment later, unseated, and the game counts a cheat as used.

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::{catalog, vehicle, Error, Game, Key, Mod, Model, Result, VehicleModel, Weapon};

/// How far ahead of the player the vehicle appears.
const SPAWN_DISTANCE_M: f32 = 5.0;
/// How far to look for a vehicle to copy when no model is configured.
const COPY_RADIUS_M: f32 = 80.0;

viper::register!(register);

fn register(m: &mut Mod) {
    let configured: Option<Choice> = m.setting("vehicle").map(|v| {
        let v = v.trim();
        let hash = match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
            None => v.parse::<u64>().ok(),
        };
        match hash {
            Some(h) => Choice::Hash(Model::from_hash(h)),
            None => Choice::Name(v.into()),
        }
    });
    let weapons: Vec<Weapon> = match m.setting("weapons") {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|w| match w.strip_prefix("0x").map(|h| u32::from_str_radix(&h.replace('_', ""), 16)) {
                Some(Ok(hash)) => Weapon::from_hash(hash),
                _ => Weapon::from_name(w),
            })
            .collect(),
        None => Vec::new(),
    };
    let ammo = m.setting_u64("ammo").map_or(250, |a| a.min(9999) as u32);

    m.action("spawn_vehicle", Key::F5, move |g| {
        let me = g.player()?;
        if me.vehicle()?.is_some() {
            return Err(Error::Refused("already in a vehicle"));
        }
        let model = match &configured {
            Some(Choice::Hash(m)) => *m,
            Some(Choice::Name(name)) => match g.find_vehicle_models(name).first() {
                Some(v) => v.model,
                None => return Err(Error::NotFound),
            },
            None => nearest_vehicle_model(g)?,
        };
        spawn(g, model)
    });

    m.menu(Key::F4, TrainerMenu::default());

    m.action("give_weapons", Key::F6, move |g| {
        if weapons.is_empty() {
            return Err(Error::InvalidArgument("no weapons configured: set `weapons` in viper.toml"));
        }
        let me = g.player()?;
        // The last weapon given is the one drawn, so give the first one last.
        for w in weapons.iter().rev() {
            me.give_weapon(*w, ammo)?;
        }
        Ok(())
    });

    m.action("clear_wanted", Key::F7, |g| g.player()?.clear_wanted_level());

    m.action("invincible", Key::F9, |g| {
        let me = g.player()?;
        let on = !me.is_invincible()?;
        me.set_invincible(on)?;
        viper::log!("invincible: {}", if on { "on" } else { "off" });
        Ok(())
    });

    let mut never_wanted = false;
    m.action("never_wanted", Key::F8, move |g| {
        g.player()?.never_wanted(!never_wanted)?;
        never_wanted = !never_wanted;
        viper::log!("never wanted: {}", if never_wanted { "on" } else { "off" });
        Ok(())
    });
}

/// Spawns `model` ahead of the player and seats them in it; a model that isn't streamed in goes
/// through the game's vehicle cheat, which loads it and places it next to the player.
fn spawn(g: &Game<'_>, model: Model) -> Result<()> {
    let me = g.player()?;
    if me.vehicle()?.is_some() {
        return Err(Error::Refused("already in a vehicle"));
    }
    match g.spawn_vehicle(model, me.ahead(SPAWN_DISTANCE_M)?, me.heading()?) {
        Ok(car) => me.enter(&car),
        Err(Error::ModelStreaming) => g.spawn_vehicle_cheat(model),
        Err(e) => Err(e),
    }
}

const MAIN: u32 = 0;
const SPAWN: u32 = 1;
const MAIN_SPAWN: usize = 0;
const MAIN_INVINCIBLE: usize = 1;

/// The trainer menu: a vehicle picker and the invincibility toggle.
#[derive(Default)]
struct TrainerMenu {
    /// Every vehicle model, read when the picker first opens.
    vehicles: Vec<VehicleModel>,
    /// The models on the picker page, in row order.
    listed: Vec<Model>,
}

impl TrainerMenu {
    /// Fills the picker with the vehicles matching `query`.
    fn list(&mut self, query: &str) -> Vec<Row> {
        let found = catalog::search(&self.vehicles, query);
        self.listed = found.iter().map(|v| v.model).collect();
        found
            .into_iter()
            .map(|v| {
                let name = if v.name.is_empty() { v.label() } else { v.name.clone() };
                Row::action(name).detail(v.make.clone())
            })
            .collect()
    }
}

impl MenuHandler for TrainerMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        let invincible = g.player().and_then(|me| me.is_invincible()).unwrap_or(false);
        Ok(Page::new(
            MAIN,
            "VIper",
            alloc::vec![
                Row::submenu("Spawn vehicle").description("Pick a vehicle to spawn next to you."),
                Row::toggle("Invincible", invincible).description("You take no damage from anything."),
            ],
        ))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Selected { page: MAIN, row: MAIN_SPAWN } => {
                if self.vehicles.is_empty() {
                    self.vehicles = g.vehicle_models();
                }
                let rows = self.list("");
                menu.push(Page::new(SPAWN, "Spawn vehicle", rows).with_search());
                Ok(())
            }
            Event::Toggled { page: MAIN, row: MAIN_INVINCIBLE, on } => {
                g.player()?.set_invincible(on)?;
                viper::log!("invincible: {}", if on { "on" } else { "off" });
                Ok(())
            }
            Event::Search { page: SPAWN, text } => {
                let rows = self.list(&text);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
                Ok(())
            }
            Event::Selected { page: SPAWN, row } => match self.listed.get(row) {
                Some(&model) => spawn(g, model),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }
}

/// The `vehicle` setting.
enum Choice {
    Hash(Model),
    Name(String),
}

/// The model of the nearest vehicle, or the first cheat-table model when none is near.
fn nearest_vehicle_model(g: &Game<'_>) -> Result<Model> {
    match g.nearest_vehicle(COPY_RADIUS_M) {
        Ok(v) => v.model(),
        Err(Error::NotFound) => Ok(vehicle::CHEAT_TABLE[0]),
        Err(e) => Err(e),
    }
}
