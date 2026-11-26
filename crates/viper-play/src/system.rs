//! What the launcher checks about this PC before the game starts (graphics adapters, free
//! memory), and how it explains a game that stopped (VIctory's crash log).

use std::path::PathBuf;
use std::time::SystemTime;

/// The game needs about this much commit memory (RAM plus paging file), in GiB.
const NEEDED_COMMIT_GIB: u64 = 33;

/// One line per point worth knowing before the game starts, for the window and the log.
pub fn preflight(external_runtime: bool) -> Vec<String> {
    let mut notes = Vec::new();
    let adapters = adapters();
    for (i, a) in adapters.iter().enumerate() {
        println!(
            "graphics adapter {i}: {} (vendor {:#06x}, {} MB dedicated){}",
            a.name,
            a.vendor,
            a.dedicated_mb,
            if i == 0 { " <- used" } else { "" }
        );
    }
    if let Some(a) = adapters.first() {
        notes.push(format!("Graphics: {} ({} GB)", a.name, (a.dedicated_mb + 512) / 1024));
        if a.vendor == VENDOR_NVIDIA && !external_runtime {
            println!(
                "note: VIctory's support for NVIDIA cards is newer than for AMD ones; if the game stops \
                 with \"device removed\", see the README (Troubleshoot Installation)"
            );
        }
    }
    if let Some((free, limit)) = commit_gib() {
        println!("memory: {free} GiB of {limit} GiB commit free (the game needs about {NEEDED_COMMIT_GIB})");
        if free < NEEDED_COMMIT_GIB {
            notes.push(format!(
                "Low memory: {free} GB free, the game needs about {NEEDED_COMMIT_GIB} GB (RAM plus paging file). \
                 Close other programs or enlarge the paging file."
            ));
        }
    }
    notes
}

const VENDOR_NVIDIA: u32 = 0x10DE;

/// One line on how to control the game here: an Xbox-style (XInput) controller if one is
/// connected, otherwise the keyboard (VIctory reads no other controllers).
pub fn controls() -> String {
    use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
    // SAFETY: plain queries into a zeroed struct.
    let pads = (0..4u32)
        .filter(|&i| unsafe {
            let mut st: XINPUT_STATE = std::mem::zeroed();
            XInputGetState(i, &mut st) == 0
        })
        .count();
    println!("xbox-style controllers connected: {pads}");
    if pads > 0 {
        "Controller connected.".into()
    } else {
        "No Xbox controller: keyboard WASD/IJKL sticks, arrows D-pad, Enter = A, Esc = menu \
         (PlayStation pads need DS4Windows or Steam Input)."
            .into()
    }
}

pub(crate) struct Adapter {
    pub name: String,
    pub vendor: u32,
    pub dedicated_mb: u64,
    /// The user-mode driver's version (a.b.c.d), as the driver reports it.
    pub driver: Option<String>,
}

/// The hardware graphics adapters in DXGI's order; VIctory uses the first one (Windows' per-app
/// graphics preference changes the order).
pub(crate) fn adapters() -> Vec<Adapter> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    let mut out = Vec::new();
    // SAFETY: plain DXGI queries; no device is made.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return out;
        };
        let mut i = 0;
        while let Ok(a) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            let driver = a.CheckInterfaceSupport(&IDXGIDevice::IID).ok().map(|v| {
                let v = v as u64;
                format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
            });
            out.push(Adapter {
                name: String::from_utf16_lossy(&d.Description[..len]),
                vendor: d.VendorId,
                dedicated_mb: d.DedicatedVideoMemory as u64 >> 20,
                driver,
            });
        }
    }
    out
}

/// Installed RAM, in GiB.
pub(crate) fn ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain query into a zeroed struct of the documented size.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| (m.ullTotalPhys + (1 << 29)) >> 30)
    }
}

/// Free and total commit memory (RAM plus paging file), in GiB.
pub(crate) fn commit_gib() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain query into a zeroed struct of the documented size.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| (m.ullAvailPageFile >> 30, m.ullTotalPageFile >> 30))
    }
}

/// What to tell the player when the game stopped with `code`: VIctory's crash report from this
/// start (if it wrote one), in plain words where the cause is known.
pub fn explain_stop(code: i32, since: SystemTime) -> String {
    let crash = newest_crash_log(since);
    let tail = crash.as_ref().map(|(_, t)| t.as_str()).unwrap_or("");
    let lower = tail.to_ascii_lowercase();
    let msg = if lower.contains("device removed") || lower.contains("host gpu failure") {
        "The game stopped: the graphics card refused one of the game's commands (\"device removed\"). \
         Update your graphics driver and VIper."
            .to_string()
    } else if lower.contains("1455") || lower.contains("paging file") {
        "The game ran out of memory: close other programs or enlarge the paging file (it needs about \
         33 GB of RAM plus paging file)."
            .to_string()
    } else if lower.contains("amdxc64") || lower.contains("nvwgf2um") || lower.contains("igc64") {
        "The game stopped: the graphics driver crashed while preparing a shader.".to_string()
    } else {
        format!("The game stopped unexpectedly (code {:#x}).", code as u32)
    };
    crate::ui::log_line(&msg);
    msg
}

/// The newest `crashes.log` VIctory wrote since `since`, with its last few KB.
pub(crate) fn newest_crash_log(since: SystemTime) -> Option<(PathBuf, String)> {
    let data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("victory").join("data");
    let newest = std::fs::read_dir(&data)
        .ok()?
        .flatten()
        .map(|e| e.path().join("crashes.log"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .filter(|(t, _)| *t >= since)
        .max_by_key(|(t, _)| *t)?
        .1;
    let bytes = std::fs::read(&newest).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(4096)..];
    Some((newest, String::from_utf8_lossy(tail).into_owned()))
}

/// Free space where VIctory keeps its cache (its configured folder, by default under
/// `%LOCALAPPDATA%`), in GiB.
pub fn free_cache_gib() -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = victory_core::Config::load().ok()?.cache_dir;
    // The folder may not exist yet: ask about the nearest one that does.
    let dir = dir.ancestors().find(|d| d.exists())?.to_owned();
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a plain query; `wide` is NUL-terminated and outlives the call.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free >> 30)
}
