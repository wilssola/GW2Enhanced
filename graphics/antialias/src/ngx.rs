//! NVIDIA NGX without its SDK library: the driver's `_nvngx.dll` is loaded at run time and called through its exports. NVIDIA's own part,
//! `nvngx_dlss.dll`, is not built in: it is a file next to the settings.
//!
//! `NVSDK_NGX_Parameter` is a C++ class of the driver with overloaded virtual methods. MSVC lays overloads out in the reverse of
//! their declaration order; `Params::layout_ok` proves that order with a round trip before anything relies on it.

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

use crate::com::{Obj, vfn};
use crate::log;

/// NVIDIA's library.
const DLSS_DLL: &str = "nvngx_dlss.dll";

const SUCCESS: u32 = 1;
const VENDOR_NVIDIA: u32 = 0x10DE;
const SDK_VERSION: u32 = 0x15;
const FEATURE_SUPER_SAMPLING: u32 = 1;
/// The vectors have the size of the picture that goes in.
const FLAG_MV_LOW_RES: i32 = 1 << 1;
/// NVSDK_NGX_DLSS_Feature_Flags_IsHDR.
const FLAG_HDR: i32 = 1;
/// NVSDK_NGX_DLSS_Feature_Flags_AutoExposure: the library measures the brightness of a linear picture itself.
const FLAG_AUTO_EXPOSURE: i32 = 1 << 6;
/// The model to use when the scene is smaller than the output (NVSDK_NGX_DLSS_Hint_Render_Preset). NVIDIA's default for the smallest
/// scenes is a heavier one: on an RTX 3060 Ti it cost more than the smaller scene saves (docs/dlaa-dlss.md).
const PRESET_K: u32 = 11;
/// The parameters that ask for it, one per setting.
const PRESETS: [&CStr; 3] = [c"DLSS.Hint.Render.Preset.Quality", c"DLSS.Hint.Render.Preset.Balanced", c"DLSS.Hint.Render.Preset.Performance"];
/// Identifies this DLL to NGX (a custom engine must send a GUID).
const PROJECT_ID: &CStr = c"7a9e75a4-7beb-4a5a-b966-6bd4e76a013b";

// NVSDK_NGX_Parameter's vtable: eight Set overloads, eight Get overloads, Reset.
const SET_RESOURCE: usize = 2;
const SET_I32: usize = 3;
const SET_U32: usize = 4;
const SET_F32: usize = 6;
const GET_I32: usize = 11;
const GET_U32: usize = 12;
const GET_F32: usize = 14;

/// NVSDK_NGX_PathListInfo.
#[repr(C)]
struct PathList {
    paths: *const *const u16,
    len: u32,
}

/// NVSDK_NGX_LoggingInfo.
#[repr(C)]
struct Logging {
    callback: *const c_void,
    level: u32,
    disable_other_sinks: bool,
}

/// NVSDK_NGX_FeatureCommonInfo.
#[repr(C)]
struct CommonInfo {
    path_list: PathList,
    internal: *const c_void,
    logging: Logging,
}

/// NVSDK_NGX_FeatureDiscoveryInfo, with the project id variant of its identifier.
#[repr(C)]
struct DiscoveryInfo {
    sdk_version: u32,
    feature: u32,
    id_type: u32,
    project_id: *const c_char,
    engine: u32,
    engine_version: *const c_char,
    data_path: *const u16,
    common: *const CommonInfo,
}

/// NVSDK_NGX_FeatureRequirement.
#[repr(C)]
struct Requirement {
    unsupported: u32,
    min_architecture: u32,
    min_os: [u8; 255],
}

/// Whether DLAA and DLSS can run on this computer, and if not, what is missing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Support {
    Yes,
    /// Not an NVIDIA RTX card.
    Card,
    /// The NVIDIA driver is too old, or was installed without NGX.
    Driver,
    /// The Windows version is too old.
    System,
    /// `nvngx_dlss.dll` is not in the folder.
    File,
    /// NGX refused without a reason to act on (the log has the code).
    Other,
}

/// NGX's answer to the requirements query. The card comes first: nothing else is worth fixing without one.
fn support_of(result: u32, unsupported: u32) -> Support {
    match (result, unsupported) {
        (SUCCESS, 0) => Support::Yes,
        (SUCCESS, u) if u & 4 != 0 => Support::Card,
        (SUCCESS, u) if u & 2 != 0 => Support::Driver,
        (SUCCESS, u) if u & 8 != 0 => Support::System,
        _ => Support::Other,
    }
}

/// PCI vendor of a graphics card; 0 if it does not say.
unsafe fn vendor_of(adapter: Obj) -> u32 {
    const GET_DESC: usize = 8;
    // DXGI_ADAPTER_DESC: 304 bytes, the vendor after the 128 characters of the name.
    let mut desc = [0u64; 38];
    unsafe {
        let get: unsafe extern "system" fn(Obj, *mut u64) -> i32 = std::mem::transmute(vfn(adapter, GET_DESC));
        if get(adapter, desc.as_mut_ptr()) < 0 { 0 } else { desc[32] as u32 }
    }
}

/// Asks NGX whether DLAA and DLSS can run on `adapter`. It loads the driver's NGX and `nvngx_dlss.dll` and takes about a second:
/// not for the render thread, and not while NGX is in use.
///
/// # Safety
/// `adapter` must be a live `IDXGIAdapter`.
pub unsafe fn support(adapter: Obj, folder: &Path) -> Support {
    let Some(module) = load_driver() else {
        // The answer comes from NGX when there is one: the vendor can be disguised (Proton does it for some games).
        return if unsafe { vendor_of(adapter) } == VENDOR_NVIDIA { Support::Driver } else { Support::Card };
    };
    if !folder.join(DLSS_DLL).is_file() {
        return Support::File;
    }
    let Some(f) = (unsafe { GetProcAddress(module, c"NVSDK_NGX_D3D11_GetFeatureRequirements".as_ptr().cast()) }) else { return Support::Driver };
    let ask: RequirementsFn = unsafe { std::mem::transmute(f) };
    let data = wide(folder);
    let paths = [data.as_ptr()];
    let common = CommonInfo::new(&paths);
    let info = DiscoveryInfo {
        sdk_version: SDK_VERSION,
        feature: FEATURE_SUPER_SAMPLING,
        id_type: 1, // a project id
        project_id: PROJECT_ID.as_ptr(),
        engine: 0, // custom
        engine_version: c"1.0".as_ptr(),
        data_path: data.as_ptr(),
        common: &common,
    };
    let mut r = Requirement { unsupported: 0, min_architecture: 0, min_os: [0; 255] };
    let result = unsafe { ask(adapter, &info, &mut r) };
    log!("antialias: NGX requirements: result {result:#010x}, unsupported {:#x}, minimum architecture {:#x}", r.unsupported, r.min_architecture);
    support_of(result, r.unsupported)
}

type RequirementsFn = unsafe extern "C" fn(Obj, *const DiscoveryInfo, *mut Requirement) -> u32;
type InitFn = unsafe extern "C" fn(*const c_char, u32, *const c_char, *const u16, Obj, u32, *const CommonInfo) -> u32;
type CapabilitiesFn = unsafe extern "C" fn(*mut Obj) -> u32;
type CreateFn = unsafe extern "C" fn(Obj, u32, Obj, *mut Obj) -> u32;
type EvaluateFn = unsafe extern "C" fn(Obj, Obj, Obj, *const c_void) -> u32;
type ReleaseFn = unsafe extern "C" fn(Obj) -> u32;

impl CommonInfo {
    /// NGX looks for its libraries in `paths`, and logs nothing.
    fn new(paths: &[*const u16]) -> Self {
        CommonInfo { path_list: PathList { paths: paths.as_ptr(), len: paths.len() as u32 }, internal: std::ptr::null(), logging: Logging { callback: std::ptr::null(), level: 0, disable_other_sinks: true } }
    }
}

/// A path as Windows wants it.
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// The driver's NGX folder from the registry (Windows keeps `_nvngx.dll` in the driver store, not in System32).
fn driver_folder() -> Option<std::path::PathBuf> {
    let key: Vec<u16> = "SOFTWARE\\NVIDIA Corporation\\Global\\NGXCore\0".encode_utf16().collect();
    let value: Vec<u16> = "FullPath\0".encode_utf16().collect();
    let mut buf = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
    let n = buf.iter().position(|&c| c == 0)?;
    (r == 0 && n > 0).then(|| std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// The driver's `_nvngx.dll`.
fn load_driver() -> Option<*mut c_void> {
    let load = |p: &Path, flags: u32| {
        let m = unsafe { LoadLibraryExW(wide(p).as_ptr(), std::ptr::null_mut(), flags) };
        (!m.is_null()).then_some(m)
    };
    driver_folder()
        .and_then(|d| load(&d.join("_nvngx.dll"), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32))
        .or_else(|| load(Path::new("_nvngx.dll"), LOAD_LIBRARY_SEARCH_SYSTEM32))
}

/// The driver's parameter map.
#[derive(Clone, Copy)]
struct Params(Obj);

impl Params {
    /// Address of the virtual method in slot `i`.
    unsafe fn method(self, i: usize) -> usize {
        unsafe { *(*(self.0 as *const *const usize)).add(i) }
    }

    unsafe fn set_i32(self, k: &CStr, v: i32) {
        let f: unsafe extern "C" fn(Obj, *const c_char, i32) = unsafe { std::mem::transmute(self.method(SET_I32)) };
        unsafe { f(self.0, k.as_ptr(), v) }
    }

    unsafe fn set_u32(self, k: &CStr, v: u32) {
        let f: unsafe extern "C" fn(Obj, *const c_char, u32) = unsafe { std::mem::transmute(self.method(SET_U32)) };
        unsafe { f(self.0, k.as_ptr(), v) }
    }

    unsafe fn set_f32(self, k: &CStr, v: f32) {
        let f: unsafe extern "C" fn(Obj, *const c_char, f32) = unsafe { std::mem::transmute(self.method(SET_F32)) };
        unsafe { f(self.0, k.as_ptr(), v) }
    }

    unsafe fn set_resource(self, k: &CStr, v: Obj) {
        let f: unsafe extern "C" fn(Obj, *const c_char, Obj) = unsafe { std::mem::transmute(self.method(SET_RESOURCE)) };
        unsafe { f(self.0, k.as_ptr(), v) }
    }

    unsafe fn get_i32(self, k: &CStr) -> Option<i32> {
        let f: unsafe extern "C" fn(Obj, *const c_char, *mut i32) -> u32 = unsafe { std::mem::transmute(self.method(GET_I32)) };
        let mut v = 0;
        (unsafe { f(self.0, k.as_ptr(), &mut v) } == SUCCESS).then_some(v)
    }

    /// Writes and reads one value of each type: a different vtable order cannot give all three back.
    unsafe fn layout_ok(self) -> bool {
        unsafe {
            self.set_i32(c"gw2e.i", -7);
            self.set_u32(c"gw2e.u", 4_000_000_000);
            self.set_f32(c"gw2e.f", 1.25);
            let get_u: unsafe extern "C" fn(Obj, *const c_char, *mut u32) -> u32 = std::mem::transmute(self.method(GET_U32));
            let get_f: unsafe extern "C" fn(Obj, *const c_char, *mut f32) -> u32 = std::mem::transmute(self.method(GET_F32));
            let (mut u, mut f) = (0u32, 0f32);
            get_u(self.0, c"gw2e.u".as_ptr(), &mut u);
            get_f(self.0, c"gw2e.f".as_ptr(), &mut f);
            self.get_i32(c"gw2e.i") == Some(-7) && u == 4_000_000_000 && f == 1.25
        }
    }
}

/// What a feature is made for.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Shape {
    /// Size of the picture, its depth and its vectors.
    pub scene: (u32, u32),
    /// Size of what comes out.
    pub output: (u32, u32),
    /// The picture is linear light in float.
    pub hdr: bool,
    /// NVSDK_NGX_PerfQuality_Value.
    pub quality: i32,
}

/// What one evaluation reads and writes. The textures have the sizes of the feature.
pub struct Inputs {
    pub color: Obj,
    pub depth: Obj,
    pub motion: Obj,
    pub output: Obj,
    pub jitter: (f32, f32),
    /// The history does not belong to this picture (first frame, loading screen, new size).
    pub reset: bool,
}

/// NGX initialised on one device, with at most one feature.
pub struct Ngx {
    device: usize,
    params: Params,
    create: CreateFn,
    evaluate: EvaluateFn,
    release: ReleaseFn,
    feature: Obj,
    /// What the feature was made for.
    shape: Shape,
}

// The pointers are only used under the mutex of `scene.rs`, from the render thread (NGX is not thread-safe).
unsafe impl Send for Ngx {}

impl Ngx {
    /// Loads the driver's NGX and initialises it on `device`; `folder` is where `nvngx_dlss.dll` is.
    ///
    /// # Safety
    /// `device` must be a live `ID3D11Device`.
    pub unsafe fn new(device: Obj, folder: &Path) -> Result<Ngx, String> {
        if !folder.join(DLSS_DLL).is_file() {
            return Err(format!("{DLSS_DLL} is not in the folder"));
        }
        let module = load_driver().ok_or("the NVIDIA driver's NGX library (_nvngx.dll) was not found")?;
        let find = |name: &CStr| unsafe { GetProcAddress(module, name.as_ptr().cast()) }.ok_or_else(|| format!("the driver's NGX has no {name:?}"));
        unsafe {
            let init: InitFn = std::mem::transmute(find(c"NVSDK_NGX_D3D11_Init_ProjectID")?);
            let capabilities: CapabilitiesFn = std::mem::transmute(find(c"NVSDK_NGX_D3D11_GetCapabilityParameters")?);
            let create: CreateFn = std::mem::transmute(find(c"NVSDK_NGX_D3D11_CreateFeature")?);
            let evaluate: EvaluateFn = std::mem::transmute(find(c"NVSDK_NGX_D3D11_EvaluateFeature")?);
            let release: ReleaseFn = std::mem::transmute(find(c"NVSDK_NGX_D3D11_ReleaseFeature")?);

            let data = wide(folder);
            let paths = [data.as_ptr()];
            let info = CommonInfo::new(&paths);
            let r = init(PROJECT_ID.as_ptr(), 0 /* custom engine */, c"1.0".as_ptr(), data.as_ptr(), device, SDK_VERSION, &info);
            if r != SUCCESS {
                return Err(format!("NGX initialisation failed ({r:#010x})"));
            }
            let mut p: Obj = std::ptr::null_mut();
            let r = capabilities(&mut p);
            if r != SUCCESS || p.is_null() {
                return Err(format!("NGX gave no parameters ({r:#010x})"));
            }
            let params = Params(p);
            if !params.layout_ok() {
                return Err("NGX parameters have an unknown layout".to_string());
            }
            if params.get_i32(c"SuperSampling.Available").unwrap_or(0) == 0 {
                let old = params.get_i32(c"SuperSampling.NeedsUpdatedDriver").unwrap_or(0) != 0;
                let why = params.get_i32(c"SuperSampling.FeatureInitResult").unwrap_or(0);
                return Err(if old { "DLSS needs a newer NVIDIA driver".to_string() } else { format!("DLSS is not available on this system ({why:#010x})") });
            }
            Ok(Ngx { device: device as usize, params, create, evaluate, release, feature: std::ptr::null_mut(), shape: Shape::default() })
        }
    }

    /// The device it was initialised on. Only compared.
    pub fn device(&self) -> usize {
        self.device
    }

    /// Gives the feature and its memory back. The GPU must be done with it (`scene::wait_for_gpu`).
    pub fn drop_feature(&mut self) {
        if !self.feature.is_null() {
            unsafe { (self.release)(self.feature) };
            self.feature = std::ptr::null_mut();
        }
    }

    /// There is a feature, but for another shape: `ensure_feature` will drop it.
    pub fn outdated(&self, shape: Shape) -> bool {
        !self.feature.is_null() && self.shape != shape
    }

    /// Makes the feature for pictures of this shape; `Ok(true)` when a new one was made (no history yet).
    ///
    /// # Safety
    /// `ctx` must be the live immediate context of the device this was made on.
    pub unsafe fn ensure_feature(&mut self, ctx: Obj, shape: Shape) -> Result<bool, String> {
        if !self.feature.is_null() && self.shape == shape {
            return Ok(false);
        }
        self.drop_feature();
        let p = self.params;
        unsafe {
            for (k, v) in [(c"Width", shape.scene.0), (c"Height", shape.scene.1), (c"OutWidth", shape.output.0), (c"OutHeight", shape.output.1), (c"CreationNodeMask", 1), (c"VisibilityNodeMask", 1)] {
                p.set_u32(k, v);
            }
            p.set_i32(c"PerfQualityValue", shape.quality);
            for k in PRESETS {
                p.set_u32(k, PRESET_K);
            }
            p.set_i32(c"DLSS.Feature.Create.Flags", FLAG_MV_LOW_RES | if shape.hdr { FLAG_HDR | FLAG_AUTO_EXPOSURE } else { 0 });
            p.set_i32(c"DLSS.Enable.Output.Subrects", 0);
            p.set_i32(c"FreeMemOnReleaseFeature", 1);
            let r = (self.create)(ctx, FEATURE_SUPER_SAMPLING, p.0, &mut self.feature);
            if r != SUCCESS || self.feature.is_null() {
                self.feature = std::ptr::null_mut();
                return Err(format!("could not create the DLSS feature ({r:#010x})"));
            }
        }
        self.shape = shape;
        Ok(true)
    }

    /// Runs it once. NGX puts the D3D11 state it touches back.
    ///
    /// # Safety
    /// `ctx` as in `ensure_feature`, which must have succeeded; the inputs live textures, none bound for writing.
    pub unsafe fn evaluate(&mut self, ctx: Obj, i: &Inputs) -> Result<(), String> {
        let p = self.params;
        unsafe {
            for (k, v) in [(c"Color", i.color), (c"Output", i.output), (c"Depth", i.depth), (c"MotionVectors", i.motion)] {
                p.set_resource(k, v);
            }
            for (k, v) in [(c"Jitter.Offset.X", i.jitter.0), (c"Jitter.Offset.Y", i.jitter.1), (c"MV.Scale.X", 1.0), (c"MV.Scale.Y", 1.0), (c"DLSS.Pre.Exposure", 1.0), (c"DLSS.Exposure.Scale", 1.0)] {
                p.set_f32(k, v);
            }
            p.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", self.shape.scene.0);
            p.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", self.shape.scene.1);
            p.set_i32(c"Reset", i.reset as i32);
            let r = (self.evaluate)(ctx, self.feature, p.0, std::ptr::null());
            if r == SUCCESS { Ok(()) } else { Err(format!("DLSS failed ({r:#010x})")) }
        }
    }
}

impl Drop for Ngx {
    /// Releases the feature only: NGX itself stays initialised for the life of the process.
    fn drop(&mut self) {
        self.drop_feature();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_is_told_apart_and_the_card_comes_first() {
        assert_eq!(support_of(SUCCESS, 0), Support::Yes);
        assert_eq!(support_of(SUCCESS, 4), Support::Card);
        assert_eq!(support_of(SUCCESS, 2), Support::Driver);
        assert_eq!(support_of(SUCCESS, 8), Support::System);
        assert_eq!(support_of(SUCCESS, 2 | 4 | 8), Support::Card);
        assert_eq!(support_of(SUCCESS, 1), Support::Other);
        assert_eq!(support_of(0xBAD0_0012, 0), Support::Other, "a failed query says nothing about the card, it is not a yes");
    }

    #[test]
    fn the_structures_have_the_sizes_of_the_sdk() {
        assert_eq!(std::mem::size_of::<DiscoveryInfo>(), 56);
        assert_eq!(std::mem::size_of::<Requirement>(), 264);
    }
}
