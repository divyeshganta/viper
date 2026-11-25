//! Raw calls into the game, at the addresses in [`viper_layout::game`].
//!
//! Entities are plain addresses here (`usize`); the `viper` SDK wraps them in typed handles that
//! check liveness before every use. Everything in this module must run inside the hook, on the
//! runtime's home thread, of a patched, verified game, which is what makes the `unsafe` blocks sound:
//! the patcher checked the bytes at every address used.

use alloc::boxed::Box;
use alloc::vec::Vec;

use viper_layout::game::{self as g, archetype, entity, inventory as inv, pool, vehicle_params as vp};
use viper_layout::Site;

use crate::link::game_addr;
use crate::math::{self, Vec3};

/// Unaligned read from game memory.
///
/// # Safety
/// `a` must be readable for `size_of::<T>()` bytes.
#[inline]
pub unsafe fn rd<T: Copy>(a: usize) -> T {
    core::ptr::read_unaligned(a as *const T)
}

/// Unaligned write to game memory.
///
/// # Safety
/// `a` must be writable for `size_of::<T>()` bytes.
#[inline]
pub unsafe fn wr<T: Copy>(a: usize, v: T) {
    core::ptr::write_unaligned(a as *mut T, v)
}

/// A pointer that could be a live heap or image object (user space, 8-aligned).
pub fn plausible(p: usize) -> bool {
    (0x1_0000..0x7FFF_FFFF_0000).contains(&p) && p & 7 == 0
}

/// The game function at a verified site, as a typed pointer.
macro_rules! game_fn {
    ($site:expr, fn($($a:ty),*) $(-> $r:ty)?) => {{
        let s: Site = $site;
        debug_assert!(s.is_known());
        // SAFETY: the patcher verified the function's bytes for this build.
        unsafe { core::mem::transmute::<usize, extern "C" fn($($a),*) $(-> $r)?>(game_addr(s.rva)) }
    }};
}

/// A 16-aligned, zeroed scratch block for the game's request structs.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    fn new() -> Self {
        Self([0; N])
    }
    fn put<T: Copy>(&mut self, off: usize, v: T) {
        assert!(off + core::mem::size_of::<T>() <= N);
        unsafe { core::ptr::write_unaligned(self.0.as_mut_ptr().add(off) as *mut T, v) }
    }
    fn ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }
}

// --- Entities ------------------------------------------------------------------------------------------

/// The local player's `CPed*`, or 0 while there is none (loading, menus).
pub fn local_ped() -> usize {
    unsafe { rd::<usize>(game_addr(g::LOCAL_PLAYER_PED)) }
}

/// An entity's ECS id.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn entity_id(ent: usize) -> u32 {
    rd::<u32>(ent + entity::ID)
}

/// World position of an entity.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn position(ent: usize) -> Vec3 {
    let b = ent + entity::POSITION;
    let (x, y, z) = (rd::<f32>(b), rd::<f32>(b + 4), rd::<f32>(b + 8));
    let (cx, cy) = (rd::<i16>(b + 12), rd::<i16>(b + 14));
    Vec3::new(x + entity::POSITION_CELL * cx as f32, y + entity::POSITION_CELL * cy as f32, z)
}

/// Heading of an entity (radians, see [`crate::math`]).
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn heading(ent: usize) -> f32 {
    let f = ent + entity::FORWARD;
    math::heading_of(Vec3::new(rd::<f32>(f), rd::<f32>(f + 4), 0.0))
}

/// The 64-bit model hash of an entity (0 if it has no archetype).
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn model_of(ent: usize) -> u64 {
    let arch = rd::<usize>(ent + entity::ARCHETYPE);
    if arch == 0 {
        0
    } else {
        rd::<u64>(arch + archetype::MODEL_HASH)
    }
}

#[repr(C, align(16))]
struct Float4([f32; 4]);

/// Moves a ped through its own `SetPosition` virtual. `warp` places it without a transition.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ped_position(ped: usize, p: Vec3, warp: bool) {
    let vt = rd::<usize>(ped);
    let f: extern "C" fn(usize, *const Float4, u8, u8, u8) = core::mem::transmute(rd::<usize>(vt + g::VT_SET_POSITION as usize));
    let v = Float4([p.x, p.y, p.z, 0.0]);
    f(ped, &v, 1, 1, warp as u8);
}

/// Turns a ped through its own `SetHeading` virtual.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ped_heading(ped: usize, h: f32) {
    let vt = rd::<usize>(ped);
    let f: extern "C" fn(usize, f32) = core::mem::transmute(rd::<usize>(vt + g::VT_SET_HEADING as usize));
    f(ped, h);
}

/// Which entity pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pool {
    Peds,
    Vehicles,
    /// Vehicle model infos (not entities: slots hold no generation that matters).
    VehicleModels,
}

impl Pool {
    fn global(self) -> u32 {
        match self {
            Pool::Peds => g::PED_POOL,
            Pool::Vehicles => g::VEHICLE_POOL,
            Pool::VehicleModels => g::VEHICLE_MODEL_POOL,
        }
    }

    /// `(pool object, storage, stride, capacity)` if the pool exists.
    fn parts(self) -> Option<(usize, usize, usize, usize)> {
        unsafe {
            let p = rd::<usize>(game_addr(self.global()));
            if p == 0 {
                return None;
            }
            let storage = rd::<usize>(p + pool::STORAGE);
            let stride = rd::<u32>(p + pool::STRIDE) as usize;
            let cap = rd::<u32>(p + pool::CAPACITY) as usize;
            (storage != 0 && stride != 0).then_some((p, storage, stride, cap))
        }
    }

    /// The slot index and generation of a live object, or `None` if `ptr` is not one. Comparing it
    /// with an earlier value tells whether the object is still the same one.
    pub fn slot_of(self, ptr: usize) -> Option<u32> {
        let (p, storage, stride, cap) = self.parts()?;
        if ptr < storage || !(ptr - storage).is_multiple_of(stride) {
            return None;
        }
        let idx = (ptr - storage) / stride;
        if idx >= cap {
            return None;
        }
        unsafe {
            let flags = rd::<usize>(p + pool::FLAGS);
            if flags == 0 {
                return None;
            }
            let f = rd::<u32>(flags + 4 * idx);
            let mask = rd::<u32>(p + pool::LIVE_MASK);
            ((mask & !f) == 0).then_some(idx as u32 | (f & pool::GENERATION_MASK))
        }
    }

    /// Every live object in the pool.
    pub fn live(self) -> Vec<usize> {
        let Some((p, storage, stride, cap)) = self.parts() else {
            return Vec::new();
        };
        unsafe {
            let flags = rd::<usize>(p + pool::FLAGS);
            if flags == 0 {
                return Vec::new();
            }
            let mask = rd::<u32>(p + pool::LIVE_MASK);
            (0..cap.min(8192))
                .filter(|&i| mask & !rd::<u32>(flags + 4 * i) == 0)
                .map(|i| storage + stride * i)
                .collect()
        }
    }
}

// --- Damage ----------------------------------------------------------------------------------------------

/// The ped's damage multipliers, or `None` if it has none set (all 1.0).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn damage_multipliers(ped: usize) -> Option<[f32; g::damage::TYPES]> {
    let comp = game_fn!(g::PED_COMPONENT_32, fn(u32) -> usize)(entity_id(ped));
    if comp == 0 {
        return None;
    }
    let block = rd::<usize>(comp + g::damage::MULTIPLIERS);
    if block == 0 {
        return None;
    }
    let mut out = [1.0; g::damage::TYPES];
    for (t, v) in out.iter_mut().enumerate() {
        *v = rd::<f32>(block + g::damage::FIRST + g::damage::STRIDE * t);
    }
    Some(out)
}

/// Sets the ped's damage multiplier for each damage type.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_damage_multipliers(ped: usize, values: &[f32; g::damage::TYPES]) {
    let set = game_fn!(g::PED_SET_DAMAGE_MULTIPLIER, fn(usize, i32, f32));
    for (t, &v) in values.iter().enumerate() {
        set(ped, t as i32, v);
    }
}

// --- Models ----------------------------------------------------------------------------------------------

/// A vehicle model the game defines: its hash and the text labels of its name and make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VehicleModelEntry {
    pub hash: u64,
    pub name_label: u32,
    pub make_label: u32,
}

/// Every vehicle model the game defines, whether or not it is streamed in. Walk it on the thread
/// that runs actions (the pool has no lock; it only changes while content loads).
pub fn vehicle_models() -> Vec<VehicleModelEntry> {
    Pool::VehicleModels
        .live()
        .into_iter()
        .filter_map(|mi| unsafe {
            if rd::<u8>(mi + archetype::MODEL_TYPE) & archetype::MODEL_TYPE_MASK != archetype::TYPE_VEHICLE {
                return None;
            }
            Some(VehicleModelEntry {
                hash: rd::<u64>(mi + archetype::MODEL_HASH),
                name_label: rd::<u32>(mi + g::vehicle_model::NAME_LABEL),
                make_label: rd::<u32>(mi + g::vehicle_model::MAKE_LABEL),
            })
        })
        .collect()
}

/// The text for a label in the player's language, or `None` if no loaded text block has it.
pub fn text(label: u32) -> Option<alloc::string::String> {
    const MAX: usize = 512;
    let p = game_fn!(g::TEXT_GET_STRING, fn(u32, u8) -> *const u8)(label, 1);
    if p.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string in a loaded text block; copied at once, bounded.
    let bytes = unsafe {
        let mut n = 0;
        while n < MAX && *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    };
    (!bytes.is_empty()).then(|| alloc::string::String::from_utf8_lossy(bytes).into_owned())
}

/// What a model hash resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: u32,
    pub kind: u8,
}

/// Looks a 64-bit model hash up. `None` if the game has no such model.
pub fn lookup_model(hash: u64) -> Option<ModelInfo> {
    let f = game_fn!(g::GET_ARCHETYPE_FROM_HASH, fn(u64, *mut u32, u8) -> usize);
    let mut id = archetype::INVALID_MODEL_ID;
    let arch = f(hash, &mut id, 0);
    if arch == 0 || id & archetype::INVALID_MODEL_ID == archetype::INVALID_MODEL_ID {
        return None;
    }
    let kind = unsafe { rd::<u8>(arch + archetype::MODEL_TYPE) } & archetype::MODEL_TYPE_MASK;
    Some(ModelInfo { id, kind })
}

/// Whether a model's data is streamed in.
pub fn model_loaded(id: u32) -> bool {
    game_fn!(g::HAS_MODEL_LOADED, fn(u32) -> u8)(id) != 0
}

// --- Vehicles --------------------------------------------------------------------------------------------

/// The params block of a created vehicle. The world entity manager keeps a pointer to it for a
/// while, so it must live [`vp::KEEP_MS`] before [`VehicleParams::cleanup`].
#[repr(C, align(32))]
pub struct VehicleParams([u8; vp::SIZE]);

impl VehicleParams {
    fn addr(&mut self) -> usize {
        self.0.as_mut_ptr() as usize
    }

    /// Releases what the game put in the block, in the order the game's own creator does.
    pub fn cleanup(mut self: Box<Self>) {
        let p = self.addr();
        let sub_dtor = game_fn!(g::VEH_PARAMS_SUB_DTOR, fn(usize));
        let release = game_fn!(g::VEH_PARAMS_RELEASE, fn(usize));
        let free = game_fn!(g::GAME_FREE, fn(usize));
        unsafe {
            let q = p + vp::SUB_OBJECT;
            wr::<u64>(q + vp::SUB_OBJECT_TAG, vp::SUB_OBJECT_TAG_VALUE);
            sub_dtor(q);
            wr::<u64>(p + vp::BUFFER_A_TAG, vp::BUFFER_A_TAG_VALUE);
            wr::<u32>(p + vp::BUFFER_A_LEN, 0);
            let a = rd::<usize>(p + vp::BUFFER_A);
            if a != 0 {
                free(a);
            }
            wr::<u32>(p + vp::BUFFER_A_CAP, 0);
            wr::<u64>(p + vp::BUFFER_A, 0);
            release(rd::<usize>(p + vp::RESOURCE));
            wr::<u32>(p + vp::BUFFER_B_LEN, 0);
            let b = rd::<usize>(p + vp::BUFFER_B);
            if b != 0 {
                free(b);
            }
        }
    }
}

/// Creates a vehicle synchronously, the way vehicle population does, with the params filled like
/// the game's script vehicle creator. Returns the `CVehicle*` and, when the world kept a pointer to
/// them, the params (to clean up later). `None` if the game refused (pool full, model not loaded).
///
/// The model must be a loaded vehicle model (see [`lookup_model`], [`model_loaded`]).
pub fn create_vehicle(model_id: u32, at: Vec3, heading: f32) -> Option<(usize, Option<Box<VehicleParams>>)> {
    let ctor = game_fn!(g::VEH_PARAMS_CTOR, fn(usize));
    let create = game_fn!(g::CREATE_VEHICLE_FROM_PARAMS, fn(usize) -> usize);
    let register = game_fn!(g::WORLD_REGISTER_NEW_ENTITY, fn(usize, usize, usize, i32) -> u8);
    // On the heap: the world manager keeps a pointer to the params after registration.
    let mut params = Box::new(VehicleParams([0; vp::SIZE]));
    let p = params.addr();
    ctor(p);
    let [r, f, u] = math::basis(heading);
    unsafe {
        for &(off, v) in vp::DEFAULTS {
            match v {
                vp::Value::U8(x) => wr(p + off, x),
                vp::Value::U16(x) => wr(p + off, x),
                vp::Value::U32(x) => wr(p + off, x),
                vp::Value::F32(x) => wr(p + off, x),
            }
        }
        wr::<u32>(p + vp::MODEL_ID, model_id);
        wr::<u64>(p + vp::KIND, vp::KIND_VALUE);
        wr::<u16>(p + vp::ENTITY_TYPE, vp::ENTITY_TYPE_VALUE);
        for (i, row) in [r, f, u, at].into_iter().enumerate() {
            wr::<[f32; 4]>(p + vp::MATRIX + 16 * i, [row.x, row.y, row.z, 0.0]);
        }
        let counter = game_addr(g::VEHICLE_COUNTER);
        let c = rd::<u32>(counter).wrapping_add(1);
        wr::<u32>(counter, c);
        wr::<u32>(p + vp::COUNTER, c);
        wr::<u8>(p + vp::HAS_VARIATION, 0);
    }
    let veh = create(p);
    if veh == 0 {
        params.cleanup();
        return None;
    }
    // As vehicle population does next: hand the vehicle (and its params) to the world entity
    // manager, which finishes setting it up.
    let world = unsafe { rd::<usize>(game_addr(g::WORLD_ENTITY_MANAGER)) };
    if world != 0 && register(world, veh, p, -1) != 0 {
        Some((veh, Some(params)))
    } else {
        params.cleanup();
        Some((veh, None))
    }
}

/// The vehicle a ped is in, if any.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn ped_vehicle(ped: usize) -> Option<usize> {
    let id = entity_id(ped);
    let info_comp = game_fn!(g::PED_COMPONENT_51, fn(u32) -> usize);
    let veh_of = game_fn!(g::VEHICLE_FROM_ID, fn(u32) -> usize);
    let c = info_comp(id);
    if c != 0 {
        let info = rd::<usize>(c + g::PED_VEHICLE_INFO);
        if info != 0 && rd::<u8>(info + g::VEHICLE_INFO_FLAGS) & g::VEHICLE_INFO_IN_VEHICLE != 0 {
            let v = veh_of(rd::<u32>(info + g::VEHICLE_INFO_VEHICLE_ID));
            if v != 0 {
                return Some(v);
            }
        }
    }
    // The ped vehicle component is set at once by a seat change, before the info above.
    let vc = game_fn!(g::PED_COMPONENT_71, fn(u32) -> usize)(id);
    if vc != 0 && rd::<u32>(vc + g::PED_VEHCOMP_FLAGS) & g::PED_VEHCOMP_IN_VEHICLE != 0 {
        let v = rd::<usize>(vc + g::PED_VEHCOMP_VEHICLE) & !0xF;
        if v != 0 && Pool::Vehicles.slot_of(v).is_some() {
            return Some(v);
        }
    }
    None
}

/// Seats a ped in a vehicle at once. Returns `false` if the ped has no vehicle component.
///
/// # Safety
/// `ped` and `veh` must be a live `CPed` and `CVehicle`.
pub unsafe fn seat_ped(ped: usize, veh: usize, seat: u32) -> bool {
    let comp = game_fn!(g::PED_VEHICLE_COMPONENT, fn(usize) -> usize)(ped);
    if comp == 0 {
        return false;
    }
    game_fn!(g::SET_PED_IN_VEHICLE, fn(usize, usize, u32, u64, f32))(comp, veh, seat, g::SET_IN_VEHICLE_WARP, -1.0);
    true
}

// --- Weapons -------------------------------------------------------------------------------------------

/// Whether the game defines a weapon (by its joaat name hash), whether or not its data is loaded.
pub fn weapon_exists(hash: u32) -> bool {
    // SAFETY: the registry global is pinned by a verified read site.
    let registry = unsafe { rd::<usize>(game_addr(g::ITEMDEF_REGISTRY)) };
    if registry == 0 {
        return false;
    }
    let rec = game_fn!(g::ITEMDEF_FIND, fn(usize, u32) -> usize)(registry, hash);
    // SAFETY: a record the game returned.
    rec != 0 && unsafe { rd::<u32>(rec + g::ITEMDEF_REC_TYPE) } == g::ITEM_TYPE_WEAPON
}

/// The 16-byte handle the game's script functions take for an entity.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn script_handle(ent: usize) -> [u64; 2] {
    let mut h = [0u64; 2];
    game_fn!(g::ENTITY_TO_SCRIPT_HANDLE, fn(usize, *mut [u64; 2], i32))(ent, &mut h, 2);
    h
}

/// A ped's inventory, or 0.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn inventory(ped: usize) -> usize {
    game_fn!(g::INVENTORY_GET, fn(u32) -> usize)(entity_id(ped))
}

/// The inventory item for a weapon hash, or 0.
///
/// # Safety
/// `inv` must be a live inventory.
pub unsafe fn find_item(inventory: usize, hash: u32) -> usize {
    let c = rd::<usize>(inventory + inv::CONTAINER);
    if plausible(c) {
        let n = rd::<u32>(c + inv::MAP_GROUP_COUNT) as usize;
        let groups = rd::<usize>(c + inv::MAP_GROUPS);
        if (1..=4096).contains(&n) && plausible(groups) {
            for gi in 0..n {
                let grp = groups + gi * inv::MAP_GROUP_SIZE;
                for j in 0..16 {
                    if rd::<u8>(grp + j) >= 0x80 {
                        continue;
                    }
                    let item = rd::<usize>(grp + 16 + j * 24 + 16);
                    if !plausible(item) {
                        continue;
                    }
                    let def = rd::<usize>(item + inv::ITEM_DEF);
                    if plausible(def) && rd::<u32>(def + inv::DEF_HASH) == hash {
                        return item;
                    }
                }
            }
            return 0;
        }
    }
    // No readable map: ask the game.
    let (mut slot, mut mode) = (-1i32, -1i32);
    game_fn!(g::INV_FIND_ITEM_BY_DEF, fn(usize, *const u32, *mut i32, *mut i32) -> usize)(
        inventory + inv::QUERY,
        &hash,
        &mut slot,
        &mut mode,
    )
}

/// Queues a weapon item with `ammo` into an inventory, the way pickups do. Returns whether the
/// inventory accepted the request; the item appears shortly after.
///
/// # Safety
/// `inv` must be a live inventory and `hash` a weapon the game knows.
pub unsafe fn add_weapon_item(inventory: usize, hash: u32, ammo: u32) -> bool {
    let add = game_fn!(g::INV_ADD_WEAPON, fn(usize, *mut u32, *const u8, *const u8));
    let mut req = Block::<{ inv::GIVE_REQ_SIZE }>::new();
    req.put(inv::GIVE_WEAPON_HASH, hash);
    req.put(inv::GIVE_REASON, inv::REASON_PICKUP);
    req.put(inv::GIVE_AMMO, ammo.min(i32::MAX as u32) as i32);
    req.put(inv::GIVE_SLOT_HINT, inv::SLOT_NONE);
    let mut cb = Block::<{ inv::CALLBACK_SIZE }>::new();
    let mut txn = 0u32;
    add(inventory + inv::QUERY, &mut txn, req.ptr(), cb.ptr());
    txn != 0
}

/// A ped's weapon manager, or 0.
unsafe fn weapon_manager(ped: usize) -> usize {
    game_fn!(g::PED_WEAPON_MGR_COMPONENT, fn(u32) -> usize)(entity_id(ped))
}

/// Whether the ped may hold weapons (`None` if it has no weapon manager).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn weapons_enabled(ped: usize) -> Option<bool> {
    let wm = weapon_manager(ped);
    (wm != 0).then(|| rd::<u8>(wm + g::WEAPON_MGR_ENABLED) & g::WEAPON_MGR_ENABLED_BIT != 0)
}

/// Lets the ped hold weapons, through the game's own setter. Without it no weapon object is created
/// when a weapon is equipped.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn enable_weapons(ped: usize) {
    let h = script_handle(ped);
    if h[0] != 0 {
        game_fn!(g::PED_SET_WEAPONS_ENABLED, fn(*const [u64; 2], u64))(&h, 1);
    }
}

/// Asks the ped to draw an inventory item into its right hand. Tries the equip component's request
/// first (what works for the local player), then the script equip function. Returns whether the
/// direct request was accepted.
///
/// # Safety
/// `ped` must be a live `CPed` and `item` one of its inventory items.
pub unsafe fn draw_item(ped: usize, item: usize) -> bool {
    let id = entity_id(ped);
    let equip = game_fn!(g::EQUIP_COMPONENT, fn(u32) -> usize)(id);
    let wm = weapon_manager(ped);
    let key = (item + inv::ITEM_KEY) as *const u8;
    if equip != 0 && wm != 0 {
        let mut req = Block::<{ inv::EQUIP_REQ_SIZE }>::new();
        req.put(
            0,
            if rd::<u8>(wm + g::WEAPON_MGR_EQUIP_MODE) & 0x10 != 0 {
                1u32
            } else {
                2u32
            },
        );
        req.put(4, 3u32);
        req.put(0x0D, 1u8);
        req.put(0x0E, 1u8);
        if game_fn!(g::EQUIP_REQUEST, fn(usize, *const u8, u32, *mut u8) -> u8)(equip + inv::EQUIP_TARGET, key, 0, req.ptr()) != 0 {
            return true;
        }
    }
    let (k0, k1) = (rd::<u64>(item + inv::ITEM_KEY), rd::<u64>(item + inv::ITEM_KEY + 8));
    let key4: [u32; 4] = [(k0 >> 32) as u32, k0 as u32, (k1 >> 32) as u32, k1 as u32];
    // (ped, key, a3 = 0, slot = 0, instant = false, force = true, mode = 0)
    game_fn!(g::EQUIP_INVENTORY_WEAPON, fn(usize, *const u32, i32, i32, u8, u8, i32))(ped, key4.as_ptr(), 0, 0, 0, 1, 0);
    false
}

/// What the ped holds, as the HUD reads it (0 = nothing). Not always the weapon's own name hash.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn held_weapon(ped: usize) -> u32 {
    let wm = weapon_manager(ped);
    if wm == 0 {
        return 0;
    }
    let get = game_fn!(g::EQUIP_SLOTS_GET_WEAPON_HASH, fn(usize, u32) -> u32);
    let slots = wm + g::WEAPON_MGR_EQUIP_SLOTS;
    let (a, b) = (get(slots, 0), get(slots, 1));
    if a != b {
        a ^ b
    } else {
        a
    }
}

// --- Wanted level ---------------------------------------------------------------------------------------

/// The ped's wanted component, or 0 (only players have one).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn wanted_component(ped: usize) -> usize {
    game_fn!(g::WANTED_COMPONENT, fn(u32) -> usize)(entity_id(ped))
}

/// The ped's wanted level (0 without a wanted component).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn wanted_level(ped: usize) -> u32 {
    let w = wanted_component(ped);
    if w == 0 {
        0
    } else {
        rd::<i32>(w + g::WANTED_CURRENT_LEVEL).clamp(0, g::WANTED_MAX_LEVEL as i32) as u32
    }
}

/// Clears the player's wanted level the way the clear-wanted script command does.
///
/// # Safety
/// `ped` must be a live player `CPed`.
pub unsafe fn clear_wanted_level(ped: usize) {
    game_fn!(g::WANTED_CLEAR_FOR_PLAYER, fn(usize))(ped);
}

/// Sets the ped's wanted level at once, as the set-wanted script command does:
/// `Wanted_SetLevelForPed(ped, level, 1, 1, 1)`. 0 clears thoroughly.
///
/// # Safety
/// `ped` must be a live player `CPed`.
pub unsafe fn set_wanted_level(ped: usize, level: u32) {
    let level = level.min(g::WANTED_MAX_LEVEL) as i32;
    game_fn!(g::WANTED_SET_LEVEL, fn(usize, i32, u8, u8, u8))(ped, level, 1, 1, 1);
}

/// The highest wanted level the game currently allows.
pub fn max_wanted_level() -> u32 {
    // SAFETY: a game global, pinned by the verified setter.
    let v = unsafe { core::ptr::read_volatile(game_addr(g::WANTED_MAX_LEVEL_GLOBAL) as *const i32) };
    v.clamp(0, g::WANTED_MAX_LEVEL as i32) as u32
}

/// Sets the highest wanted level (clamped to the game's maximum, as the script command does).
/// 0 means the player can't become wanted.
pub fn set_max_wanted_level(max: u32) {
    game_fn!(g::WANTED_SET_MAX_LEVEL, fn(i32))(max.min(g::WANTED_MAX_LEVEL) as i32);
}

/// Whether crimes by the ped are ignored (no wanted points). `None` without a wanted component.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn ignored_by_police(ped: usize) -> Option<bool> {
    let w = wanted_component(ped);
    (w != 0).then(|| rd::<u32>(w + g::WANTED_FLAGS) & g::WANTED_IGNORE_CRIMES != 0)
}

/// Sets or clears the "crimes ignored" flag. Returns `false` without a wanted component.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ignored_by_police(ped: usize, ignored: bool) -> bool {
    let w = wanted_component(ped);
    if w == 0 {
        return false;
    }
    let f = rd::<u32>(w + g::WANTED_FLAGS);
    wr::<u32>(
        w + g::WANTED_FLAGS,
        if ignored {
            f | g::WANTED_IGNORE_CRIMES
        } else {
            f & !g::WANTED_IGNORE_CRIMES
        },
    );
    true
}

// --- The game's vehicle cheat -----------------------------------------------------------------------------

/// Runs the game's vehicle-cheat effect for a model: it loads the model synchronously and queues the
/// vehicle next to the player (it appears shortly after; no handle). It replaces the previous cheat
/// vehicle and marks the profile as having used cheats, like the game's own cheats.
///
/// The model must be a vehicle model the game knows (see [`lookup_model`]).
pub fn cheat_spawn_vehicle(model_hash: u64) {
    game_fn!(g::CHEAT_SPAWN_VEHICLE, fn(u64))(model_hash);
}
