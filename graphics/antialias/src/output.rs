//! Where NVIDIA's library writes its picture, and how it gets back to the engine: in the engine's own 8 bits, or for a scene the mod keeps
//! in float.

use crate::com::Obj;
use crate::float_scene::FloatScene;
use crate::ngx::{Ngx, Shape};
use crate::picture::{FMT_RGBA8, Picture};
use crate::scene::{Bound, Gpu, Step};

/// What is kept from call to call.
#[derive(Default)]
pub struct Output {
    /// For a picture in the engine's own format.
    plain: Option<Picture>,
    /// For one in float.
    float: Option<FloatScene>,
}

impl Output {
    /// Has the library make a picture of `shape` from `from.texture`, and draws it over `from.view`.
    ///
    /// # Safety
    /// As in `Ngx::evaluate`; the caller holds a `StateGuard`.
    pub unsafe fn make(&mut self, ctx: Obj, g: &Gpu, ngx: &mut Ngx, shape: Shape, from: &Bound, step: Step) -> Result<(), String> {
        let device = g.device as Obj;
        unsafe {
            if shape.hdr {
                return FloatScene::ensure(&mut self.float, device, shape)?.make(ctx, g, ngx, from, step);
            }
            let result = Picture::ensure(&mut self.plain, device, shape.output, FMT_RGBA8)?;
            ngx.evaluate(ctx, &g.inputs(from.texture, result.texture.0, step))?;
            result.put(ctx, g, from.view, g.ps_store);
        }
        Ok(())
    }
}
