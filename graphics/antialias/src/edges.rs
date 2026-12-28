//! The last column and row of a moved picture.
//!
//! A viewport moved left or up by any fraction of a pixel ends inside the last column or row, and the graphics card then draws
//! nothing there (measured on an NVIDIA card: the end is rounded down, even for 0.004 of a pixel). What an earlier use of the texture
//! left there stays. The engine does read it: water and wet floors look up the scene past the border, and one bad row became a
//! blinking band at the bottom of the screen. The neighbour is copied over it before anybody reads the picture.

use std::ffi::c_void;

use crate::com::{Obj, Tex2dDesc, describe, release, vfn, vt};
use crate::scene::CopyRegionFn;

/// Strips kept: the scene's formats, a column and a row of each. More means that the size changed.
const MAX_STRIPS: usize = 8;

/// Whether the (column, row) at the end is lost to a picture moved by `j`.
pub(crate) fn lost(j: (f32, f32)) -> (bool, bool) {
    (j.0 < 0.0, j.1 < 0.0)
}

/// A copy inside one texture goes through a strip of its own. Valid for one device.
#[derive(Default)]
pub(crate) struct Edges {
    strips: Vec<(Tex2dDesc, Obj)>,
}

impl Edges {
    /// Repeats the neighbour in what `texture`, drawn with the picture moved by `j`, lost.
    ///
    /// # Safety
    /// `dev` and `ctx` live and of the same device as `texture`; called from a hook.
    pub(crate) unsafe fn fill(&mut self, dev: Obj, ctx: Obj, texture: Obj, j: (f32, f32)) {
        let Some(d) = (unsafe { describe(texture) }).filter(|d| d.samples == 1 && d.width > 1 && d.height > 1) else { return };
        let (column, row) = lost(j);
        unsafe {
            // The column first: the row then takes the corner from a whole neighbour.
            if column {
                self.repeat(dev, ctx, texture, &d, (1, d.height), (d.width - 1, 0), (d.width - 2, 0));
            }
            if row {
                self.repeat(dev, ctx, texture, &d, (d.width, 1), (0, d.height - 1), (0, d.height - 2));
            }
        }
    }

    unsafe fn repeat(&mut self, dev: Obj, ctx: Obj, texture: Obj, d: &Tex2dDesc, size: (u32, u32), to: (u32, u32), from: (u32, u32)) {
        unsafe {
            let Some(strip) = self.strip(dev, d.format, size) else { return };
            let copy: CopyRegionFn = std::mem::transmute(vfn(ctx, vt::CTX_COPY_SUBRESOURCE_REGION));
            copy(ctx, strip, 0, 0, 0, 0, texture, 0, &[from.0, from.1, 0, from.0 + size.0, from.1 + size.1, 1]);
            copy(ctx, texture, 0, to.0, to.1, 0, strip, 0, &[0, 0, 0, size.0, size.1, 1]);
        }
    }

    unsafe fn strip(&mut self, dev: Obj, format: u32, size: (u32, u32)) -> Option<Obj> {
        if let Some((_, t)) = self.strips.iter().find(|(d, _)| (d.format, d.width, d.height) == (format, size.0, size.1)) {
            return Some(*t);
        }
        if self.strips.len() >= MAX_STRIPS {
            self.free();
        }
        let desc = Tex2dDesc { width: size.0, height: size.1, mips: 1, array: 1, format, samples: 1, quality: 0, usage: 0, bind: 8 /* SHADER_RESOURCE */, cpu: 0, misc: 0 };
        let mut t: Obj = std::ptr::null_mut();
        unsafe {
            let create: unsafe extern "system" fn(Obj, *const Tex2dDesc, *const c_void, *mut Obj) -> i32 = std::mem::transmute(vfn(dev, vt::DEV_CREATE_TEXTURE2D));
            if create(dev, &desc, std::ptr::null(), &mut t) < 0 || t.is_null() {
                return None;
            }
        }
        self.strips.push((desc, t));
        Some(t)
    }

    fn free(&mut self) {
        for (_, t) in self.strips.drain(..) {
            unsafe { release(t) };
        }
    }
}

impl Drop for Edges {
    fn drop(&mut self) {
        self.free();
    }
}
