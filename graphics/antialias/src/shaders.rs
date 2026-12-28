//! Shaders: compiling this DLL's own, and telling the engine's vertex shaders apart by the hash of their code.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

use crate::com::{Obj, Owned, vfn};

/// The game has a few thousand; this bounds a runaway producer.
const MAX_KNOWN: usize = 16384;

pub fn fnv1a32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619))
}

/// Hash of the code of each vertex shader the engine made, by pointer.
static KNOWN: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);

/// A vertex shader was made. A pointer that is used again stands for the new one.
pub fn note(shader: usize, hash: u32) {
    let mut g = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() < MAX_KNOWN || m.contains_key(&shader) {
        m.insert(shader, hash);
    }
}

pub fn hash_of(shader: usize) -> Option<u32> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&shader).copied()
}

type CompileFn = unsafe extern "system" fn(*const c_void, usize, *const u8, *const c_void, *const c_void, *const u8, *const u8, u32, u32, *mut Obj, *mut Obj) -> i32;

fn compiler() -> Option<CompileFn> {
    static F: OnceLock<usize> = OnceLock::new();
    let addr = *F.get_or_init(|| unsafe {
        let name: Vec<u16> = "d3dcompiler_47.dll\0".encode_utf16().collect();
        // Next to the test program, or the system's.
        let flags = if cfg!(test) { 0 } else { LOAD_LIBRARY_SEARCH_SYSTEM32 };
        let m = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), flags);
        if m.is_null() { 0 } else { GetProcAddress(m, c"D3DCompile".as_ptr().cast()).map_or(0, |f| f as usize) }
    });
    (addr != 0).then(|| unsafe { std::mem::transmute::<usize, CompileFn>(addr) })
}

/// Content of an `ID3DBlob` (GetBufferPointer is slot 3, GetBufferSize 4).
unsafe fn content(blob: &Owned) -> Vec<u8> {
    if blob.0.is_null() {
        return Vec::new();
    }
    unsafe {
        let data: unsafe extern "system" fn(Obj) -> *const u8 = std::mem::transmute(vfn(blob.0, 3));
        let size: unsafe extern "system" fn(Obj) -> usize = std::mem::transmute(vfn(blob.0, 4));
        std::slice::from_raw_parts(data(blob.0), size(blob.0)).to_vec()
    }
}

/// Compiles HLSL; the error is the compiler's message.
pub fn compile(hlsl: &str, entry: &str, profile: &str) -> Result<Vec<u8>, String> {
    let f = compiler().ok_or("d3dcompiler_47.dll is not available")?;
    let (entry, profile) = (format!("{entry}\0"), format!("{profile}\0"));
    let (mut code, mut errors): (Obj, Obj) = (std::ptr::null_mut(), std::ptr::null_mut());
    let nul = std::ptr::null::<c_void>();
    let r = unsafe { f(hlsl.as_ptr().cast(), hlsl.len(), nul.cast(), nul, nul, entry.as_ptr(), profile.as_ptr(), 0, 0, &mut code, &mut errors) };
    let (code, errors) = (Owned(code), Owned(errors));
    let code = unsafe { content(&code) };
    if r < 0 || code.is_empty() {
        return Err(format!("{r:#010x} {}", String::from_utf8_lossy(&unsafe { content(&errors) }).trim()));
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shader_is_known_by_its_pointer_until_that_is_used_again() {
        assert_eq!(fnv1a32(b"a"), 0xe40c292c);
        assert_eq!(hash_of(0x1000), None);
        note(0x1000, 1);
        note(0x1000, 2);
        assert_eq!(hash_of(0x1000), Some(2));
    }

    #[test]
    fn a_shader_with_an_error_says_which() {
        let e = compile("float4 main() : SV_Target { return nothing; }", "main", "ps_5_0").unwrap_err();
        assert!(e.contains("nothing"), "{e}");
    }
}
