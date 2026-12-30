//! A scene the mod keeps in float (`hdr_upgrade`): NVIDIA's library gets it in linear light, and the result goes back encoded like
//! the engine's.

use std::sync::OnceLock;

use crate::com::{Canvas, CreateViewFn, Obj, Owned, Tex2dDesc, vfn, vt};
use crate::frame::{FMT_BGRA8, Target};
use crate::ngx::{Ngx, Shape};
use crate::picture::Picture;
use crate::scene::{Bound, CreateShaderFn, Gpu, Pipe, SLOT_COLOR, Step};
use crate::shaders;

/// This file's passes, with the declarations of the others'.
const HLSL: &str = concat!(include_str!("../shaders/antialias.hlsl"), include_str!("../shaders/float.hlsl"));
/// DXGI_FORMAT_R16G16B16A16_FLOAT: the scene as the mod keeps it, and the pictures of this file.
pub const FMT_RGBA16F: u32 = 10;

/// The compiled code of the two passes.
struct Blobs {
    linear: Vec<u8>,
    encode: Vec<u8>,
}

/// Filled by `compile`.
static BLOBS: OnceLock<Result<Blobs, String>> = OnceLock::new();

/// Once, before the first frame that needs it.
pub fn compile() {
    BLOBS.get_or_init(|| {
        let c = |entry: &str| shaders::compile(HLSL, entry, "ps_5_0").map_err(|e| format!("{entry}: {e}"));
        Ok(Blobs { linear: c("ps_linear")?, encode: c("ps_encode")? })
    });
}

/// The scene is in float.
pub fn is_float(scene: &Tex2dDesc) -> bool {
    scene.format == FMT_RGBA16F
}

/// The target as the engine made it: the frame is recognised by its own formats.
pub fn as_plain(t: Target) -> Target {
    if t.fmt == FMT_RGBA16F { Target { fmt: FMT_BGRA8, ..t } } else { t }
}

/// The Direct3D objects for one size of the scene and one of the picture made of it.
pub struct FloatScene {
    shape: Shape,
    /// The pass into `linear`.
    ps_linear: Owned,
    /// The pass from `result` back into the scene.
    ps_encode: Owned,
    /// The scene in linear light.
    linear: Canvas,
    /// What NVIDIA's library made of it.
    result: Picture,
}

impl FloatScene {
    /// The one in `slot`, made anew for another shape.
    pub unsafe fn ensure(slot: &mut Option<FloatScene>, device: Obj, shape: Shape) -> Result<&FloatScene, String> {
        if slot.as_ref().is_none_or(|f| f.shape != shape) {
            *slot = None;
            *slot = Some(unsafe { FloatScene::new(device, shape) }?);
        }
        slot.as_ref().ok_or_else(|| "no float scene".to_string())
    }

    /// Makes them; the error is for the log.
    unsafe fn new(device: Obj, shape: Shape) -> Result<FloatScene, String> {
        let blobs = BLOBS.get().ok_or("the shaders of the float scene are not ready")?.as_ref().map_err(String::clone)?;
        unsafe {
            let create: CreateShaderFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_PIXEL_SHADER));
            let shader = |code: &[u8]| {
                let mut s: Obj = std::ptr::null_mut();
                create(device, code.as_ptr(), code.len(), std::ptr::null_mut(), &mut s);
                Some(Owned(s)).filter(|s| !s.0.is_null()).ok_or("could not create the shaders of the float scene")
            };
            let (ps_linear, ps_encode) = (shader(&blobs.linear)?, shader(&blobs.encode)?);
            let result = Picture::new(device, shape.output, FMT_RGBA16F)?;
            let linear = Canvas::new(device, shape.scene, FMT_RGBA16F).ok_or("could not create the texture of the float scene")?;
            Ok(FloatScene { shape, ps_linear, ps_encode, linear, result })
        }
    }

    /// Has NVIDIA's library make its picture from `from.texture`, and draws it over `from.view`. The caller holds a `StateGuard`.
    ///
    /// # Safety
    /// As in `Ngx::evaluate`.
    pub unsafe fn make(&self, ctx: Obj, g: &Gpu, ngx: &mut Ngx, from: &Bound, step: Step) -> Result<(), String> {
        unsafe {
            self.decode(ctx, g, from.texture)?;
            ngx.evaluate(ctx, &g.inputs(self.linear.tex, self.result.texture.0, step))?;
            self.result.put(ctx, g, from.view, self.ps_encode.0);
        }
        Ok(())
    }

    /// Fills `linear` from the texture `scene`. Leaves nothing bound.
    unsafe fn decode(&self, ctx: Obj, g: &Gpu, scene: Obj) -> Result<(), String> {
        let nul: Obj = std::ptr::null_mut();
        unsafe {
            let device = g.device as Obj;
            let create_view: CreateViewFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_SRV));
            let mut view = Owned(nul);
            if create_view(device, scene, &[FMT_RGBA16F, 4, 0, 1, 0, 0], &mut view.0) < 0 {
                return Err("could not read the float scene".to_string());
            }
            let p = Pipe { ctx };
            p.targets(&[self.linear.rtv]);
            p.full_screen(g.vs, g.cb, self.shape.scene);
            p.blend(nul);
            p.textures(SLOT_COLOR, &[view.0]);
            p.draw(self.ps_linear.0);
            p.textures(SLOT_COLOR, &[nul]);
            p.targets(&[nul]);
        }
        Ok(())
    }
}

impl Drop for FloatScene {
    fn drop(&mut self) {
        unsafe { self.linear.free() };
    }
}

#[cfg(test)]
#[path = "float_scene_tests.rs"]
mod tests;
