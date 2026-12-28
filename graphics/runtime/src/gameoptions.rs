//! The player's choices in the game's own graphics options that DLAA and DLSS depend on: Antialiasing and Render Sampling
//! (`docs/dlaa-dlss.md`).
//!
//! They are read off the frames, for the options themselves are out of reach. A frame that shows no 3D scene (loading screens, the map)
//! says nothing, and what was known stays. After a patch of the game that changes what is looked for here, an option may go unnoticed;
//! none is ever taken for set when it is not.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use crate::classify::{scene_size, stages_through_combine};
use crate::log;
use crate::passes::Pass;

/// The engine's FXAA. It is one more draw between the combine and the copy before the UI, on targets that look the same.
const FXAA_HASH: u32 = 0x8857_d659;
/// Frames in a row that must show another choice before it counts.
const SETTLED: u32 = 30;

/// What the frames show of one option.
struct Shown {
    now: bool,
    /// Frames in a row that show the other.
    other: u32,
}

impl Shown {
    const fn new() -> Self {
        Shown { now: false, other: 0 }
    }

    /// `seen`: in the frame that is over; None: it does not tell.
    fn frame(&mut self, seen: Option<bool>) {
        match seen {
            Some(s) if s != self.now => self.other += 1,
            Some(_) => self.other = 0,
            None => {}
        }
        if self.other >= SETTLED {
            *self = Shown { now: !self.now, other: 0 };
        }
    }
}

/// The two options.
struct Options {
    /// Antialiasing is not None.
    antialiasing: Shown,
    /// Render Sampling is not Native.
    sampling: Shown,
}

/// As far as is known.
static OPTIONS: Mutex<Options> = Mutex::new(Options { antialiasing: Shown::new(), sampling: Shown::new() });
/// `Options::antialiasing`, for the panel.
static ANTIALIASING: AtomicBool = AtomicBool::new(false);
/// `Options::sampling`.
static SAMPLING: AtomicBool = AtomicBool::new(false);
/// A frame with a 3D scene was seen.
static SCENE_SEEN: AtomicBool = AtomicBool::new(false);
/// The engine's FXAA shader, once it was made. Only compared.
static FXAA: AtomicUsize = AtomicUsize::new(0);
/// It was bound in this frame.
static FXAA_BOUND: AtomicBool = AtomicBool::new(false);

/// What a frame shows of (Antialiasing: not None, Render Sampling: not Native); None: it does not tell.
fn read(frame: &[Pass], screen: (u32, u32), fxaa: bool) -> (Option<bool>, Option<bool>) {
    let Some(scene) = scene_size(frame, screen) else { return (None, None) };
    // SMAA has passes of its own between the combine and the copy, which are one segment without them.
    let antialiasing = stages_through_combine(frame, scene).ok().map(|s| fxaa || frame[s.combine].draws == 1);
    (antialiasing, Some(scene != screen))
}

/// The engine made a pixel shader.
pub fn note_pixel_shader(shader: usize, hash: u32) {
    if hash == FXAA_HASH {
        FXAA.store(shader, Relaxed);
    }
}

/// The engine binds a pixel shader.
pub fn on_ps_set(shader: usize) {
    if shader != 0 && shader == FXAA.load(Relaxed) {
        FXAA_BOUND.store(true, Relaxed);
    }
}

/// A frame is over. `resized`: the size of its scene is DLSS's choice, not the player's.
pub fn frame_end(frame: &[Pass], screen: (u32, u32), resized: bool) {
    let (antialiasing, sampling) = read(frame, screen, FXAA_BOUND.swap(false, Relaxed));
    if sampling.is_none() {
        return;
    }
    SCENE_SEEN.store(true, Relaxed);
    let mut o = OPTIONS.lock().unwrap_or_else(|e| e.into_inner());
    o.antialiasing.frame(antialiasing);
    o.sampling.frame(sampling.filter(|_| !resized));
    let now = (o.antialiasing.now, o.sampling.now);
    if (ANTIALIASING.swap(now.0, Relaxed), SAMPLING.swap(now.1, Relaxed)) != now {
        let name = |other: bool, needed: &'static str| if other { "other" } else { needed };
        log!("game options: Antialiasing {}, Render Sampling {}", name(now.0, "None"), name(now.1, "Native"));
    }
}

/// The game's Antialiasing is not None.
pub fn antialiasing() -> bool {
    ANTIALIASING.load(Relaxed)
}

/// The game's Render Sampling is not Native.
pub fn sampling() -> bool {
    SAMPLING.load(Relaxed)
}

/// The game has shown a 3D scene.
pub fn scene_seen() -> bool {
    SCENE_SEEN.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_fixture::{FRAME_PASSES, FRAME_WITHOUT_ANTIALIASING};
    use crate::passes::parse_frame_log;

    const SCREEN: (u32, u32) = (2560, 1440);

    /// The frame without antialiasing, with a scene of another size: all of it up to the UI pass.
    fn sampled(scene: (u32, u32)) -> Vec<Pass> {
        let mut f = parse_frame_log(FRAME_WITHOUT_ANTIALIASING);
        let quarter = |s: (u32, u32)| (s.0 / 4, s.1 / 4);
        for t in f[1..20].iter_mut().flat_map(|p| p.rt.iter_mut().chain(p.depth.as_mut())) {
            let size = (t.w, t.h);
            (t.w, t.h) = if size == SCREEN { scene } else if size == quarter(SCREEN) { quarter(scene) } else { size };
        }
        f
    }

    #[test]
    fn the_frames_tell_the_options() {
        assert_eq!(read(&parse_frame_log(FRAME_WITHOUT_ANTIALIASING), SCREEN, false), (Some(false), Some(false)));
        assert_eq!(read(&parse_frame_log(FRAME_PASSES), (3440, 1440), false), (Some(true), Some(false)), "SMAA");
        let mut fxaa = parse_frame_log(FRAME_WITHOUT_ANTIALIASING);
        fxaa[19].draws = 3;
        assert_eq!(read(&fxaa, SCREEN, true), (Some(true), Some(false)));
        assert_eq!(read(&fxaa, SCREEN, false).0, Some(false), "one more draw alone may be anything");
        for scene in [(1792, 1008), (3840, 2160)] {
            assert_eq!(read(&sampled(scene), SCREEN, false), (Some(false), Some(true)), "{scene:?}");
        }
        assert_eq!(read(&parse_frame_log(FRAME_WITHOUT_ANTIALIASING)[..4], SCREEN, false), (None, None), "no scene");
    }

    #[test]
    fn a_choice_counts_once_it_stays_and_frames_that_do_not_tell_change_nothing() {
        let mut s = Shown::new();
        (1..SETTLED).for_each(|_| s.frame(Some(true)));
        s.frame(None);
        assert!(!s.now);
        s.frame(Some(true));
        assert!(s.now);
        (0..1000).for_each(|_| s.frame(None));
        assert!(s.now, "the map, a loading screen");
        (1..SETTLED).for_each(|_| s.frame(Some(false)));
        s.frame(Some(true));
        (1..SETTLED).for_each(|_| s.frame(Some(false)));
        assert!(s.now, "never for long enough");
        s.frame(Some(false));
        assert!(!s.now);
    }
}
