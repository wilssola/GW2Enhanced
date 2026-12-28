//! DLAA and DLSS (`graphics/antialias`, `docs/dlaa-dlss.md`): hands them the Direct3D calls the mod hooks, and gives the other effects what they
//! need to know of them. They have switches of their own and do not follow the Enabled switch of the effects.

use std::path::Path;
use std::sync::Mutex;

use crate::classify::classify;
use crate::d3d::{self, IgnoreScope, Obj, ignoring};
use crate::passes::Pass;
use crate::{aniso, gameoptions, log, photo};

pub use gw2antialias::{Antialias, DlssMode, Support, Viewport, failed, note_vertex_shader, running, scale_missing, scene_size, status_text, support, waits_for_picture, working};

/// The player's choice, whether the game's own options leave room for it or not.
static CHOICE: Mutex<Antialias> = Mutex::new(Antialias::Off);

/// What is left of `choice` with the game's own options: with its Antialiasing neither can run, for that draws over the frame's end, and
/// DLAA needs a scene of the screen's size.
fn allowed(choice: Antialias, antialiasing: bool, sampling: bool) -> Antialias {
    match choice {
        _ if antialiasing => Antialias::Off,
        Antialias::Dlaa if sampling => Antialias::Off,
        _ => choice,
    }
}

/// `allowed`, with the game's options as they are now.
pub fn allowed_now(choice: Antialias) -> Antialias {
    allowed(choice, gameoptions::antialiasing(), gameoptions::sampling())
}

/// Takes the player's choice, from the next frame on. While the game's own options stand in its way it rests, and comes back with them.
pub fn set_wanted(choice: Antialias) {
    *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = choice;
}

/// `folder`: where the player's `nvngx_dlss.dll` is.
pub fn init(choice: Antialias, folder: &Path) {
    set_wanted(choice);
    let host = gw2antialias::Host { log: |line| log!("{line}"), complete: d3d::antialias_hooked, quiet: || Box::new(IgnoreScope::new()) };
    gw2antialias::init(choice, folder, host);
}

/// Runs `f`, which makes Direct3D calls of its own, if one of the two is at work and the call that led here is the game's.
fn handed<R>(f: impl FnOnce() -> R) -> Option<R> {
    if !gw2antialias::active() || ignoring() {
        return None;
    }
    let _ignore = IgnoreScope::new();
    Some(f())
}

/// Frame boundary. `last`: the passes of the frame that is over.
///
/// # Safety
/// `ctx`: the game's immediate context, live, or null when the frame drew nothing.
pub unsafe fn frame_begin(ctx: Obj, last: &[Pass], screen: (u32, u32)) {
    let _ignore = IgnoreScope::new();
    gw2antialias::set_wanted(allowed_now(*CHOICE.lock().unwrap_or_else(|e| e.into_inner())));
    let full_scene = running().dlss().is_some() && classify(last, screen).is_ok();
    unsafe { gw2antialias::frame_begin(ctx, screen, full_scene) };
    aniso::set_scene_bias(gw2antialias::mip_bias());
}

/// The engine is about to bind other targets.
///
/// # Safety
/// `ctx` a live immediate context, `rtvs` null or `num` render target views.
pub unsafe fn on_targets(ctx: Obj, num: u32, rtvs: *const Obj, dsv: Obj) {
    handed(|| unsafe { gw2antialias::on_targets(ctx, num, rtvs, dsv) });
}

/// The engine sets `viewports`: the ones to set instead, if there are any.
pub fn on_viewports(ctx: Obj, viewports: &[Viewport]) -> Option<Vec<Viewport>> {
    handed(|| gw2antialias::on_viewports(ctx, viewports)).flatten()
}

/// The engine is about to copy `src`.
pub fn before_copy(ctx: Obj, src: Obj) {
    // SAFETY: the hooks hand over what the engine calls Direct3D with.
    handed(|| unsafe { gw2antialias::before_copy(ctx, src) });
}

/// A draw of the engine; `indexed`: the arguments of a plain `DrawIndexed`.
pub fn on_draw(ctx: Obj, indexed: Option<(u32, u32, i32)>) {
    // SAFETY: the hooks hand over what the engine calls Direct3D with.
    handed(|| unsafe { gw2antialias::on_draw(ctx, indexed) });
}

/// A draw of the engine is done. DLAA or DLSS may have made its picture: the photo mode gets that one.
pub fn after_draw(ctx: Obj) {
    if gw2antialias::looks_at_draws() {
        handed(|| unsafe { gw2antialias::after_draw(ctx, |picture| photo::grab_view(ctx, picture)) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_s_own_options_leave_room_or_not() {
        let dlss = Antialias::Dlss(DlssMode::Balanced);
        for choice in [Antialias::Off, Antialias::Dlaa, dlss] {
            assert_eq!(allowed(choice, false, false), choice);
            assert_eq!(allowed(choice, true, false), Antialias::Off);
            assert_eq!(allowed(choice, true, true), Antialias::Off);
        }
        assert_eq!(allowed(Antialias::Dlaa, false, true), Antialias::Off);
        assert_eq!(allowed(dlss, false, true), dlss, "it chooses the size itself");
    }
}
