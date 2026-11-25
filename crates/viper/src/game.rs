//! The game, as actions see it.
//!
//! [`Game`] is a token: actions receive `&Game`, and only the runtime can make one, inside the hook
//! on the game's cheat-input handler, on VIper's home thread (see `runtime`). Every handle ([`Player`], [`Ped`], [`Vehicle`]) borrows from it, so a handle can't
//! be kept past the action that obtained it, and each handle re-checks that its entity still exists
//! before every use.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::marker::PhantomData;
use core::ops::Deref;

use viper_rt::engine::{self, Pool, VehicleParams};
use viper_rt::layout::game::{archetype, damage, vehicle_params, SEAT_DRIVER, WANTED_MAX_LEVEL as MAX_WANTED_LEVEL};
use viper_rt::math::{self, Vec3};

use crate::{Error, Model, Result, Weapon};

/// How long a given weapon may take to appear in the inventory before the draw is abandoned.
const ARM_TIMEOUT_MS: u64 = 6000;
/// How often invincibility is checked and re-applied if the game changed it.
const INVINCIBLE_CHECK_MS: u64 = 1000;
const NO_DAMAGE: [f32; damage::TYPES] = [0.0; damage::TYPES];

/// Work that outlives one action: params the world still points at, weapons waiting to be drawn.
#[derive(Default)]
pub(crate) struct State {
    vehicle_params: Vec<(Box<VehicleParams>, u64)>,
    arming: Vec<Arming>,
    invincible: Option<Invincible>,
}

/// Invincibility as set by a mod: kept on the player's current ped.
struct Invincible {
    ped: usize,
    slot: u32,
    /// The ped's multipliers before, restored when it is switched off.
    saved: [f32; damage::TYPES],
    checked: u64,
}

impl Invincible {
    /// Starts it on `ped` (live), saving the ped's own multipliers.
    unsafe fn apply(ped: usize, slot: u32, now: u64) -> Self {
        let saved = engine::damage_multipliers(ped).unwrap_or([1.0; damage::TYPES]);
        // Already all zero (e.g. switched on twice): restoring that would keep it on.
        let saved = if saved == NO_DAMAGE { [1.0; damage::TYPES] } else { saved };
        engine::set_damage_multipliers(ped, &NO_DAMAGE);
        Self { ped, slot, saved, checked: now }
    }
}

struct Arming {
    ped: usize,
    slot: u32,
    weapon: Weapon,
    since: u64,
}

impl State {
    /// Advances pending work. Called by the runtime on every hook call.
    pub(crate) fn service(&mut self, now: u64) {
        self.keep_invincible(now);
        while let Some(i) = self
            .vehicle_params
            .iter()
            .position(|(_, t)| now.saturating_sub(*t) >= vehicle_params::KEEP_MS)
        {
            let (p, _) = self.vehicle_params.swap_remove(i);
            p.cleanup();
        }
        self.arming.retain(|a| {
            if Pool::Peds.slot_of(a.ped) != Some(a.slot) {
                return false;
            }
            // SAFETY: the slot check above proves the ped is still the same live ped.
            unsafe {
                let inv = engine::inventory(a.ped);
                if inv == 0 {
                    return false;
                }
                let item = engine::find_item(inv, a.weapon.hash());
                if item == 0 {
                    if now.saturating_sub(a.since) > ARM_TIMEOUT_MS {
                        crate::log!("{} never appeared in the inventory; not drawing it", a.weapon);
                        return false;
                    }
                    return true;
                }
                if engine::weapons_enabled(a.ped) == Some(false) {
                    engine::enable_weapons(a.ped);
                }
                let direct = engine::draw_item(a.ped, item);
                crate::log!("drawing {} ({} request)", a.weapon, if direct { "equip" } else { "script" });
            }
            false
        });
    }
}

impl State {
    /// Keeps invincibility on the player: on a new player ped (after a death or a character change)
    /// at once, and about once a second if something reset the multipliers.
    fn keep_invincible(&mut self, now: u64) {
        let Some(inv) = &mut self.invincible else { return };
        let ped = engine::local_ped();
        let Some(slot) = Pool::Peds.slot_of(ped) else { return };
        // SAFETY: `slot_of` proved `ped` is a live ped.
        unsafe {
            if (ped, slot) != (inv.ped, inv.slot) {
                *inv = Invincible::apply(ped, slot, now);
                crate::log!("invincibility applied to the new player ped");
            } else if now.saturating_sub(inv.checked) >= INVINCIBLE_CHECK_MS {
                inv.checked = now;
                if engine::damage_multipliers(ped) != Some(NO_DAMAGE) {
                    engine::set_damage_multipliers(ped, &NO_DAMAGE);
                    crate::log!("invincibility re-applied (the game had changed it)");
                }
            }
        }
    }
}

/// Proof that code runs inside an action, inside the hook, on VIper's home thread. Not `Send`, not `Sync`, and
/// only the runtime creates one.
pub struct Game<'r> {
    state: &'r RefCell<State>,
    now: u64,
    _main_thread: PhantomData<*const ()>,
}

impl<'r> Game<'r> {
    pub(crate) fn new(state: &'r RefCell<State>, now: u64) -> Self {
        Self {
            state,
            now,
            _main_thread: PhantomData,
        }
    }

    /// The local player. [`Error::NotInGame`] while there is none.
    pub fn player(&self) -> Result<Player<'_>> {
        let ped = Ped::from_ptr(engine::local_ped()).ok_or(Error::NotInGame)?;
        Ok(Player {
            ped,
            state: self.state,
            now: self.now,
        })
    }

    /// Spawns a vehicle of a loaded vehicle model at `at`, facing `heading` (radians), and returns it.
    ///
    /// If the model isn't streamed in this returns [`Error::ModelStreaming`]; returned from an
    /// action, that makes VIper retry the action until the model is in or `viper.model_wait_ms`
    /// has passed. Models of vehicles around the player are always loaded. For any other model,
    /// [`Game::spawn_vehicle_cheat`] loads it itself.
    pub fn spawn_vehicle(&self, model: Model, at: Vec3, heading: f32) -> Result<Vehicle<'_>> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        if !engine::model_loaded(info.id) {
            return Err(Error::ModelStreaming);
        }
        let (ptr, params) = engine::create_vehicle(info.id, at, heading).ok_or(Error::Refused("vehicle creation"))?;
        if let Some(p) = params {
            self.state.borrow_mut().vehicle_params.push((p, self.now));
        }
        let v = Vehicle::from_ptr(ptr).ok_or(Error::Refused("vehicle creation"))?;
        crate::log!("spawned {model} at ({:.1}, {:.1}, {:.1})", at.x, at.y, at.z);
        Ok(v)
    }

    /// The closest vehicle to the player within `max_distance` metres, other than the one the player
    /// is in.
    pub fn nearest_vehicle(&self, max_distance: f32) -> Result<Vehicle<'_>> {
        if max_distance.is_nan() || max_distance < 0.0 {
            return Err(Error::InvalidArgument("max_distance must be >= 0"));
        }
        let me = self.player()?;
        let here = me.position()?;
        let mine = me.vehicle()?.map(|v| v.ptr);
        let mut best: Option<(f32, usize)> = None;
        for v in Pool::Vehicles.live() {
            if Some(v) == mine {
                continue;
            }
            // SAFETY: `live` only lists live pool slots.
            let d = unsafe { engine::position(v) }.distance(here);
            if d <= max_distance && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, v));
            }
        }
        best.and_then(|(_, v)| Vehicle::from_ptr(v)).ok_or(Error::NotFound)
    }

    /// Spawns a vehicle through the game's own vehicle cheat: the game loads the model (even one
    /// that isn't streamed in) and places the vehicle next to the player shortly after this returns.
    ///
    /// Differences from [`Game::spawn_vehicle`]: no handle is returned (the vehicle appears a moment
    /// later), the player is not seated, the previous cheat vehicle is removed, and, like the game's
    /// built-in cheats, it **increments the game's "cheats used" stat**, which may affect
    /// achievements.
    pub fn spawn_vehicle_cheat(&self, model: Model) -> Result<()> {
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.player()?;
        engine::cheat_spawn_vehicle(model.hash());
        crate::log!("asked the game's vehicle cheat for {model}");
        Ok(())
    }

    /// The highest wanted level the game currently allows (6 by default).
    pub fn max_wanted_level(&self) -> u32 {
        engine::max_wanted_level()
    }

    /// Sets the highest wanted level (0..=6). 0 means nobody can become wanted. Missions may set
    /// their own maximum, which replaces this.
    pub fn set_max_wanted_level(&self, max: u32) -> Result<()> {
        if max > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        engine::set_max_wanted_level(max);
        Ok(())
    }
}

/// A ped (person) in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ped<'g> {
    ptr: usize,
    slot: u32,
    _game: PhantomData<&'g ()>,
}

impl Ped<'_> {
    fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Peds.slot_of(ptr).map(|slot| Self {
            ptr,
            slot,
            _game: PhantomData,
        })
    }

    /// Whether the ped still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Peds.slot_of(self.ptr) == Some(self.slot)
    }

    fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::position(self.live()?) })
    }

    /// Heading in radians (0 = north, counter-clockwise).
    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    /// The point `distance` metres in front of the ped, at its height.
    pub fn ahead(&self, distance: f32) -> Result<Vec3> {
        Ok(self.position()? + math::forward(self.heading()?) * distance)
    }

    /// Moves the ped (instantly).
    pub fn teleport(&self, to: Vec3) -> Result<()> {
        if !to.is_finite() {
            return Err(Error::InvalidArgument("position must be finite"));
        }
        unsafe { engine::set_ped_position(self.live()?, to, true) };
        Ok(())
    }

    /// Turns the ped to face `heading` (radians).
    pub fn set_heading(&self, heading: f32) -> Result<()> {
        if !heading.is_finite() {
            return Err(Error::InvalidArgument("heading must be finite"));
        }
        unsafe { engine::set_ped_heading(self.live()?, math::wrap_angle(heading)) };
        Ok(())
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }

    /// The vehicle the ped is in, if any.
    pub fn vehicle(&self) -> Result<Option<Vehicle<'_>>> {
        Ok(unsafe { engine::ped_vehicle(self.live()?) }.and_then(Vehicle::from_ptr))
    }
}

/// The local player: a [`Ped`] plus what only the player has.
#[derive(Clone, Copy)]
pub struct Player<'g> {
    ped: Ped<'g>,
    state: &'g RefCell<State>,
    now: u64,
}

impl<'g> Deref for Player<'g> {
    type Target = Ped<'g>;
    fn deref(&self) -> &Ped<'g> {
        &self.ped
    }
}

impl core::fmt::Debug for Player<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Player").field(&self.ped).finish()
    }
}

impl Player<'_> {
    /// Gives the player a weapon with `ammo` rounds and draws it.
    ///
    /// The weapon goes into the inventory the way a pickup does; the draw follows once the item
    /// appears (usually within a moment). Giving a weapon the player has adds the ammo.
    pub fn give_weapon(&self, weapon: Weapon, ammo: u32) -> Result<()> {
        if !engine::weapon_exists(weapon.hash()) {
            return Err(Error::UnknownWeapon);
        }
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe {
            let inv = engine::inventory(ped);
            if inv == 0 {
                return Err(Error::NoInventory);
            }
            let had = engine::find_item(inv, weapon.hash()) != 0;
            if !engine::add_weapon_item(inv, weapon.hash(), ammo) && !had {
                return Err(Error::Refused("the inventory did not take the weapon"));
            }
        }
        self.state.borrow_mut().arming.push(Arming {
            ped,
            slot: self.slot,
            weapon,
            since: self.now,
        });
        crate::log!("gave {weapon} with {ammo} rounds");
        Ok(())
    }

    /// Puts the player in the driver's seat of `vehicle`, at once.
    pub fn enter(&self, vehicle: &Vehicle<'_>) -> Result<()> {
        let (ped, veh) = (self.live()?, vehicle.live()?);
        if unsafe { engine::seat_ped(ped, veh, SEAT_DRIVER) } {
            Ok(())
        } else {
            Err(Error::Refused("the player can't be seated"))
        }
    }

    /// Makes the player take no damage at all (`true`) or normal damage again (`false`).
    ///
    /// Every hit the game routes through its damage events (gunfire, melee, explosions, fire,
    /// impacts, falls) is dropped: no health lost, no hit reaction, no death. It stays on across
    /// deaths, character changes and missions that reset it (VIper re-applies it within a second)
    /// until switched off, which restores the player's own damage settings. A few scripted kills
    /// set the player dead directly and still work.
    pub fn set_invincible(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        let mut state = self.state.borrow_mut();
        // SAFETY: `live` checked the ped.
        unsafe {
            match (on, state.invincible.take()) {
                (true, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => state.invincible = Some(inv),
                (true, _) => state.invincible = Some(Invincible::apply(ped, self.slot, self.now)),
                (false, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => {
                    engine::set_damage_multipliers(ped, &inv.saved)
                }
                (false, _) => {
                    if engine::damage_multipliers(ped) == Some(NO_DAMAGE) {
                        engine::set_damage_multipliers(ped, &[1.0; damage::TYPES]);
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the player takes no damage (set with [`Player::set_invincible`], or by the game).
    pub fn is_invincible(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::damage_multipliers(ped) } == Some(NO_DAMAGE))
    }

    /// The current wanted level (0 = none, up to 6).
    pub fn wanted_level(&self) -> Result<u32> {
        let ped = self.live()?;
        Ok(unsafe { engine::wanted_level(ped) })
    }

    /// Sets the wanted level (0..=6), at once. Raising it above the current maximum raises the
    /// maximum. 0 clears it thoroughly, including the police's tasks on the player. Raising has no
    /// effect while the player is ignored by the police.
    pub fn set_wanted_level(&self, level: u32) -> Result<()> {
        if level > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        let ped = self.live()?;
        unsafe { engine::set_wanted_level(ped, level) };
        Ok(())
    }

    /// Clears the wanted level, the way the game's clear-wanted script command does.
    pub fn clear_wanted_level(&self) -> Result<()> {
        let ped = self.live()?;
        unsafe { engine::clear_wanted_level(ped) };
        Ok(())
    }

    /// Whether the police ignore the player's crimes.
    pub fn ignored_by_police(&self) -> Result<bool> {
        let ped = self.live()?;
        unsafe { engine::ignored_by_police(ped) }.ok_or(Error::Refused("the player has no wanted state"))
    }

    /// Makes the police ignore (or stop ignoring) the player's crimes: crimes add no wanted level.
    /// A wanted level the player already has stays.
    pub fn set_ignored_by_police(&self, ignored: bool) -> Result<()> {
        let ped = self.live()?;
        if unsafe { engine::set_ignored_by_police(ped, ignored) } {
            Ok(())
        } else {
            Err(Error::Refused("the player has no wanted state"))
        }
    }

    /// "Never wanted": on, it clears the wanted level, sets the highest wanted level to 0 and makes
    /// the police ignore the player's crimes; off, it restores the maximum (6) and the police's
    /// attention. A mission that sets its own wanted level or maximum overrides it; switch it on
    /// again afterwards.
    pub fn never_wanted(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        unsafe {
            if on {
                engine::clear_wanted_level(ped);
            }
            engine::set_max_wanted_level(if on { 0 } else { MAX_WANTED_LEVEL });
        }
        self.set_ignored_by_police(on)
    }
}

/// A vehicle in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vehicle<'g> {
    ptr: usize,
    slot: u32,
    _game: PhantomData<&'g ()>,
}

impl Vehicle<'_> {
    fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Vehicles.slot_of(ptr).map(|slot| Self {
            ptr,
            slot,
            _game: PhantomData,
        })
    }

    /// Whether the vehicle still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Vehicles.slot_of(self.ptr) == Some(self.slot)
    }

    fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        Ok(unsafe { engine::position(self.live()?) })
    }

    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }
}
