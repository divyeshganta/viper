//! A mod's own Scaleform movie, shown through the game's UI: the movie is registered in the game's
//! movie store, given a view, and put on a UI scene the game advances and draws every frame by
//! itself. The mod only calls into the movie's ActionScript when something changes.
//!
//! The movie stays loaded for the rest of the session once created (it is hidden, not unloaded).
//! Everything here runs on VIper's home thread, inside the hook.

use alloc::boxed::Box;
use alloc::ffi::CString;
use alloc::vec::Vec;
use core::ffi::c_char;

use viper_layout::game::{self as g, movie_view as mv, scaleform_store as ss, ui_scene};

use crate::engine::rd;
use crate::link::game_addr;

/// The scene id VIper's movie uses ("VIPR").
const SCENE_ID: u32 = 0x5649_5052;

/// A movie on screen.
pub struct Movie {
    /// The movie bytes, kept alive for the game (it reads them in place).
    _bytes: &'static [u8],
    /// The 12-byte movie reference the view points at; must outlive the view.
    _reference: Box<[u32; 3]>,
    view: usize,
    scene: usize,
}

// The movie is only touched on the home thread; the runtime keeps it in its own state.
unsafe impl Send for Movie {}

/// An ActionScript argument.
pub enum Arg<'a> {
    Null,
    Str(&'a str),
    Int(i32),
    Bool(bool),
}

#[repr(C)]
struct Value {
    managed: [u64; 2],
    object: usize,
    kind: u32,
    _pad: u32,
    data: u64,
    _pad2: u64,
}
const _: () = assert!(core::mem::size_of::<Value>() == mv::VALUE_SIZE);

macro_rules! call {
    ($site:expr, fn($($a:ty),*) $(-> $r:ty)?) => {
        core::mem::transmute::<usize, extern "C" fn($($a),*) $(-> $r)?>(game_addr($site.rva))
    };
}

impl Movie {
    /// Loads `bytes` (an uncompressed AS3 SWF or GFX) as movie `name` and puts it on screen, in
    /// scene `slot` (one per mod linked into the game, so each mod's menu has its own; the movie
    /// name must differ between slots too).
    ///
    /// # Safety
    /// Call only on VIper's home thread inside the hook, once the game's UI is up.
    pub unsafe fn create(bytes: &'static [u8], name: &str, slot: u16) -> Result<Movie, &'static str> {
        let scene_id = SCENE_ID.wrapping_add(slot as u32);
        let store = game_addr(g::SCALEFORM_STORE);
        if rd::<usize>(store) != game_addr(g::SCALEFORM_STORE_VTABLE) {
            return Err("the movie store isn't where this build keeps it");
        }
        let mgr = rd::<usize>(game_addr(g::UI_SCENE_MGR));
        if mgr == 0 {
            return Err("the game's UI isn't up yet");
        }
        let find = call!(g::UI_SCENE_FIND, fn(usize, u32) -> usize);
        if find(mgr, scene_id) != mgr + ui_scene::MGR_NONE {
            return Err("the menu scene already exists");
        }

        // 1. Load.
        let loader = rd::<usize>(store + ss::LOADER);
        if loader == 0 {
            return Err("the game's movie loader isn't up yet");
        }
        let cname = CString::new(name).map_err(|_| "bad movie name")?;
        let mut url = [0u8; 256];
        call!(g::MEMORY_URL, fn(*mut u8, u32, *const u8, i32, u8, *const c_char) -> usize)(
            url.as_mut_ptr(),
            url.len() as u32,
            bytes.as_ptr(),
            bytes.len() as i32,
            0,
            cname.as_ptr(),
        );
        let def = call!(g::GFX_CREATE_MOVIE, fn(usize, u32, *const u8) -> usize)(
            rd::<usize>(loader + ss::LOADER_IMPL),
            rd::<u32>(loader + ss::LOADER_FLAGS),
            url.as_ptr(),
        );
        if def == 0 {
            return Err("the game couldn't load the movie");
        }

        // 2. Register it in the store under its name.
        let hash = call!(g::HASH32_NS, fn(u32, *const c_char) -> u32)(1, cname.as_ptr());
        let mut slot = 0u32;
        call!(g::SCALEFORM_STORE_ADD_SLOT, fn(usize, *mut u32, u32, u64) -> usize)(store, &mut slot, hash, 0);
        let entry = call!(g::SCALEFORM_STORE_ENTRY, fn(usize, u32) -> usize)(store, slot);
        if entry == 0 {
            return Err("the movie store had no free slot");
        }
        *((entry + ss::ENTRY_MOVIE_DEF) as *mut usize) = def;

        // 3. A reference that reads as loaded, and a view of it.
        let request = ss::REQUEST_LOADED | (rd::<u32>(store + ss::MODULE_BASE) + (slot & ss::SLOT_INDEX_MASK));
        let reference = Box::new([hash, request, mv::PARAMS_FLAGS]);
        let mut params = [0u8; mv::PARAMS_SIZE];
        let put = |p: &mut [u8], at: usize, v: [u8; 4]| p[at..at + 4].copy_from_slice(&v);
        put(&mut params, 24, 1.0f32.to_le_bytes());
        put(&mut params, 28, 1.0f32.to_le_bytes());
        put(&mut params, 32, hash.to_le_bytes());
        put(&mut params, 36, mv::PARAMS_FLAGS.to_le_bytes());
        put(&mut params, 44, 1u32.to_le_bytes());
        put(&mut params, 48, 1u32.to_le_bytes());
        let alloc = call!(g::GAME_ALLOC, fn(usize) -> usize);
        let view = alloc(mv::SIZE);
        if view == 0 {
            return Err("out of memory");
        }
        let pair: [usize; 2] = [&*reference as *const [u32; 3] as usize, 0];
        call!(g::SF_MOVIE_VIEW_CTOR, fn(usize, *const [usize; 2], *const u8) -> usize)(view, &pair, params.as_ptr());

        // 4. A scene the game draws every frame, showing the view.
        let scene = alloc(ui_scene::SIZE);
        if scene == 0 {
            return Err("out of memory");
        }
        let id = scene_id;
        call!(g::UI_SCENE_CTOR, fn(usize, usize, *const u32, u8))(
            scene,
            rd::<usize>(mgr + ui_scene::MGR_CTX),
            &id,
            ui_scene::KIND_LAYERED,
        );
        *((scene + ui_scene::LAYER) as *mut u32) = 0;
        if !call!(g::UI_SCENE_ADD, fn(usize, usize) -> bool)(mgr, scene) {
            return Err("the game refused the scene");
        }
        let m = Movie {
            _bytes: bytes,
            _reference: reference,
            view,
            scene,
        };
        m.locked(|| call!(g::UI_SCENE_SET_VIEW, fn(usize, usize))(scene, view));
        Ok(m)
    }

    /// Whether the movie has run its first frame (ActionScript can be called).
    pub fn ready(&self) -> bool {
        unsafe { rd::<u32>(self.view + mv::STATE) == mv::STATE_READY }
    }

    /// Calls the ActionScript function at `path` (e.g. `"root.show"`). `None` if the movie isn't
    /// ready yet; otherwise whether the call ran.
    pub fn invoke(&self, path: &str, args: &[Arg<'_>]) -> Option<bool> {
        if !self.ready() {
            return None;
        }
        let path = CString::new(path).ok()?;
        // Strings must stay alive for the call (the game copies them).
        let strings: Vec<Option<CString>> = args
            .iter()
            .map(|a| match a {
                Arg::Str(s) => Some(CString::new(s.replace('\0', "")).unwrap_or_default()),
                _ => None,
            })
            .collect();
        let values: Vec<Value> = args
            .iter()
            .zip(&strings)
            .map(|(a, s)| {
                let (kind, data) = match a {
                    Arg::Null => (mv::VALUE_NULL, 0),
                    Arg::Str(_) => (mv::VALUE_STRING, s.as_ref().map_or(0, |s| s.as_ptr() as u64)),
                    Arg::Int(i) => (mv::VALUE_INT, *i as u32 as u64),
                    Arg::Bool(b) => (mv::VALUE_BOOL, *b as u64),
                };
                Value { managed: [u64::MAX; 2], object: 0, kind, _pad: 0, data, _pad2: 0 }
            })
            .collect();
        unsafe {
            let movie = rd::<usize>(self.view + mv::MOVIE);
            if movie == 0 {
                return None;
            }
            let root = rd::<usize>(movie + mv::ROOT);
            if root == 0 {
                return None;
            }
            let invoke: extern "C" fn(usize, *const c_char, *mut Value, *const Value, u32) -> bool =
                core::mem::transmute(rd::<usize>(rd::<usize>(root) + mv::VT_INVOKE));
            Some(self.locked(|| invoke(root, path.as_ptr(), core::ptr::null_mut(), values.as_ptr(), values.len() as u32)))
        }
    }

    /// Runs `f` holding the scene's lock (the game holds it while it advances and draws the scene).
    fn locked<R>(&self, f: impl FnOnce() -> R) -> R {
        unsafe {
            let vt = rd::<usize>(self.scene);
            let lock: extern "C" fn(usize) = core::mem::transmute(rd::<usize>(vt + ui_scene::VT_LOCK));
            let unlock: extern "C" fn(usize) = core::mem::transmute(rd::<usize>(vt + ui_scene::VT_UNLOCK));
            lock(self.scene);
            let r = f();
            unlock(self.scene);
            r
        }
    }
}
