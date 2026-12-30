//! A texture NVIDIA's library writes a picture to, and putting it over what the engine drew.

use crate::com::{CreateTextureFn, CreateViewFn, Obj, Owned, Tex2dDesc, vfn, vt};
use crate::scene::{Gpu, Pipe, SLOT_COLOR};

/// DXGI_FORMAT_R8G8B8A8_UNORM.
pub const FMT_RGBA8: u32 = 28;

/// The texture, and what is needed to read it.
pub struct Picture {
    /// What the library writes to.
    pub texture: Owned,
    /// What shaders read it through.
    pub view: Owned,
    size: (u32, u32),
}

impl Picture {
    /// The one in `slot`, made anew for another size. A slot always has the same format.
    pub unsafe fn ensure(slot: &mut Option<Picture>, device: Obj, size: (u32, u32), format: u32) -> Result<&Picture, String> {
        if slot.as_ref().is_none_or(|p| p.size != size) {
            *slot = None; // its memory first
            *slot = Some(unsafe { Picture::new(device, size, format) }?);
        }
        slot.as_ref().ok_or_else(|| "no picture".to_string())
    }

    /// Makes one; `format`: DXGI's number.
    pub unsafe fn new(device: Obj, size: (u32, u32), format: u32) -> Result<Picture, String> {
        // Written by a compute shader: SHADER_RESOURCE | UNORDERED_ACCESS.
        let desc = Tex2dDesc { width: size.0, height: size.1, mips: 1, array: 1, format, samples: 1, bind: 0x88, ..Default::default() };
        let mut p = Picture { texture: Owned(std::ptr::null_mut()), view: Owned(std::ptr::null_mut()), size };
        unsafe {
            let create: CreateTextureFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_TEXTURE2D));
            let create_view: CreateViewFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_SRV));
            let made = create(device, &desc, std::ptr::null(), &mut p.texture.0) >= 0 && create_view(device, p.texture.0, &[format, 4, 0, 1, 0, 0], &mut p.view.0) >= 0;
            made.then_some(p).ok_or_else(|| "could not create the texture of the picture".to_string())
        }
    }

    /// Draws it over the whole of `target` with the pixel shader `ps`; alpha stays the engine's. The caller holds a `StateGuard`.
    pub unsafe fn put(&self, ctx: Obj, g: &Gpu, target: Obj, ps: Obj) {
        let p = Pipe { ctx };
        unsafe {
            p.targets(&[target]);
            p.full_screen(g.vs, g.cb, self.size);
            p.blend(g.blend);
            p.textures(SLOT_COLOR, &[self.view.0]);
            p.draw(ps);
            p.textures(SLOT_COLOR, &[std::ptr::null_mut()]);
        }
    }
}
