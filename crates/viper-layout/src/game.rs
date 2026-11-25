//! Xbox Series `game_scarlett_master.exe` 1.0.2.1: the addresses, signatures and struct offsets
//! VIper uses.
//!
//! Every function or data reference is a [`Site`]: an RVA plus the first bytes expected there. Data
//! globals are pinned through an instruction that references them (`*_READ` sites), so a different
//! build is caught even when only data moved.
//!
//! Behaviour that still needs confirming in the game (as opposed to in the binary) is noted on
//! the entries concerned; see also `docs/architecture.md`.

use crate::{Build, Hook, HookKind, Site, VtableSlot};

macro_rules! site {
    ($(#[$m:meta])* $name:ident, $rva:literal, [$($b:literal)*]) => {
        $(#[$m])*
        pub const $name: Site = Site { name: stringify!($name), rva: $rva, bytes: &[$($b),*] };
    };
}

pub const TIMESTAMP: u32 = 0x6AF7_83D4;
pub const SIZE_OF_IMAGE: u32 = 0x0B06_D000;
pub const PREFERRED_BASE: u64 = 0x1_4000_0000;

// =================================================================================================
// The cheat-input handler (where VIper runs trainer actions) and the keyboard
// =================================================================================================

site!(
    /// `void Cheat_ProcessPadInput(void)`: the game's cheat-input handler. It turns newly pressed pad
    /// buttons into cheat-sequence characters; the game runs it as a job each time it handles input.
    /// VIper hooks it to run trainer actions: [`INPUT_DISPATCH`] detours its prologue
    /// (`push rsi; push rdi; push rbx; sub rsp, 0x30`, 7 position-independent bytes), so the
    /// runtime's hook entry runs first and the handler then runs unchanged.
    ///
    /// **To confirm in the game:** which thread runs this job. The effects the handler triggers are
    /// deferred to the main thread, which suggests a worker thread; the runtime therefore runs
    /// actions only on the thread it first saw (see `viper::runtime`).
    CHEAT_PROCESS_PAD_INPUT, 0x01BA_E8B0, [0x56 0x57 0x53 0x48 0x83 0xec 0x30 0x8b 0x35 0x93 0x56 0xe0 0x08 0xb1 0x01 0x83 0xce 0x08 0xe8 0x49 0xea 0x40 0x03]);

/// The hook the patcher installs.
pub const INPUT_DISPATCH: Hook = Hook {
    site: CHEAT_PROCESS_PAD_INPUT,
    kind: HookKind::Prologue { len: 7 },
};

site!(
    /// In `Keyboard_GetInputSource`: `mov ecx, [rip+X]; lea r9, [rip+Y]`, X = [`KEYBOARD_CURRENT`],
    /// Y = [`KEYBOARD_STATE`].
    KEYBOARD_STATE_READ, 0x0523_99C1, [0x8b 0x0d 0x21 0x81 0x87 0x04 0x4c 0x8d 0x0d 0x1a 0x7e 0x87 0x04]);
/// The keyboard table: two 256-byte buffers indexed by Windows virtual-key code; `0x80` = down.
/// The game's keyboard update fills the inactive buffer from GameInput readings, then flips
/// [`KEYBOARD_CURRENT`]. Left/right modifier keys appear under their own codes (`VK_LSHIFT`...).
///
/// **To confirm in the game:** that the platform delivers GameInput keyboard readings (otherwise the
/// table stays zero and no hotkey fires).
pub const KEYBOARD_STATE: u32 = 0x09AB_17E8;
/// u32 index (0/1) of the current buffer in [`KEYBOARD_STATE`].
pub const KEYBOARD_CURRENT: u32 = 0x09AB_1AE8;
pub const KEYBOARD_BUFFER: usize = 256;
pub const KEY_DOWN: u8 = 0x80;

// =================================================================================================
// Local player, entities, pools
// =================================================================================================

site!(
    /// `FindPlayerPed`: `mov rax, [rip+X]` where X ([`LOCAL_PLAYER_PED`]) holds the local `CPed*`.
    FIND_PLAYER_PED, 0x004B_0330, [0x84 0xc9 0x75 0x08 0x48 0x8b 0x05 0xfd 0x6a 0x6a 0x0a 0xc3]);
pub const LOCAL_PLAYER_PED: u32 = 0x0AB5_6E38;

site!(
    /// `CPed* PedFromEntityId(u32)`: reads the ped pool object pointer ([`PED_POOL`]).
    PED_FROM_ID, 0x0082_65C0, [0x48 0x8b 0x15 0x51 0x03 0x39 0x0a 0x89 0xc8 0x25 0xff 0xff 0x01 0x00 0x0f 0xaf 0x42 0x08 0x48 0x03 0x02 0xc3]);
pub const PED_POOL: u32 = 0x0ABB_6918;

site!(
    /// `CVehicle* VehicleFromEntityId(u32)`: generation-checked lookup in the vehicle pool
    /// ([`VEHICLE_POOL`]).
    VEHICLE_FROM_ID, 0x00BC_0170, [0x81 0xf9 0xff 0xff 0x01 0x00 0x75 0x03 0x31 0xc0 0xc3 0x48 0x8b 0x15 0x46 0xe7 0xff 0x09]);
pub const VEHICLE_POOL: u32 = 0x0ABB_E8C8;

site!(
    /// `u64 VehicleModels_HashAt(u32 n)`, the model hash of the n-th vehicle model:
    /// `mov rdx, [rip+X]` where X ([`VEHICLE_MODEL_POOL`]) holds the vehicle model pool.
    VEHICLE_MODEL_HASH_AT, 0x04AA_C670, [0x56 0x57 0x48 0x8b 0x15 0xc7 0xd5 0xa0 0x05 0x31 0xc0 0x39 0x4a 0x10 0x76 0x7a 0x44 0x8b 0x42 0x0c 0x45 0x85 0xc0 0x74]);
/// The pool of every vehicle model the game defines, loaded or not (the [`pool`] layout; each slot
/// is a vehicle model info, which is also its archetype).
pub const VEHICLE_MODEL_POOL: u32 = 0x0A4B_9C40;

/// Vehicle model info (an archetype; see [`archetype`] for the hash and type).
pub mod vehicle_model {
    /// u32 text label of the display name (`gameName`), as shown when entering the vehicle.
    pub const NAME_LABEL: usize = 0x118;
    /// u32 text label of the manufacturer (`vehicleMakeName`).
    pub const MAKE_LABEL: usize = 0x11C;
}

site!(
    /// `const char* Text_GetString(u32 label, bool emptyIfMissing)`: the UTF-8 text for a label in
    /// the player's language, from the loaded text blocks. Takes its own lock; copy the result at
    /// once (a block can unload).
    TEXT_GET_STRING, 0x010F_BF80, [0x48 0x83 0xec 0x28 0x41 0x89 0xd0 0x89 0xca 0x48 0x8d 0x4c 0x24 0x20 0x48 0xb8 0x00 0x00 0x00 0x00 0xff 0xff 0xff 0xff]);

// =================================================================================================
// The game's UI (Scaleform): showing a mod's own movie, drawn by the game's UI pass
// =================================================================================================

/// The Scaleform movie store object (a game global). Checked at run time through its vtable.
pub const SCALEFORM_STORE: u32 = 0x0AB4_2F70;
pub const SCALEFORM_STORE_VTABLE: u32 = 0x0656_89A0;
pub mod scaleform_store {
    /// `u32` index base of the store's slots in the streaming module table.
    pub const MODULE_BASE: usize = 8;
    /// The movie loader (`*(store + LOADER)`): loader impl at +8, its flags at +24.
    pub const LOADER: usize = 184;
    pub const LOADER_IMPL: usize = 8;
    pub const LOADER_FLAGS: usize = 24;
    /// In a store entry: the MovieDef.
    pub const ENTRY_MOVIE_DEF: usize = 8;
    /// Slot index bits of a slot id.
    pub const SLOT_INDEX_MASK: u32 = 0x3F_FFFF;
    /// A movie reference's request word with these bits set reads as "loaded" without streaming.
    pub const REQUEST_LOADED: u32 = 0x5000_0000;
}
site!(
    /// `MovieDef* GFxLoaderImpl_CreateMovieByUrl(LoaderImpl*, u32 flags, const char* url)`; accepts
    /// `memory:$<ptr>,<len>,0:<name>` URLs (uncompressed SWF/GFX).
    GFX_CREATE_MOVIE, 0x05A9_9D30, [0x4d 0x85 0xc0 0x74 0x1d 0x41 0x80 0x38 0x00 0x74 0x17 0x48 0x85 0xc9 0x74 0x12 0x89 0xd0 0x4c 0x89 0xc2 0x0d 0x01 0x00]);
site!(
    /// `char* MemoryUrl_Format(char* out, u32 outSize, const void* data, i32 len, u8 flag, const char* name)`:
    /// formats `memory:$%p,%d,%d:%s` the way the game's movie store does (flag 0).
    MEMORY_URL, 0x014E_7EB0, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x38 0x4c 0x8b 0xbc 0x24 0x98 0x00 0x00 0x00 0x40 0x8a 0xac 0x24]);
site!(
    /// `u32* ScaleformStore_AddSlot(store, u32* outSlot, u32 nameHash, u64 0)` (store vtable slot 28).
    SCALEFORM_STORE_ADD_SLOT, 0x0198_D1D0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x4c 0x89 0xce 0x48 0x89 0xd7 0x48 0x89 0xcb 0xe8 0x2b 0x00 0x00 0x00 0x8b 0x17 0x48]);
site!(
    /// `Entry* ScaleformStore_GetEntry(store, u32 slot)`.
    SCALEFORM_STORE_ENTRY, 0x0003_B530, [0x81 0xe2 0xff 0xff 0x3f 0x00 0x41 0xb8 0xff 0xff 0xff 0xff 0x48 0x8b 0x41 0x60 0x81 0xfa 0xff 0xff 0x3f 0x00 0x44 0x0f]);
site!(
    /// `u32 atHash32_NsRegister(u32 namespace, const char*)`; movie names use namespace 1.
    HASH32_NS, 0x04FC_1290, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x68 0xc5 0xf9 0x7f 0x74 0x24 0x50 0x49 0x89]);
site!(
    /// `void* GameAlloc(usize size)` (16-aligned; free with [`GAME_FREE`]).
    GAME_ALLOC, 0x04F9_7130, [0xba 0x10 0x00 0x00 0x00 0xe9 0x36 0x50 0xe0 0xff]);
site!(
    /// `View* SfMovieView_ctor(View* mem, const RefPair* {MovieRef*, 0}, const ViewParams*)`.
    SF_MOVIE_VIEW_CTOR, 0x0059_D520, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x48 0x8d 0x05 0xd2 0xb3 0xfc 0x05 0x48 0xc7 0x41 0x08 0xff 0xff 0xff 0xff 0xc7 0x41]);
pub mod movie_view {
    pub const SIZE: usize = 4352;
    /// `u32` state: 1 once the movie has run its first frame (ActionScript calls only then).
    pub const STATE: usize = 208;
    pub const STATE_READY: u32 = 1;
    /// `*(*(view + MOVIE) + ROOT)` is the ActionScript root object.
    pub const MOVIE: usize = 192;
    pub const ROOT: usize = 24;
    /// The root's vtable slot of `bool Invoke(root, const char* path, Value* result, const Value* args, u32 n)`.
    pub const VT_INVOKE: usize = 456;
    /// View request: float pos[4], size[2], scale[2], u32 hash, flags, 0, 1, 1.
    pub const PARAMS_SIZE: usize = 52;
    pub const PARAMS_FLAGS: u32 = 6;
    /// GFx value: two all-ones qwords, object interface (0), u32 type, data.
    pub const VALUE_SIZE: usize = 48;
    pub const VALUE_NULL: u32 = 1;
    pub const VALUE_BOOL: u32 = 2;
    pub const VALUE_INT: u32 = 3;
    pub const VALUE_STRING: u32 = 6;
}
site!(
    /// `void UIScene_ctor(Scene* mem, ctx, const u32* id, u8 kind)`; kind 2 = drawn by the layer passes.
    UI_SCENE_CTOR, 0x01CB_FCD0, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0x48 0x8d 0x05 0xf0 0xf8 0x64 0x04 0x48 0xc7 0x41 0x08 0xff 0xff 0xff 0xff]);
site!(
    /// `bool UISceneMgr_AddScene(mgr, scene)`: appended scenes are advanced and drawn every frame.
    UI_SCENE_ADD, 0x01B1_7990, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x58 0xc5 0xf9 0x7f 0x74 0x24 0x40 0x48 0x8d]);
site!(
    /// `Scene* UISceneMgr_FindSceneById(mgr, u32 id)`: `mgr + UI_SCENE_MGR_NONE` if there's none.
    UI_SCENE_FIND, 0x05A3_5620, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xcf 0x8b 0x49 0x08 0x41 0x89 0xd0 0x48 0x8b 0x77 0x10 0x48 0x89 0xf2 0xe8 0xe5]);
site!(
    /// `void UIScene_SetMovieView(scene, view)` (under the scene's lock).
    UI_SCENE_SET_VIEW, 0x0059_CAB0, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0x91 0x28 0x13 0x00 0x00 0x48 0x85 0xd2 0x74 0x3d 0x48 0x8b 0x41 0x08 0x48 0x83]);
site!(
    /// `void UISceneMgr_DestroySceneById(u32 id)`: `mov rsi, [rip+X]` where X ([`UI_SCENE_MGR`]) holds
    /// the UI scene manager.
    UI_SCENE_DESTROY, 0x0404_2C90, [0x56 0x48 0x83 0xec 0x30 0x48 0x8b 0x35 0x04 0x7f 0x95 0x05 0x48 0x85 0xf6 0x75 0x06]);
pub const UI_SCENE_MGR: u32 = 0x0999_ABA0;
pub mod ui_scene {
    pub const SIZE: usize = 4944;
    /// In the manager: the context `UIScene_ctor` takes, and the "no such scene" sentinel offset.
    pub const MGR_CTX: usize = 5112;
    pub const MGR_NONE: usize = 168;
    /// `u32` draw layer; layer 0 is advanced and drawn every frame.
    pub const LAYER: usize = 4900;
    pub const KIND_LAYERED: u8 = 2;
    /// Scene vtable slots of its recursive lock.
    pub const VT_LOCK: usize = 8;
    pub const VT_UNLOCK: usize = 16;
}

/// Entity pool object (peds and vehicles share the layout).
pub mod pool {
    pub const STORAGE: usize = 0x00;
    pub const STRIDE: usize = 0x08;
    pub const CAPACITY: usize = 0x0C;
    /// Pointer to `u32 flags[capacity]`; bits 17..26 are the slot generation.
    pub const FLAGS: usize = 0x28;
    /// A slot is live when `(live_mask & !flags[i]) == 0`.
    pub const LIVE_MASK: usize = 0x30;
    /// The generation bits of a slot's flags.
    pub const GENERATION_MASK: u32 = 0x07FE_0000;
}

/// Entity facade (`CEntity`, shared by peds and vehicles).
pub mod entity {
    /// Archetype pointer.
    pub const ARCHETYPE: usize = 0x20;
    /// Matrix rows (float4 each).
    pub const RIGHT: usize = 0x40;
    pub const FORWARD: usize = 0x50;
    pub const UP: usize = 0x60;
    /// Packed position: `f32 xRem, f32 yRem, f32 z, i16 cellX, i16 cellY`; world = rem + CELL * cell.
    pub const POSITION: usize = 0x70;
    pub const POSITION_CELL: f32 = 32.0;
    /// ECS entity id (bits 0..16 slot, 17..21 type).
    pub const ID: usize = 0x9C;
}

/// Model archetypes.
pub mod archetype {
    /// The 64-bit model hash.
    pub const MODEL_HASH: usize = 0x60;
    /// Model type in the low 3 bits.
    pub const MODEL_TYPE: usize = 153;
    pub const MODEL_TYPE_MASK: u8 = 7;
    pub const TYPE_VEHICLE: u8 = 5;
    pub const TYPE_PED: u8 = 6;
    /// Model id meaning "none" (low 22 bits).
    pub const INVALID_MODEL_ID: u32 = 0x3F_FFFF;
}

/// The CPed vtable and the slots called through it (checked by the patcher).
pub const CPED_VTABLE: u32 = 0x062F_7170;
/// `void SetPosition(CEntity*, const float4* worldPos, bool updateWorld, bool updatePhysics, bool warp)`.
pub const VT_SET_POSITION: u32 = 0x178;
pub const CPED_SET_POSITION: u32 = 0x052A_E150;
/// `void SetHeading(CEntity*, float radians)`.
pub const VT_SET_HEADING: u32 = 0x180;
pub const CPED_SET_HEADING: u32 = 0x01A3_A160;

// =================================================================================================
// Models
// =================================================================================================

site!(
    /// `CBaseModelInfo* GetArchetypeFromHashKey(u64 hash, u32* outModelId, bool)`.
    GET_ARCHETYPE_FROM_HASH, 0x000B_F810, [0x56 0x57 0x55 0x53 0x48 0x85 0xc9 0x74 0x4b 0x44 0x8b 0x15 0xb4 0x64 0x61 0x07]);
site!(
    /// `bool HasModelLoaded(u32 modelId)`.
    HAS_MODEL_LOADED, 0x04F1_6110, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x28 0x89 0xcd 0x81 0xe5 0xff 0xff 0x3f 0x00]);

// =================================================================================================
// Vehicles
// =================================================================================================

site!(
    /// `VehicleCreateParams::VehicleCreateParams(params*)`.
    VEH_PARAMS_CTOR, 0x0528_5AB0, [0x56 0x57 0x53 0x48 0x83 0xec 0x30 0xc5 0xf8 0x29 0x74 0x24 0x20 0x31 0xc0]);
site!(
    /// `CVehicle* CreateVehicleFromParams(params*)`: the synchronous creation vehicle population
    /// uses. Checks the model and budget, allocates from the vehicle pool, constructs and sets up;
    /// null if it can't.
    CREATE_VEHICLE_FROM_PARAMS, 0x0236_3CB0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0xe8 0xd3 0xff 0xff 0xff 0x84 0xc0 0x74 0x4c]);
site!(
    /// `bool World_RegisterNewEntity(manager, entity, params*, int slot /* -1 = allocate */)`: what
    /// vehicle population calls right after creation. The manager keeps the params pointer until it
    /// has processed the new entity.
    WORLD_REGISTER_NEW_ENTITY, 0x00A7_E7E0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x4c 0x89 0xc3 0x48 0x89 0xd7 0x48 0x89 0xce]);
site!(
    /// `mov rcx, [rip+X]`: X ([`WORLD_ENTITY_MANAGER`]) is the world entity manager.
    WORLD_MANAGER_READ, 0x00C2_FA70, [0x48 0x8b 0x0d 0xb9 0xb2 0xd7 0x08]);
pub const WORLD_ENTITY_MANAGER: u32 = 0x099A_AD30;
site!(
    /// `mov eax, [rip+X]` in the script vehicle creator: X ([`VEHICLE_COUNTER`]) is the creation
    /// counter stored into each params block.
    VEHICLE_COUNTER_READ, 0x04AB_8BED, [0x8b 0x05 0x5d 0x2b 0x76 0x05]);
pub const VEHICLE_COUNTER: u32 = 0x0A21_B750;
site!(
    /// Destructor of the params sub-object at [`vehicle_params::SUB_OBJECT`] (a `jmp` thunk).
    VEH_PARAMS_SUB_DTOR, 0x0528_58A0, [0xe9 0x2b 0x00 0x00 0x00 0xcc]);
site!(
    /// Releases the object pointer at [`vehicle_params::RESOURCE`] (null-safe).
    VEH_PARAMS_RELEASE, 0x0522_4170, [0x48 0x85 0xc9 0x0f 0x85 0x07 0x00 0x00 0x00 0xc3]);
site!(
    /// The game heap's free (a `jmp` thunk).
    GAME_FREE, 0x04D9_C130, [0xe9 0x1b 0x00 0x00 0x00 0xcc]);

/// `VehicleCreateParams`, filled the way the game's script vehicle creator fills it.
pub mod vehicle_params {
    pub const SIZE: usize = 0x800;
    /// How long a registered params block is kept before it is cleaned up (ms).
    pub const KEEP_MS: u64 = 3000;
    pub const MODEL_ID: usize = 0x630;
    /// u64: creation kind (5) and source (7).
    pub const KIND: usize = 0x634;
    pub const KIND_VALUE: u64 = 0x0000_0007_0000_0005;
    pub const ENTITY_TYPE: usize = 0x644;
    pub const ENTITY_TYPE_VALUE: u16 = 6;
    /// Four float4 rows: right, forward, up, position (plain world floats).
    pub const MATRIX: usize = 0x650;
    /// u32 creation counter (from [`super::VEHICLE_COUNTER`], pre-incremented).
    pub const COUNTER: usize = 0x2D0;
    /// "Has variation data" flag. Left at its default (1) without the data, vehicle setup
    /// dereferences an empty object, so it is cleared.
    pub const HAS_VARIATION: usize = 0x129;

    /// The rest of the script creator's defaults, applied after the constructor.
    pub const DEFAULTS: &[(usize, Value)] = &[
        (0x730, Value::U16(0x10)),
        (0x691, Value::U8(1)),
        (0x693, Value::U8(0)),
        (0x694, Value::U8(0)),
        (0x696, Value::U8(1)),
        (0x6E0, Value::U8(6)),
        (0x2D8, Value::U32(u32::MAX)),
        (0x2DC, Value::U32(0)),
        (0x098, Value::U32(0)),
        (0x09D, Value::U8(0)),
        (0x6C4, Value::U8(0)),
        (0x6C6, Value::U8(1)),
        (0x120, Value::U32(0)),
        (0x0D8, Value::U32(0)),
        (0x0DC, Value::U32(0)),
        (0x6D6, Value::U8(0)),
        (0x6D8, Value::F32(0.0)),
        (0x6D7, Value::U8(0)),
        (0x695, Value::U8(1)),
        (0x277, Value::U8(1)),
    ];

    /// A typed default value.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Value {
        U8(u8),
        U16(u16),
        U32(u32),
        F32(f32),
    }

    // Cleanup, in the script creator's order.
    pub const SUB_OBJECT: usize = 0x280;
    pub const SUB_OBJECT_TAG: usize = 0xD0;
    pub const SUB_OBJECT_TAG_VALUE: u64 = 0x16;
    pub const BUFFER_A_TAG: usize = 0x158;
    pub const BUFFER_A_TAG_VALUE: u64 = 0x10;
    pub const BUFFER_A_LEN: usize = 0x144;
    pub const BUFFER_A_CAP: usize = 0x140;
    pub const BUFFER_A: usize = 0x148;
    pub const RESOURCE: usize = 0x130;
    pub const BUFFER_B_LEN: usize = 0xCC;
    pub const BUFFER_B: usize = 0xD0;
}

// --- Seating a ped -------------------------------------------------------------------------------

site!(
    /// `PedVehicleComponent* GetOrCreate(CPed*)`, as the game's create-ped-inside-vehicle path
    /// calls it before seating.
    PED_VEHICLE_COMPONENT, 0x01B6_1240, [0x56 0x57 0x48 0x83 0xec 0x48 0x8b 0xb9 0x9c 0x00 0x00 0x00 0x48 0x89 0xce 0x89 0xf9]);
site!(
    /// `void SetPedInVehicle(PedVehicleComponent*, CVehicle*, int seat, int flags, float)`.
    SET_PED_IN_VEHICLE, 0x0162_8870, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0x68 0x03 0x00 0x00]);
/// Seat 0 is the driver.
pub const SEAT_DRIVER: u32 = 0;
/// Flags for an immediate placement (what the create-inside-vehicle path passes).
pub const SET_IN_VEHICLE_WARP: u64 = 0x10;

site!(
    /// `void Ped_SetDamageMultiplier(CPed*, int type, float mult)` (`mult` in xmm2): what the
    /// game's damage-proofs script command runs. Creates the ped's multiplier block (all 1.0) if it
    /// has none, then stores one of the [`damage::TYPES`] values. Every damage event is scaled by
    /// its type's value, and dropped entirely (no health loss, hit reaction or death) below 1e-6.
    PED_SET_DAMAGE_MULTIPLIER, 0x04BE_3640, [0x56 0x48 0x83 0xec 0x30 0xc5 0xf8 0x29 0x74 0x24 0x20 0xc5 0xf8 0x28 0xf2 0x89 0xd6 0xe8 0x5a 0x9f 0xff 0xff 0x48 0x85]);
site!(
    /// `PedComponent32* (u32 entityId)`: +[`damage::MULTIPLIERS`] points at the ped's damage
    /// multiplier block (null until one is set).
    PED_COMPONENT_32, 0x04ED_A820, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1 0xff 0xff 0x01 0x00 0x0f 0xaf 0x0d 0x91]);

/// Per-ped damage multipliers.
pub mod damage {
    /// In ped component 32: the multiplier block pointer.
    pub const MULTIPLIERS: usize = 0x110;
    /// In the block: `f32` for type `t` at `FIRST + STRIDE * t`.
    pub const FIRST: usize = 0xE4;
    pub const STRIDE: usize = 12;
    /// How many damage types there are.
    pub const TYPES: usize = 19;
}

site!(
    /// `PedComponent51* (u32 entityId)`: +[`PED_VEHICLE_INFO`] points at the ped's in-vehicle info.
    PED_COMPONENT_51, 0x04DA_6540, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a]);
pub const PED_VEHICLE_INFO: usize = 0x1080;
/// In-vehicle info: flags (bit [`VEHICLE_INFO_IN_VEHICLE`]) and the vehicle's entity id.
pub const VEHICLE_INFO_FLAGS: usize = 180;
pub const VEHICLE_INFO_IN_VEHICLE: u8 = 2;
pub const VEHICLE_INFO_VEHICLE_ID: usize = 248;
site!(
    /// `PedVehicleComponent* (u32 entityId)` without creating it. Set synchronously by
    /// [`SET_PED_IN_VEHICLE`]: flags bit 0x20 = seated, +2200 = that `CVehicle*`.
    PED_COMPONENT_71, 0x04DD_7540, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
pub const PED_VEHCOMP_FLAGS: usize = 16;
pub const PED_VEHCOMP_IN_VEHICLE: u32 = 0x20;
pub const PED_VEHCOMP_VEHICLE: usize = 2200;

// =================================================================================================
// Weapons
// =================================================================================================

site!(
    /// `void EntityToScriptHandle(CEntity*, Handle16* out, int mode)`; natives use mode 2.
    ENTITY_TO_SCRIPT_HANDLE, 0x002A_6520, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0xc5 0xf8 0x57 0xc0 0x48 0x89 0xd6]);
site!(
    /// `Rec* ItemDefRegistry_FindByHash(registry, u32 joaat)`: every item the game defines, loaded
    /// or not. `rec + ITEMDEF_REC_TYPE` is the item type ([`ITEM_TYPE_WEAPON`] for weapons).
    ITEMDEF_FIND, 0x00B1_ED80, [0x56 0x57 0x48 0x83 0xec 0x28 0x89 0xd6 0x48 0x89 0xcf 0xe8 0x80 0xfb 0xe1 0xff]);
site!(
    /// `mov rax, [rip+X]` in `ItemDef_GetPlacementRule`: X ([`ITEMDEF_REGISTRY`]) holds the item
    /// definition registry.
    ITEMDEF_REGISTRY_READ, 0x0333_9ED9, [0x48 0x8b 0x05 0xc0 0xd6 0x87 0x07]);
pub const ITEMDEF_REGISTRY: u32 = 0x0ABB_75A0;
/// In an item-definition record: the item's name hash (u32) and its type hash (u32).
pub const ITEMDEF_REC_HASH: usize = 0x08;
pub const ITEMDEF_REC_TYPE: usize = 0x10;
/// `joaat("weapon")`, the item type of weapons.
pub const ITEM_TYPE_WEAPON: u32 = 0xE68A_4A98;
site!(
    /// `WeaponInfo* WeaponInfo_FindByHash(u32 joaat)`. Only weapons whose info has been loaded are
    /// found, so it doesn't tell whether the game has a weapon; use [`ITEMDEF_FIND`] for that.
    WEAPON_INFO_FIND, 0x0008_1790, [0x41 0x57 0x41 0x56 0x41 0x54 0x56 0x57 0x53 0x48 0x83 0xec 0x28 0x85 0xc9 0x0f]);
site!(
    /// `Inventory* Inventory_Get(u32 entityId)`; null if the ped has none.
    INVENTORY_GET, 0x050A_B0D0, [0x48 0x83 0xec 0x28 0xe8 0x17 0x00 0x00 0x00 0x48 0x85 0xc0 0x74 0x09 0x48 0x8b]);
site!(
    /// `void Inventory_AddWeapon(inv+QUERY, u32* outTxn, WeaponGiveReq*, Callback*)`: how pickups add
    /// a weapon item. Queued; `txn == 0` means refused.
    INV_ADD_WEAPON, 0x02EE_4C60, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd8]);
site!(
    /// `Item* Inventory_FindItemByDefHash(inv+QUERY, u32* hash, int* slot, int* mode)`.
    INV_FIND_ITEM_BY_DEF, 0x01AE_EB20, [0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd0 0x00 0x00 0x00 0x48 0x89 0xd6]);
site!(
    /// `void Script_EquipPedInventoryWeapon(CPed*, u32 key[4], int, int slot, bool instant, bool force, int mode)`.
    EQUIP_INVENTORY_WEAPON, 0x04AA_3160, [0x41 0x57 0x41 0x56 0x41 0x54 0x56 0x57 0x53 0x48 0x83 0xec 0x48 0x48 0x85 0xc9]);
site!(
    /// `EquipComponent* (u32 entityId)`.
    EQUIP_COMPONENT, 0x050E_1520, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
site!(
    /// `bool Equip_Request(equip+0x10, key16*, u32 hand, EquipReq*)`: asks the player's equip logic
    /// to draw an inventory item into a hand.
    EQUIP_REQUEST, 0x0053_2B80, [0x48 0x83 0xec 0x68 0xc4 0xc1 0x7c 0x10 0x01 0x48 0x8d 0x44 0x24 0x30 0xc5 0xfc]);
site!(
    /// `WeaponManager* (u32 entityId)`; null if none.
    PED_WEAPON_MGR_COMPONENT, 0x04F3_A1D0, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
site!(
    /// `u32 EquipSlots_GetWeaponHash(slots*, u32 hand)`: what is in a hand (0 = nothing).
    EQUIP_SLOTS_GET_WEAPON_HASH, 0x00C1_73E0, [0x48 0x83 0xec 0x28 0xe8 0x17 0x00 0x00 0x00 0x48 0x89 0xc1 0x31 0xc0 0x48 0x85]);
site!(
    /// `void Script_SetPedWeaponsEnabled(Handle16*, bool)`: sets [`WEAPON_MGR_ENABLED_BIT`], without
    /// which no weapon object is created for an equip.
    PED_SET_WEAPONS_ENABLED, 0x04AA_44C0, [0x53 0x48 0x83 0xec 0x30 0x48 0x8b 0x01 0x48 0x8b 0x49 0x08 0x48 0x89 0x44 0x24]);

/// Weapon manager fields.
pub const WEAPON_MGR_EQUIP_SLOTS: usize = 0x1410;
pub const WEAPON_MGR_ENABLED: usize = 0x1454;
pub const WEAPON_MGR_ENABLED_BIT: u8 = 0x20;
/// Byte whose bit 0x10 picks the equip request's mode (1 if set, else 2).
pub const WEAPON_MGR_EQUIP_MODE: usize = 0x49;

/// Inventory fields.
pub mod inventory {
    /// The item-query sub-object the add/find functions take.
    pub const QUERY: usize = 0x190;
    /// Item container pointer; its hash map: u32 group count at +0x60, groups at +0x68 (each 16
    /// control bytes, then 16 × `{u64 key0, u64 key1, Item*}`; control byte >= 0x80 = empty).
    pub const CONTAINER: usize = 0x10;
    pub const MAP_GROUP_COUNT: usize = 0x60;
    pub const MAP_GROUPS: usize = 0x68;
    pub const MAP_GROUP_SIZE: usize = 400;
    /// Item: 16-byte key, definition pointer (`def + DEF_HASH` = u32 weapon joaat).
    pub const ITEM_KEY: usize = 0x20;
    pub const ITEM_DEF: usize = 0x38;
    pub const DEF_HASH: usize = 0x08;
    /// `WeaponGiveReq` (zeroed, then these fields).
    pub const GIVE_REQ_SIZE: usize = 0x88;
    pub const GIVE_WEAPON_HASH: usize = 0x64;
    pub const GIVE_REASON: usize = 0x70;
    pub const GIVE_AMMO: usize = 0x74;
    pub const GIVE_SLOT_HINT: usize = 0x78;
    /// "No slot": the game picks the weapon slot.
    pub const SLOT_NONE: u32 = 0xA121_2100;
    /// The reason pickups pass.
    pub const REASON_PICKUP: u32 = 0xBC93_F7C8;
    pub const CALLBACK_SIZE: usize = 0x70;
    /// `EquipReq` block size for [`super::EQUIP_REQUEST`].
    pub const EQUIP_REQ_SIZE: usize = 0x30;
    /// Equip component: the request target is at +0x10.
    pub const EQUIP_TARGET: usize = 0x10;
}

// =================================================================================================
// Wanted level
// =================================================================================================

site!(
    /// `CWantedComp* GetWantedComponent(u32 entityId)` (ECS component 74); null for peds without one
    /// (only players have one).
    WANTED_COMPONENT, 0x00D0_1E10, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x23 0x81 0xe1 0xff 0xff 0x01 0x00 0x0f 0xaf 0x0d 0xa1]);
site!(
    /// `void Script_ClearPlayerWantedLevel(CPed*)`: what the clear-wanted script command runs
    /// (clears the level and the incidents, refreshes the HUD for the local player).
    WANTED_CLEAR_FOR_PLAYER, 0x03EB_8530, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x85 0xc9 0x74 0x42 0x8b 0xb9 0x9c 0x00 0x00 0x00 0x48 0x89 0xce 0x89 0xf9 0xe8 0x95]);
site!(
    /// `void Wanted_SetLevelForPed(CPed*, int level, bool, bool, bool)`, called as `(ped, n, 1, 1, 1)`
    /// like the set-wanted script command. Takes effect in the same call. 0 clears thoroughly (also
    /// the ped's group and police tasks on it). Raising does nothing while crimes are ignored; a
    /// level above the maximum raises the maximum.
    WANTED_SET_LEVEL, 0x0236_7480, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd8 0x01 0x00 0x00 0x48 0x89 0xce 0x85 0xd2]);
site!(
    /// `void Wanted_SetMaxLevel(int max)`: writes [`WANTED_MAX_LEVEL_GLOBAL`] (its `mov [rip+X], ecx`
    /// is in these bytes) and the matching point cap. 0 = never wanted: every point write clamps to 0.
    WANTED_SET_MAX_LEVEL, 0x0582_F080, [0x56 0x57 0x48 0x83 0xec 0x28 0x89 0x0d 0x40 0x16 0x7f 0x04 0x83 0xf9 0x06 0x7c 0x13 0x8b 0x0d 0x25 0x5c 0x61 0x04 0x89]);
/// `g_WantedMaxLevel` (i32, default [`WANTED_MAX_LEVEL`]).
pub const WANTED_MAX_LEVEL_GLOBAL: u32 = 0x0A02_06CC;
site!(
    /// `Wanted_RecomputeLevel`: pins the points (+0x5F28) and level ([`WANTED_CURRENT_LEVEL`]) offsets.
    WANTED_LEVEL_READ, 0x009B_1440, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x28 0x5f 0x00 0x00 0x89 0xd7 0x8b 0x9e 0x2c 0x5f 0x00 0x00]);
site!(
    /// `Wanted_IgnoresCrimes`: pins [`WANTED_FLAGS`] bit [`WANTED_IGNORE_CRIMES`] (`mov eax, [rcx+0x14];
    /// and eax, 0x20`).
    WANTED_IGNORE_READ, 0x000E_A540, [0x85 0xd2 0x75 0x19 0x8b 0x41 0x14 0x83 0xe0 0x20 0x0b 0x81 0x38 0x5f 0x00 0x00 0x75 0x0f 0x83 0xb9 0x40 0x5f 0x00 0x00]);
/// Current wanted level (i32, 0..=[`WANTED_MAX_LEVEL`]) in the wanted component.
pub const WANTED_CURRENT_LEVEL: usize = 0x5F2C;
/// Wanted flags (u32). With [`WANTED_IGNORE_CRIMES`] set, crimes add no wanted points: police
/// ignore the player's crimes (this is the bit the matching script command sets).
pub const WANTED_FLAGS: usize = 0x14;
pub const WANTED_IGNORE_CRIMES: u32 = 0x20;
/// The game's highest wanted level.
pub const WANTED_MAX_LEVEL: u32 = 6;

// =================================================================================================
// The game's vehicle cheat
// =================================================================================================

site!(
    /// `void Cheat_SpawnVehicle(u64 modelHash)`: the effect behind the game's vehicle cheats. Loads
    /// the model synchronously, removes the previous cheat vehicle, needs 5 free vehicle-pool slots,
    /// and queues the vehicle, which appears next to the player shortly after (no handle is
    /// returned, and the player is not seated). Like every cheat effect it first marks the profile
    /// as having used cheats (a stat that may affect achievements).
    CHEAT_SPAWN_VEHICLE, 0x0301_1D30, [0x56 0x48 0x81 0xec 0xe0 0x07 0x00 0x00 0xc5 0xf8 0x29 0xb4 0x24 0xd0 0x07 0x00 0x00 0x48 0x8d 0x74 0x24 0x2c 0x45 0x31]);
/// The vehicle models the game's cheat effects spawn (64-bit model hashes; their names are not
/// known). The first one is used by two cheats.
pub const CHEAT_VEHICLES: [u64; 8] = [
    0x1D27_91CE_E56C_976B,
    0x3B9B_283A_5603_D341,
    0x4E86_41A5_68EE_2D15,
    0x71C4_65A1_4056_5342,
    0xC39F_87F8_ECBD_A3FB,
    0x76E8_A9BA_E0C0_7D92,
    0x53B4_CEE6_BF57_A0AC,
    0x10D3_23D5_55AC_74DB,
];

// =================================================================================================

/// The supported build.
pub const SUPPORTED: Build = Build {
    name: "Xbox Series game_scarlett_master.exe 1.0.2.1",
    timestamp: TIMESTAMP,
    size_of_image: SIZE_OF_IMAGE,
    preferred_base: PREFERRED_BASE,
    input_dispatch: INPUT_DISPATCH,
    sites: &[
        FIND_PLAYER_PED,
        PED_FROM_ID,
        VEHICLE_FROM_ID,
        GET_ARCHETYPE_FROM_HASH,
        HAS_MODEL_LOADED,
        VEH_PARAMS_CTOR,
        CREATE_VEHICLE_FROM_PARAMS,
        WORLD_REGISTER_NEW_ENTITY,
        WORLD_MANAGER_READ,
        VEHICLE_COUNTER_READ,
        VEH_PARAMS_SUB_DTOR,
        VEH_PARAMS_RELEASE,
        GAME_FREE,
        PED_VEHICLE_COMPONENT,
        SET_PED_IN_VEHICLE,
        PED_COMPONENT_51,
        PED_COMPONENT_71,
        PED_SET_DAMAGE_MULTIPLIER,
        PED_COMPONENT_32,
        ENTITY_TO_SCRIPT_HANDLE,
        WEAPON_INFO_FIND,
        ITEMDEF_FIND,
        ITEMDEF_REGISTRY_READ,
        INVENTORY_GET,
        INV_ADD_WEAPON,
        INV_FIND_ITEM_BY_DEF,
        EQUIP_INVENTORY_WEAPON,
        EQUIP_COMPONENT,
        EQUIP_REQUEST,
        PED_WEAPON_MGR_COMPONENT,
        EQUIP_SLOTS_GET_WEAPON_HASH,
        PED_SET_WEAPONS_ENABLED,
        KEYBOARD_STATE_READ,
        WANTED_COMPONENT,
        WANTED_CLEAR_FOR_PLAYER,
        WANTED_SET_LEVEL,
        WANTED_SET_MAX_LEVEL,
        WANTED_LEVEL_READ,
        WANTED_IGNORE_READ,
        CHEAT_SPAWN_VEHICLE,
        VEHICLE_MODEL_HASH_AT,
        TEXT_GET_STRING,
        GFX_CREATE_MOVIE,
        MEMORY_URL,
        SCALEFORM_STORE_ADD_SLOT,
        SCALEFORM_STORE_ENTRY,
        HASH32_NS,
        GAME_ALLOC,
        SF_MOVIE_VIEW_CTOR,
        UI_SCENE_CTOR,
        UI_SCENE_ADD,
        UI_SCENE_FIND,
        UI_SCENE_SET_VIEW,
        UI_SCENE_DESTROY,
    ],
    vtable_slots: &[
        VtableSlot {
            name: "CPed::SetPosition",
            vtable: CPED_VTABLE,
            slot: VT_SET_POSITION,
            target: CPED_SET_POSITION,
        },
        VtableSlot {
            name: "CPed::SetHeading",
            vtable: CPED_VTABLE,
            slot: VT_SET_HEADING,
            target: CPED_SET_HEADING,
        },
    ],
};
