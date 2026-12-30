//! The choice between DLAA (`dlaa.rs`) and DLSS (`dlss.rs`). `scene.rs` follows the frame for both and asks here for the sizes; the picture is
//! left to the one that is on.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use crate::com::{Obj, Tex2dDesc};
use crate::dlaa::{self, Dlaa};
use crate::dlss::{self, Dlss, DlssMode};
use crate::finished::Finished;
use crate::frame::Target;
use crate::hooks::{self, Host};
use crate::ngx::{Ngx, Shape, Support};
use crate::output::Output;
use crate::scene::{self, Bound, Gpu, Step, with_state};
use crate::{float_scene, render_scale};

// ---- the choice ----

/// Which of the two is on.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Antialias {
    #[default]
    Off,
    Dlaa,
    Dlss(DlssMode),
}

impl Antialias {
    /// Every value, by its number in `Shared`.
    const ALL: [Antialias; 5] = [Antialias::Off, Antialias::Dlaa, Antialias::Dlss(DlssMode::Quality), Antialias::Dlss(DlssMode::Balanced), Antialias::Dlss(DlssMode::Performance)];

    /// Of the two switches. DLSS wins: its picture is smoothed too.
    pub fn of(dlaa: bool, dlss: bool, mode: DlssMode) -> Antialias {
        match (dlss, dlaa) {
            (true, _) => Antialias::Dlss(mode),
            (false, true) => Antialias::Dlaa,
            (false, false) => Antialias::Off,
        }
    }

    /// The mode, if it is DLSS.
    pub fn dlss(self) -> Option<DlssMode> {
        match self {
            Antialias::Dlss(m) => Some(m),
            _ => None,
        }
    }
}

/// An `Antialias` the threads share.
struct Shared(AtomicU8);

impl Shared {
    /// One that holds `Off`.
    const fn off() -> Self {
        Shared(AtomicU8::new(0))
    }

    /// The one it holds.
    fn get(&self) -> Antialias {
        Antialias::ALL[self.0.load(Relaxed) as usize]
    }

    /// Returns the one before.
    fn set(&self, a: Antialias) -> Antialias {
        let i = Antialias::ALL.iter().position(|x| *x == a).unwrap_or(0);
        Antialias::ALL[self.0.swap(i as u8, Relaxed) as usize]
    }
}

/// What the player asked for.
static WANTED: Shared = Shared::off();
/// The last of it `scene.rs` was told.
static TOLD: Shared = Shared::off();
/// What runs in this frame: asked for, supported, and nothing failed.
static RUNNING: Shared = Shared::off();
/// The panel wants to know whether this computer can run it.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Before anything else, once. `folder`: where the player's `nvngx_dlss.dll` is. Nothing starts until one of the two is on or the panel asks.
pub fn init(wanted: Antialias, folder: &Path, host: Host) {
    hooks::set_host(host);
    scene::init(folder); // now: the graphics card is asked about while the shaders are still being compiled
    set_wanted(wanted);
}

/// Takes the player's choice, from the next frame on. Choosing again gives it another try after a failure.
pub fn set_wanted(wanted: Antialias) {
    WANTED.set(wanted);
}

/// What runs in this frame.
pub fn running() -> Antialias {
    RUNNING.get()
}

/// Whether this computer can run it; None while that is being found out, which starts with the first question.
pub fn support() -> Option<Support> {
    ASKED.store(true, Relaxed);
    scene::support()
}

/// The sizes it is working with; None: it is not working (off, no 3D scene yet, or it failed).
pub fn working() -> Option<Shape> {
    with_state(|s| s.track.ready.then_some(s.antialias.shape)).flatten()
}

/// One line for the debug report.
pub fn status_text() -> String {
    if WANTED.get() == Antialias::Off {
        return "off".to_string();
    }
    if scene::failed() {
        return "failed (see log), off".to_string();
    }
    match scene::support() {
        Some(Support::Yes) => {}
        Some(why) => return format!("not supported here ({why:?}), off"),
        None => return "finding out whether this computer supports it".to_string(),
    }
    let Some(Shape { scene: (w, h), output: (ow, oh), .. }) = working() else { return "waiting for a scene frame".to_string() };
    let (moving, own) = with_state(|s| s.gpu.as_ref().map(|g| g.objects.counts)).flatten().unwrap_or_default();
    format!("{:?}, {w}x{h} to {ow}x{oh}, {own} of {moving} moving draws with their own vectors", running())
}

// ---- the frame ----

/// What is kept from call to call, besides what `scene.rs` keeps.
#[derive(Default)]
pub struct Run {
    /// What runs in this frame.
    pub now: Antialias,
    /// Of the picture the game shows.
    screen: (u32, u32),
    /// Of the last picture.
    pub shape: Shape,
    /// Of whichever runs.
    pub output: Output,
    /// The picture the engine finishes later.
    pub finished: Finished,
    pub dlaa: Dlaa,
    pub dlss: Dlss,
}

impl Run {
    /// The size of the scene to look for, now that `colour` and `depth` are bound; `so_far`: what it was taken for.
    pub fn scene_size(&mut self, colour: Target, depth: Target, so_far: (u32, u32)) -> (u32, u32) {
        match self.now {
            Antialias::Dlss(_) => self.dlss.scene_size(colour, depth, self.screen).unwrap_or(so_far),
            _ => so_far,
        }
    }

    /// What NVIDIA's library has to work on, for this frame's scene.
    pub fn shape(&mut self, scene: &Tex2dDesc) -> Shape {
        self.shape = match self.now {
            Antialias::Dlss(_) => Dlss::shape(scene, self.screen),
            _ => dlaa::shape(scene),
        };
        self.shape
    }

    /// The vectors are there: makes the picture. False: that has to wait until the engine has finished it.
    ///
    /// # Safety
    /// As in `Ngx::evaluate`; the caller holds a `StateGuard`.
    pub unsafe fn finish(&mut self, ctx: Obj, g: &Gpu, ngx: &mut Ngx, scene: &Bound, step: Step) -> Result<bool, String> {
        match self.now {
            Antialias::Dlss(_) => {
                self.finished.look(Some(step));
                Ok(false)
            }
            _ => {
                let later = self.shape.hdr && self.finished.expected();
                let step = self.dlaa.step(step, later);
                if self.shape.hdr {
                    self.finished.look(later.then_some(step));
                }
                if later {
                    return Ok(false);
                }
                unsafe { self.output.make(ctx, g, ngx, self.shape, scene, step) }.map(|()| true)
            }
        }
    }
}

/// Once, when somebody wants it or asks: compiles the shaders on a thread of its own. False: nobody has yet.
fn start(wanted: Antialias) -> bool {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.load(Relaxed) {
        return true;
    }
    if wanted == Antialias::Off && !ASKED.load(Relaxed) {
        return false;
    }
    STARTED.store(true, Relaxed);
    let _ = std::thread::Builder::new().name("gw2g-antialias".into()).spawn(|| {
        float_scene::compile();
        scene::compile();
    });
    true
}

/// The game shows a frame, so a new one starts. `full_scene`: the last one had a whole scene of the screen's size, from the opaque pass to
/// the interface.
///
/// # Safety
/// `ctx`: the game's live immediate context, or null when the last frame drew nothing.
pub unsafe fn frame_begin(ctx: Obj, screen: (u32, u32), full_scene: bool) {
    let wanted = WANTED.get();
    if !start(wanted) {
        return;
    }
    // `scene.rs` starts with nothing chosen, and forgets a failure when it is told again.
    if scene::started() && TOLD.set(wanted) != wanted {
        scene::choose(wanted != Antialias::Off);
    }
    let chosen = |a| if scene::chosen() { a } else { Antialias::Off };
    let now = chosen(wanted);
    let resting = with_state(|s| {
        s.finished_frame_over();
        s.dlss_frame_over(now, full_scene)
    })
    .unwrap_or(false);
    let now = chosen(now); // DLSS may just have given up
    RUNNING.set(now);
    // Whatever became of DLSS, the player's own size comes back.
    render_scale::want(now.dlss().filter(|_| !resting).map(DlssMode::scale));
    if ctx.is_null() {
        return;
    }
    let dlss = now.dlss().is_some();
    // DLSS follows a smaller scene, of a size it learns from the frame.
    unsafe { scene::frame_begin(ctx, if dlss { (0, 0) } else { screen }) };
    with_state(|s| {
        s.antialias.now = now;
        s.antialias.screen = screen;
        s.track.phases = if dlss { dlss::phases(s.antialias.shape) } else { 0 };
        if !scene::holds() {
            s.antialias.output = Output::default();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_of_the_two_runs_and_the_threads_read_what_was_set() {
        let mode = DlssMode::Balanced;
        assert_eq!(Antialias::of(false, false, mode), Antialias::Off);
        assert_eq!(Antialias::of(true, false, mode), Antialias::Dlaa);
        assert_eq!(Antialias::of(false, true, mode), Antialias::Dlss(mode));
        assert_eq!(Antialias::of(true, true, mode), Antialias::Dlss(mode));
        let shared = Shared::off();
        let mut before = Antialias::Off;
        for a in Antialias::ALL {
            assert_eq!(shared.set(a), before);
            assert_eq!(shared.get(), a);
            before = a;
        }
    }

    #[test]
    fn the_folder_is_known_before_anything_starts() {
        let folder = std::env::temp_dir().join("gw2e_antialias_folder");
        init(Antialias::Off, &folder, Host { log: |_| {}, complete: || false, quiet: || Box::new(()) });
        assert_eq!(scene::folder(), folder);
        assert!(!scene::started());
    }

    #[test]
    fn each_of_the_two_asks_for_its_own_sizes() {
        let scene = |width, height| Tex2dDesc { width, height, format: 87, ..Default::default() };
        let mut run = Run { now: Antialias::Dlaa, screen: (2560, 1440), ..Run::default() };
        let got = run.shape(&scene(2560, 1440));
        assert_eq!((got.scene, got.output), ((2560, 1440), (2560, 1440)));
        run.now = Antialias::Dlss(DlssMode::Performance);
        let got = run.shape(&scene(1280, 720));
        assert_eq!((got.scene, got.output), ((1280, 720), (2560, 1440)));
    }
}
