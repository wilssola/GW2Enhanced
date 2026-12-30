//! DLSS: the engine draws the scene smaller than the screen (`render_scale.rs`), and NVIDIA's library makes the screen's picture of it.
//!
//! The engine finishes the picture small (bloom, tone), enlarges it with one draw at the start of the interface's pass, and draws the
//! interface over it. DLSS takes the finished small picture and puts its own over the enlarged one (`finished.rs`).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::antialias::Antialias;
use crate::com::Tex2dDesc;
use crate::float_scene::is_float;
use crate::frame::{FMT_BGRA8, Target};
use crate::ngx::Shape;
use crate::render_scale;
use crate::scene::{BLIND_FRAMES, PHASES, State, fail};

/// Frames without DLSS after which the world's textures go back to the engine's own sharpness.
const IDLE_FRAMES: u32 = 60;
/// Frames with a smaller scene that DLSS did not get to, after which the player's size comes back (`Patience`). More than it takes to
/// learn the camera matrix.
const MISSED_FRAMES: u32 = 2 * BLIND_FRAMES;
/// Times that may happen, with nothing in between that worked, before DLSS goes off.
const MAX_RESTS: u32 = 2;

// ---- the modes ----

/// How much smaller than the picture the scene is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum DlssMode {
    #[default]
    Quality,
    Balanced,
    Performance,
}

impl DlssMode {
    /// In the order of the panel.
    pub const ALL: [DlssMode; 3] = [DlssMode::Quality, DlssMode::Balanced, DlssMode::Performance];

    /// Width of the scene over the width of the picture, NVIDIA's for this mode.
    pub fn scale(self) -> f32 {
        match self {
            DlssMode::Quality => 1.0 / 1.5,
            DlssMode::Balanced => 0.58,
            DlssMode::Performance => 0.5,
        }
    }

    /// NVSDK_NGX_PerfQuality_Value.
    fn quality(self) -> i32 {
        match self {
            DlssMode::Quality => 2,
            DlssMode::Balanced => 1,
            DlssMode::Performance => 0,
        }
    }

    /// Its name in `config.ini`.
    pub fn name(self) -> &'static str {
        match self {
            DlssMode::Quality => "quality",
            DlssMode::Balanced => "balanced",
            DlssMode::Performance => "performance",
        }
    }

    /// The mode of a name in `config.ini`.
    pub fn parse(s: &str) -> Option<DlssMode> {
        Self::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(s.trim()))
    }

    /// The mode whose scale is closest: NVIDIA's settings for a scene of a size the game chose.
    fn nearest(scale: f32) -> DlssMode {
        let off = |m: &DlssMode| (m.scale() - scale).abs();
        Self::ALL.into_iter().min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or_default()
    }
}

// ---- plain decisions ----

/// Movements of the scene before they repeat, for this shape: every pixel of the output is met as often as at native resolution.
pub fn phases(shape: Shape) -> u32 {
    let ratio = shape.output.0 as f32 / shape.scene.0.max(1) as f32;
    (PHASES as f32 * ratio * ratio).round().max(PHASES as f32) as u32
}

/// What to add to the mip level of the world's textures, as NVIDIA advises: the scene's pixels are larger than the picture's, and DLSS
/// gathers more detail over the frames than one of them shows.
fn bias_for(shape: Shape) -> f32 {
    (shape.scene.0.max(1) as f32 / shape.output.0.max(1) as f32).log2() - 1.0
}

/// Smaller than the screen, with its aspect (each side is cut to a whole number, so it is off by up to a pixel).
fn is_reduced(size: (u32, u32), screen: (u32, u32)) -> bool {
    let (w, h, sw, sh) = (size.0 as u64, size.1 as u64, screen.0 as u64, screen.1 as u64);
    w > 0 && h > 0 && w < sw && h < sh && (w * sh).abs_diff(h * sw) <= sw.max(sh)
}

/// What a whole frame showed of the 3D scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SceneSeen {
    /// None was drawn, or none this knows.
    No,
    /// One smaller than the screen.
    Reduced,
    /// One of the screen's size, whole.
    Full,
}

/// Whether the scene may be drawn smaller. Without DLSS a smaller scene is only a worse picture, so it does not last: the player's
/// size comes back, until a whole frame of that size is known again (the map, a hidden interface or a loading screen may be all there
/// was). A game whose frames look right and that DLSS still cannot work with ends it.
#[derive(Default)]
struct Patience {
    missed: u32,
    rests: u32,
    resting: bool,
}

impl Patience {
    /// A frame is over; `resolved`: DLSS made its picture. True: it is time to give up.
    fn frame(&mut self, resolved: bool, scene: SceneSeen) -> bool {
        match (self.resting, scene) {
            _ if resolved => *self = Patience::default(),
            (false, SceneSeen::Reduced) => {
                self.missed += 1;
                if self.missed == MISSED_FRAMES {
                    *self = Patience { missed: 0, rests: self.rests + 1, resting: true };
                    return self.rests == MAX_RESTS;
                }
            }
            (true, SceneSeen::Full) => self.resting = false,
            _ => {}
        }
        false
    }
}

// ---- the frame ----

/// `mip_bias`, as bits.
static MIP_BIAS: AtomicU32 = AtomicU32::new(0);

/// What DLSS keeps from call to call.
#[derive(Default)]
pub struct Dlss {
    /// Whether the scene may stay smaller.
    patience: Patience,
    /// This frame has a smaller scene.
    reduced: bool,
    /// Frames in a row without a picture.
    idle: u32,
}

impl Dlss {
    /// What it asks NVIDIA's library for, to make a picture of `output` from `scene`.
    pub fn shape(scene: &Tex2dDesc, output: (u32, u32)) -> Shape {
        let mode = DlssMode::nearest(scene.width as f32 / output.0.max(1) as f32);
        Shape { scene: (scene.width, scene.height), output, hdr: is_float(scene), quality: mode.quality() }
    }

    /// The size of the smaller scene, if the targets that are being bound may be its.
    pub fn scene_size(&mut self, colour: Target, depth: Target, screen: (u32, u32)) -> Option<(u32, u32)> {
        let size = (colour.w, colour.h);
        if !is_reduced(size, screen) {
            return None;
        }
        self.reduced |= colour.fmt == FMT_BGRA8 && (depth.w, depth.h) == size;
        Some(size)
    }
}

impl State {
    /// A frame is over; `now`: what runs in the next one. True: the scene has the player's size for now.
    pub fn dlss_frame_over(&mut self, now: Antialias, full_scene: bool) -> bool {
        let (resolved, shape, changed) = (self.resolved, self.antialias.shape, self.antialias.now != now);
        let d = &mut self.antialias.dlss;
        let reduced = std::mem::take(&mut d.reduced);
        if now.dlss().is_none() || changed {
            d.patience = Patience::default();
        }
        if now.dlss().is_none() {
            MIP_BIAS.store(0, Relaxed);
            return false;
        }
        render_scale::prepare();
        d.idle = if resolved { 0 } else { d.idle.saturating_add(1) };
        if resolved && !changed {
            MIP_BIAS.store(bias_for(shape).to_bits(), Relaxed);
        } else if d.idle == IDLE_FRAMES {
            MIP_BIAS.store(0, Relaxed); // the scene may be at full size again
        }
        if changed {
            return false;
        }
        let was = d.patience.resting;
        // A whole scene comes first: such a frame may draw something smaller too, like a reflection.
        let seen = if full_scene { SceneSeen::Full } else if reduced { SceneSeen::Reduced } else { SceneSeen::No };
        let over = d.patience.frame(resolved, seen);
        let resting = d.patience.resting;
        if over {
            fail("the scene is drawn smaller, but DLSS cannot get to its picture");
        } else if resting && !was {
            self.tell("the scene has the player's size again, until a frame is recognised");
        }
        resting
    }
}

// ---- for the hooks ----

/// What to add to the mip level of the world's textures: not 0 while DLSS makes the picture.
pub fn mip_bias() -> f32 {
    f32::from_bits(MIP_BIAS.load(Relaxed))
}

#[cfg(test)]
#[path = "dlss_tests.rs"]
mod tests;
