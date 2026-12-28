//! Tests of when DLSS runs and on what.

use super::*;

const SCREEN: (u32, u32) = (2560, 1440);

fn shape(scene: (u32, u32)) -> Shape {
    Dlss::shape(&picture(scene, FMT_BGRA8), SCREEN)
}

fn picture((width, height): (u32, u32), format: u32) -> Tex2dDesc {
    Tex2dDesc { width, height, format, samples: 1, ..Default::default() }
}

fn target((w, h): (u32, u32), fmt: u32) -> Target {
    Target { w, h, fmt }
}

#[test]
fn the_modes_have_nvidia_s_scales_and_survive_the_config() {
    assert_eq!(DlssMode::ALL.map(|m| (2560.0 * m.scale()) as u32), [1706, 1484, 1280]);
    for m in DlssMode::ALL {
        assert_eq!(DlssMode::parse(m.name()), Some(m));
        assert_eq!(DlssMode::nearest(m.scale()), m);
    }
    assert_eq!(DlssMode::parse(" Balanced "), Some(DlssMode::Balanced));
    assert_eq!(DlssMode::parse("ultra"), None);
    assert_eq!(DlssMode::nearest(0.7), DlssMode::Quality, "the game's own smaller size");
}

#[test]
fn a_smaller_scene_gets_more_positions_and_sharper_textures() {
    let got = [SCREEN, (1792, 1008), (1706, 960), (1484, 835), (1280, 720)].map(|s| phases(shape(s)));
    assert_eq!(got, [8, 16, 18, 24, 32]);
    assert_eq!(phases(Shape::default()), PHASES, "nothing went through yet");
    assert_eq!(bias_for(shape((1280, 720))), -2.0);
    assert!((bias_for(shape((1706, 960))) + 1.585).abs() < 0.002);
}

#[test]
fn a_scene_asks_for_nvidia_s_setting_of_its_size() {
    let got = [(1792, 1008), (1707, 960), (1485, 835), (1280, 720)].map(|s| shape(s).quality);
    assert_eq!(got, [2, 2, 1, 0]);
}

#[test]
fn reduced_is_smaller_with_the_same_aspect() {
    for size in [(1792, 1008), (1706, 960), (1484, 835), (1280, 720)] {
        assert!(is_reduced(size, SCREEN), "{size:?}");
    }
    for size in [SCREEN, (2560, 720), (1024, 1024), (3840, 2160), (0, 0), (1706, 940)] {
        assert!(!is_reduced(size, SCREEN), "{size:?}");
    }
}

#[test]
fn the_smaller_scene_is_found_in_the_frame_and_one_of_the_screen_s_size_is_left_alone() {
    use crate::frame::{Colours, FMT_R32_FLOAT, Frame, Stage};
    let small = (1706, 960);
    let stages = |scene: (u32, u32)| {
        let (mut d, mut f, mut size) = (Dlss::default(), Frame::default(), (0, 0));
        f.begin();
        let none = Target::default();
        // Shadows, a reflection, the opaque pass, the linear depth, the bloom of another frame's size, the effects pass.
        let passes = [(none, target((2048, 2048), 45)), (target((640, 360), FMT_BGRA8), target((640, 360), 45)), (target(scene, FMT_BGRA8), target(scene, 45)), (target(scene, FMT_R32_FLOAT), none), (target((426, 240), 10), none), (target(scene, FMT_BGRA8), target(scene, 45))];
        let got = passes.map(|(colour, depth)| {
            size = d.scene_size(colour, depth, SCREEN).unwrap_or(size);
            let mut colours = Colours::default();
            colours[0] = colour;
            let stage = f.bind(colours, depth, size);
            crate::frame::note_draw();
            stage
        });
        (got, size)
    };
    use Stage::*;
    assert_eq!(stages(small), ([Other, Other, Other, LinearDepth, Other, Effects], small));
    assert!(stages(SCREEN).0.iter().all(|s| *s == Other), "it is no scene for DLSS");
}

/// Frames until it gives up, or None within `n` frames of the kinds `scene` returns.
fn gives_up(p: &mut Patience, n: u32, scene: impl Fn(u32, bool) -> SceneSeen) -> Option<u32> {
    (0..n).find(|i| {
        let seen = scene(*i, p.resting);
        p.frame(false, seen)
    })
}

#[test]
fn a_smaller_scene_dlss_cannot_get_to_goes_back_and_then_ends_it() {
    let follows = |_, resting: bool| if resting { SceneSeen::Full } else { SceneSeen::Reduced };
    let mut p = Patience::default();
    for _ in 1..MISSED_FRAMES {
        assert!(!p.frame(false, SceneSeen::Reduced) && !p.resting);
    }
    assert!(!p.frame(false, SceneSeen::Reduced) && p.resting, "the player's size, but not the end of it");
    assert!(!p.frame(false, SceneSeen::Full) && !p.resting, "a whole frame: another try");
    assert_eq!(gives_up(&mut p, 2 * MISSED_FRAMES, follows), Some(MISSED_FRAMES - 1));
}

#[test]
fn frames_without_a_scene_or_with_a_picture_do_not_count() {
    let mut p = Patience::default();
    assert_eq!(gives_up(&mut p, 10 * MISSED_FRAMES, |_, _| SceneSeen::No), None, "a loading screen, the map");
    assert!(!p.resting);
    for _ in 0..3 {
        for _ in 0..MISSED_FRAMES {
            assert!(!p.frame(false, SceneSeen::Reduced), "never twice in a row without a picture in between");
        }
        assert!(p.resting);
        p.frame(false, SceneSeen::Full);
        p.frame(true, SceneSeen::Reduced);
        assert!(!p.resting && p.missed == 0 && p.rests == 0);
    }
}
