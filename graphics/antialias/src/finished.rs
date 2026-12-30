//! The picture as the engine finishes it, with its bloom and tone, and the draw that puts it on the screen's target: the first one of the
//! interface's pass, which copies it (or enlarges it, with a smaller scene) before anything of the interface.
//!
//! NVIDIA's library can take that picture instead of the scene at the end of the effects pass, whose vectors and depth still fit: it runs on
//! what the draw read, right after it, and its picture goes over the one on the screen. If it cannot, the engine's stays.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::com::{Obj, Owned, StateGuard, Tex2dDesc, texture_of, vfn, vt};
use crate::float_scene::is_float;
use crate::frame::FMT_BGRA8;
use crate::ngx::Shape;
use crate::scene::{Bound, FMT_BGRA8_TYPELESS, State, Step, fail, ours, with_state};

/// Draws of the interface's pass looked at for the one with the picture.
const MAX_LOOKS: u32 = 16;

/// The draw is looked for.
static LOOKING: AtomicBool = AtomicBool::new(false);
/// The library's picture is made there.
static WAITING: AtomicBool = AtomicBool::new(false);

/// What is kept of it from call to call.
#[derive(Default)]
pub struct Finished {
    /// For the library's picture, until it is made. None: the draw is only looked for.
    step: Option<Step>,
    /// Draws looked at in this frame.
    looks: u32,
    /// The draw came in this frame.
    seen: bool,
    /// It came in the last one.
    expected: bool,
}

/// The finished picture of a scene of `shape`: in the engine's own 8 bits, or in float when the scene is.
fn is_picture_of(d: &Tex2dDesc, shape: Shape) -> bool {
    let format = if shape.hdr { is_float(d) } else { matches!(d.format, FMT_BGRA8 | FMT_BGRA8_TYPELESS) };
    format && d.samples == 1 && (d.width, d.height) == shape.scene
}

impl Finished {
    /// The draw came in the last frame: it can be waited for.
    pub fn expected(&self) -> bool {
        self.expected
    }

    /// The effects pass is over: looks for the draw from here on. `step`: the library's picture is made there, with it.
    pub fn look(&mut self, step: Option<Step>) {
        (self.step, self.looks) = (step, 0);
        LOOKING.store(true, Relaxed);
        WAITING.store(step.is_some(), Relaxed);
    }

    /// A draw of the interface's pass was looked at; `found`: it is the one. True: that is where the library's picture is made.
    fn looked(&mut self, found: bool) -> bool {
        self.looks += 1;
        self.seen |= found;
        if found || self.looks >= MAX_LOOKS {
            stop();
        }
        found && self.step.is_some()
    }

    /// A frame is over. False: the draw did not come although the library's picture had to be made there.
    fn frame_over(&mut self) -> bool {
        stop();
        self.expected = std::mem::take(&mut self.seen);
        self.step.take().is_none()
    }
}

/// Looks no further in this frame.
fn stop() {
    LOOKING.store(false, Relaxed);
    WAITING.store(false, Relaxed);
}

impl State {
    /// A frame is over.
    pub fn finished_frame_over(&mut self) {
        if !self.antialias.finished.frame_over() {
            self.tell("the engine's finished picture did not come, or was not recognised");
        }
    }

    /// A draw is done. If it put the finished picture on the screen's target and the library's is to be made there: makes it. Returns the
    /// view of that target, which has nothing else yet.
    unsafe fn make_finished(&mut self, ctx: Obj) -> Option<Owned> {
        let shape = self.antialias.shape;
        let target = unsafe { interface_target(ctx, shape.output) }?;
        let picture = unsafe { bound_picture(ctx) }.filter(|(_, d)| is_picture_of(d, shape));
        if !self.antialias.finished.looked(picture.is_some()) {
            return None;
        }
        let (step, (color, _)) = (self.antialias.finished.step.take()?, picture?);
        let (g, ngx) = (self.gpu.as_ref()?, self.ngx.as_mut()?);
        let from = Bound { view: target.0, texture: color.0 };
        let made = unsafe {
            let _state = StateGuard::save(ctx);
            self.antialias.output.make(ctx, g, ngx, shape, &from, step)
        };
        if let Err(e) = made {
            fail(&e);
            return None;
        }
        self.done(shape.scene);
        Some(target)
    }
}

/// The render target view that is bound, if it is the interface's: of this size and with a depth buffer. The passes that finish the picture
/// have none.
unsafe fn interface_target(ctx: Obj, size: (u32, u32)) -> Option<Owned> {
    unsafe {
        let (mut view, mut depth) = (Owned(std::ptr::null_mut()), Owned(std::ptr::null_mut()));
        let get: unsafe extern "system" fn(Obj, u32, *mut Obj, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_OM_GET_RTS));
        get(ctx, 1, &mut view.0, &mut depth.0);
        if depth.0.is_null() {
            return None;
        }
        let (_, d) = texture_of(view.0)?;
        ((d.width, d.height) == size).then_some(view)
    }
}

/// The first texture of the pixel shader.
unsafe fn bound_picture(ctx: Obj) -> Option<(Owned, Tex2dDesc)> {
    unsafe {
        let mut view = Owned(std::ptr::null_mut());
        let get: unsafe extern "system" fn(Obj, u32, u32, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_PS_GET_SRVS));
        get(ctx, 0, 1, &mut view.0);
        texture_of(view.0)
    }
}

// ---- for the hooks ----

/// This frame's vectors are there, and the library's picture is made when the engine has finished its own.
pub fn waits_for_picture() -> bool {
    WAITING.load(Relaxed)
}

/// The draws of the engine are looked at (`after_draw`).
pub fn looks_at_draws() -> bool {
    LOOKING.load(Relaxed)
}

/// A draw of the engine on `ctx` is done: if it put the finished picture on the screen and the library makes its own of it, `made` gets a view
/// of the target that is on (alive during the call).
///
/// # Safety
/// `ctx` a live immediate context.
pub unsafe fn after_draw(ctx: Obj, made: impl FnOnce(Obj)) {
    if !looks_at_draws() || !ours(ctx) {
        return;
    }
    with_state(|s| {
        if let Some(picture) = unsafe { s.make_finished(ctx) } {
            made(picture.0);
        }
    });
}

#[cfg(test)]
#[path = "finished_tests.rs"]
mod tests;
