//! How large the engine draws the 3D scene, for the DLSS modes (`dlss.rs`, `docs/dlaa-dlss.md`).
//!
//! The engine has the setting already (Render Sampling), but only with the values 0.7, 1 and 1.5. All its targets come from one
//! structure. The option goes through a function that stores the new scale there, once, before anything of a frame is drawn; the engine
//! makes its targets again when the frame's scene starts. This does the same: the function the game's main loop calls for each frame is
//! intercepted, and before it runs, the scale DLSS wants is set through the engine's own function. In the middle of a frame it must not
//! change: the engine would make the targets again while the frame still uses the old ones. The interface keeps the window's size. The
//! option itself, and the game's files, stay as they are.
//!
//! Nothing is intercepted until DLSS is on for the first time. Without these functions (a new build of the game) DLSS works with
//! the size the game offers.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};

use gw2enhanced_core::registry::{self, State};
use gw2enhanced_core::{Entry, Module, Risk, Site, Strategy, resolve};
use retour::GenericDetour;

use crate::log;

/// What the game's main loop calls for each frame, before and around everything that is drawn (`frame(loop state)`).
const FRAME: Site = Site::new(
    "frame",
    &[Strategy::Sig("40 53 48 83 EC 40 8B 41 08 48 8B D9 0F 29 7C 24 20 0F 57 FF A8 01 0F 84")],
    Entry::FunctionStart,
    Risk::High,
);
/// What the option calls (`option(scale, aspect)`): it puts the address of the engine's structure first and goes on in `SET`.
const OPTION: Site = Site::new("render sampling", &[Strategy::Sig("0F 28 D1 48 8D 0D ?? ?? ?? ?? 0F 28 C8 45 33 C9 E9")], Entry::FunctionStart, Risk::High);
/// The engine's own change of the scale (`set(targets, scale, aspect, width limits)`). It stores the scale as it is given: the limits
/// only bear on the size the engine works out from it, so what is read back is what was set (the `Keeper` compares them).
const SET: Site = Site::new(
    "scene scale",
    &[Strategy::Sig("40 53 48 83 EC 30 F3 0F 10 41 1C 48 8D 05 ?? ?? ?? ?? 4D 85 C9 48 8B D9")],
    Entry::FunctionStart,
    Risk::High,
);
/// Length of `OPTION`.
const OPTION_BYTES: usize = 21;

// Where the engine's structure has what this needs, in bytes from its start.
/// Aspect of the picture, `f32`.
const ASPECT: usize = 0x18;
/// The scale of the scene, `f32`.
const SCALE: usize = 0x1c;
/// Width and height of the window, two `u32`.
const WINDOW: usize = 0xe0;
/// Smallest and largest width of the scene, two `f32`.
const LIMITS: usize = 0x110;

/// Frames another scale must last before it counts as the player's choice (the game's own screenshots change it for a moment).
const SETTLED: u32 = 30;

/// `FRAME`.
type FrameFn = unsafe extern "system" fn(*mut u8) -> usize;
/// `SET`.
type SetFn = unsafe extern "system" fn(*mut u8, f32, f32, *const [f32; 2]);

/// Decides, frame by frame, which scale to set, and remembers the player's to give it back.
struct Keeper {
    /// (the player's, ours) while ours is in place.
    held: Option<(f32, f32)>,
    /// Frames in a row with a scale that is neither.
    other: u32,
}

impl Keeper {
    /// Nothing of ours is in place.
    const fn new() -> Self {
        Keeper { held: None, other: 0 }
    }

    /// `now`: the engine's scale; `want`: ours, None to leave the player's. Returns the scale to set.
    fn step(&mut self, now: f32, want: Option<f32>) -> Option<f32> {
        let Some((player, ours)) = self.held else {
            let want = want.filter(|w| *w != now)?;
            self.held = Some((now, want));
            return Some(want);
        };
        if now == ours {
            self.other = 0;
            return match want {
                Some(w) if w == ours => None,
                Some(w) => {
                    self.held = Some((player, w));
                    Some(w)
                }
                None => {
                    self.held = None;
                    Some(player)
                }
            };
        }
        self.other += 1;
        // Also with DLSS going off: a change for a moment ends with the game putting ours back, and then the player's is still owed.
        if now == player && want.is_none() || self.other >= SETTLED {
            *self = Keeper::new(); // the player's own, from here on
        }
        None
    }

    /// `step` on what the engine's structure holds. `Err`: it is not the structure this knows, and nothing of it was changed.
    fn turn(&mut self, now: &Fields, want: Option<f32>) -> Result<Option<f32>, &'static str> {
        if !now.plausible() {
            // With ours in place it was the right structure: only this frame is left out, for the player's scale must come back.
            return if self.held.is_some() { Ok(None) } else { Err("the engine's targets are not where they should be") };
        }
        if now.window.contains(&0) {
            return Ok(None); // no window yet, or minimised
        }
        Ok(self.step(now.scale, want))
    }
}

/// The wanted scale as bits; 0: the player's.
static WANT: AtomicU32 = AtomicU32::new(0);
/// The scale the engine has while one is wanted, as bits; 0: the player's.
static CURRENT: AtomicU32 = AtomicU32::new(0);
/// Of the one structure the game has.
static KEEPER: Mutex<Keeper> = Mutex::new(Keeper::new());
/// The interception of `FRAME`, for the life of the program.
static HOOK: OnceLock<GenericDetour<FrameFn>> = OnceLock::new();
/// Known once `install` has found it.
static ENGINE: OnceLock<Engine> = OnceLock::new();
/// This build of the game has no place for it: only the player can choose the size.
static MISSING: AtomicBool = AtomicBool::new(false);

/// The scale of the scene from the next frame on; None: the player's.
pub fn want(scale: Option<f32>) {
    WANT.store(scale.map_or(0, f32::to_bits), Relaxed);
}

/// The size the engine draws the scene in, on a screen of `screen`: another one while a scale is wanted.
pub fn scene_size(screen: (u32, u32)) -> (u32, u32) {
    match CURRENT.load(Relaxed) {
        0 => screen,
        bits => scaled(screen, f32::from_bits(bits)),
    }
}

/// As the engine does it: each side is cut to a whole number.
fn scaled((w, h): (u32, u32), scale: f32) -> (u32, u32) {
    ((w as f32 * scale) as u32, (h as f32 * scale) as u32)
}

/// Whether the scale cannot be chosen in this version of the game (known once `prepare` has run).
pub fn missing() -> bool {
    MISSING.load(Relaxed)
}

/// The scale stays the player's from here on; the log and the Health tab say why.
fn give_up(why: &str) {
    CURRENT.store(0, Relaxed);
    if !MISSING.swap(true, Relaxed) {
        log!("dlss: the size of the scene cannot be chosen: {why}");
        registry::report("graphics", SET.name, State::Off(why.to_string()));
    }
}

/// Finds the functions and intercepts the frame's, once a session. It searches the whole game's code, on a thread of its own.
pub fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("gw2g-dlss-scale".into()).spawn(|| {
            if let Err(e) = install() {
                give_up(&e);
            }
        });
    });
}

/// Where the engine keeps the size of the scene, and its function that changes it.
struct Engine {
    targets: usize,
    set: SetFn,
}

/// The two addresses in the code of `OPTION`, which starts at `rva`: the engine's structure and the function it goes on in.
fn option_points_to(code: &[u8], rva: u32) -> Option<(u32, u32)> {
    let relative = |at: usize| Some(i32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?));
    let after = |at: usize| Some(rva.wrapping_add(at as u32 + 4).wrapping_add_signed(relative(at)?));
    Some((after(6)?, after(OPTION_BYTES - 4)?))
}

/// Finds the functions in the game's code and intercepts `FRAME`; the error is for the log.
fn install() -> Result<(), String> {
    let (base, module) = Module::current().ok_or("the game's code cannot be read")?;
    let find = |site: &Site| registry::report_resolved("graphics", site, &resolve(&module, site)).ok_or(format!("{} not found", site.name));
    let (frame, option, set) = (find(&FRAME)?, find(&OPTION)?, find(&SET)?);
    let (targets, goes_on) = module.code_at(option, OPTION_BYTES).and_then(|c| option_points_to(c, option)).ok_or("the option cannot be read")?;
    if goes_on != set {
        return Err("the option does not lead to the scale".to_string());
    }
    // SAFETY: the signatures say what these functions are, and the option hands this very structure to `set`.
    unsafe {
        ENGINE.get_or_init(|| Engine { targets: base + targets as usize, set: std::mem::transmute::<usize, SetFn>(base + set as usize) });
        let target: FrameFn = std::mem::transmute(base + frame as usize);
        let hook = GenericDetour::new(target, on_frame as FrameFn).map_err(|e| e.to_string())?;
        HOOK.get_or_init(|| hook).enable().map_err(|e| e.to_string())?;
    }
    log!("dlss: the size of the scene is set at rva {set:#x}, before the frame at {frame:#x}; it is kept at {targets:#x}");
    Ok(())
}

/// The fields of the engine's structure this needs.
#[derive(Clone, Copy, Debug)]
struct Fields {
    aspect: f32,
    scale: f32,
    window: [u32; 2],
    limits: [f32; 2],
}

impl Fields {
    /// Reads them from the engine's structure.
    unsafe fn read(targets: *const u8) -> Fields {
        unsafe {
            Fields {
                aspect: targets.add(ASPECT).cast::<f32>().read(),
                scale: targets.add(SCALE).cast::<f32>().read(),
                window: targets.add(WINDOW).cast::<[u32; 2]>().read(),
                limits: targets.add(LIMITS).cast::<[f32; 2]>().read(),
            }
        }
    }

    /// They hold what they should: a build of the game that moved them is left alone.
    fn plausible(&self) -> bool {
        (0.25..=4.0).contains(&self.scale) && (0.0..=10.0).contains(&self.aspect) && self.window.iter().all(|v| *v <= 16384) && 0.0 <= self.limits[0] && self.limits[0] < self.limits[1] && self.limits[1] <= 65536.0
    }
}

/// What the game calls instead of `FRAME`: sets the scale, then goes on with it.
unsafe extern "system" fn on_frame(state: *mut u8) -> usize {
    let _ = std::panic::catch_unwind(|| unsafe { update() });
    match HOOK.get() {
        Some(h) => unsafe { h.call(state) },
        None => 0, // cannot happen: the hook is stored before it is enabled
    }
}

/// On the game's main thread, between two frames.
unsafe fn update() {
    if missing() {
        return;
    }
    let (Ok(mut keeper), Some(engine)) = (KEEPER.try_lock(), ENGINE.get()) else { return };
    let bits = WANT.load(Relaxed);
    if bits == 0 && keeper.held.is_none() {
        return;
    }
    let targets = engine.targets as *mut u8;
    let now = unsafe { Fields::read(targets) };
    match keeper.turn(&now, (bits != 0).then(|| f32::from_bits(bits))) {
        Ok(change) => {
            // Known before the engine makes its targets again.
            CURRENT.store(if bits == 0 { 0 } else { change.unwrap_or(now.scale).to_bits() }, Relaxed);
            let Some(scale) = change else { return };
            unsafe { (engine.set)(targets, scale, now.aspect, &now.limits) };
            log!("dlss: scene scale {:.3} -> {scale:.3}", now.scale);
        }
        Err(why) => give_up(why),
    }
}

#[cfg(test)]
#[path = "render_scale_tests.rs"]
mod tests;
