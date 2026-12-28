//! What the engine draws in a frame, as far as it has to be known: where the opaque pass, the linear depth pass and the effects pass are.
//! Only their shape counts (sizes, formats, order), never their number. Plain data, tested on any computer.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub const FMT_R32_FLOAT: u32 = 41;
pub const FMT_BGRA8: u32 = 87;

/// More than any frame has.
const MAX_PASSES: usize = 4096;

/// What a pass draws to. All zero: nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Target {
    pub w: u32,
    pub h: u32,
    pub fmt: u32,
}

/// The colour targets of a pass.
pub type Colours = [Target; 8];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Pass {
    colours: Colours,
    depth: Target,
    draws: u32,
}

/// Where a pass that starts now is in the 3D scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Other,
    /// The engine writes its linear depth: the first full-size `R32_FLOAT` pass after the opaque pass.
    LinearDepth,
    /// The effects pass, with the targets of the opaque pass: the engine draws the whole scene in it, light included.
    Effects,
}

/// Draws since the last binding (a counter of its own, so that a draw costs no lock).
static DRAWS: AtomicU32 = AtomicU32::new(0);

pub fn note_draw() {
    DRAWS.fetch_add(1, Relaxed);
}

#[derive(Default)]
pub struct Frame {
    passes: Vec<Pass>,
}

impl Frame {
    pub fn begin(&mut self) {
        DRAWS.store(0, Relaxed);
        self.passes.clear();
    }

    /// The engine binds targets. A binding nothing was drawn to is not a pass; the same binding again goes on with the pass.
    pub fn bind(&mut self, colours: Colours, depth: Target, screen: (u32, u32)) -> Stage {
        self.bind_after(DRAWS.swap(0, Relaxed), colours, depth, screen)
    }

    fn bind_after(&mut self, draws: u32, colours: Colours, depth: Target, screen: (u32, u32)) -> Stage {
        if let Some(last) = self.passes.last_mut() {
            last.draws = last.draws.saturating_add(draws);
            if (last.colours, last.depth) == (colours, depth) {
                return Stage::Other;
            }
            if last.draws == 0 {
                self.passes.pop();
            }
        }
        if self.passes.len() >= MAX_PASSES {
            return Stage::Other;
        }
        let now = Pass { colours, depth, draws: 0 };
        let stage = stage(&self.passes, &now, screen);
        self.passes.push(now);
        stage
    }
}

fn is(t: Target, fmt: u32, (w, h): (u32, u32)) -> bool {
    t == Target { w, h, fmt }
}

/// Colour and depth of the scene's size: the shape of the opaque pass, but also of the effects pass and the interface's.
fn scene_shape(p: &Pass, screen: (u32, u32)) -> bool {
    is(p.colours[0], FMT_BGRA8, screen) && (p.depth.w, p.depth.h) == screen
}

fn stage(before: &[Pass], now: &Pass, screen: (u32, u32)) -> Stage {
    let linear = |p: &Pass| is(p.colours[0], FMT_R32_FLOAT, screen);
    if !linear(now) && !scene_shape(now, screen) {
        return Stage::Other;
    }
    // The opaque pass is the last one of its shape before the linear depth. No minimum of draws: a camera that looks at the sky has few.
    let mut opaque: Option<&Pass> = None;
    let mut passes = before.iter();
    let linear_depth = passes.by_ref().find(|p| {
        if opaque.is_some() && linear(p) {
            return true;
        }
        if scene_shape(p, screen) && p.draws > 0 {
            opaque = Some(p);
        }
        false
    });
    let Some(opaque) = opaque else { return Stage::Other };
    let same = |p: &Pass| p.colours[0] == opaque.colours[0] && p.depth == opaque.depth;
    match linear_depth {
        None if linear(now) => Stage::LinearDepth,
        Some(_) if same(now) && !passes.any(|p| same(p) && p.draws > 0) => Stage::Effects,
        _ => Stage::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (2560, 1440);

    fn target(fmt: u32, (w, h): (u32, u32)) -> Target {
        Target { w, h, fmt }
    }

    fn one(t: Target) -> Colours {
        let mut c = Colours::default();
        c[0] = t;
        c
    }

    /// Binds and draws one pass after the other; returns the stage of each.
    fn play(passes: &[(Target, Target, u32)]) -> Vec<Stage> {
        let mut f = Frame::default();
        let mut drawn = 0;
        passes
            .iter()
            .map(|(colour, depth, draws)| {
                let s = f.bind_after(drawn, one(*colour), *depth, SCREEN);
                drawn = *draws;
                s
            })
            .collect()
    }

    fn scene() -> [(Target, Target, u32); 7] {
        let (colour, depth, none) = (target(FMT_BGRA8, SCREEN), target(45, SCREEN), Target::default());
        [
            (none, target(45, (2048, 2048)), 300), // shadows
            (colour, depth, 5),                    // opaque
            (target(FMT_R32_FLOAT, SCREEN), none, 1),
            (target(FMT_BGRA8, (1280, 720)), none, 1),
            (colour, depth, 900), // effects
            (target(10, (640, 360)), none, 4),
            (colour, depth, 80), // interface
        ]
    }

    #[test]
    fn the_stages_are_found_by_their_shape() {
        use Stage::*;
        assert_eq!(play(&scene()), [Other, Other, LinearDepth, Other, Effects, Other, Other]);
    }

    #[test]
    fn a_scene_of_another_size_or_without_an_opaque_pass_is_not_one() {
        assert!(play(&scene()[2..]).iter().all(|s| *s == Stage::Other), "a map or a loading screen");
        let small = scene().map(|(c, d, n)| (Target { w: c.w / 2, h: c.h / 2, ..c }, Target { w: d.w / 2, h: d.h / 2, ..d }, n));
        assert!(play(&small).iter().all(|s| *s == Stage::Other));
    }

    #[test]
    fn a_binding_without_draws_is_not_a_pass() {
        let mut s = scene().to_vec();
        s[1].2 = 0;
        assert_eq!(play(&s[..5]), [Stage::Other; 5]);
        let mut s = scene().to_vec();
        s.insert(4, (s[4].0, s[4].1, 0)); // bound for its clear, then again
        let got = play(&s);
        assert_eq!((got[4], got[5]), (Stage::Effects, Stage::Other), "the same binding goes on");
    }
}
