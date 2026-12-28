//! Tests of when the engine's finished picture is waited for, and of how it is known.

use super::*;

const SCREEN: (u32, u32) = (2560, 1440);
const STEP: Step = ((0.25, -0.25), false);

fn picture((width, height): (u32, u32), format: u32) -> Tex2dDesc {
    Tex2dDesc { width, height, format, samples: 1, ..Default::default() }
}

#[test]
fn the_picture_has_the_size_and_the_format_of_the_scene() {
    for scene in [(1706, 960), SCREEN] {
        let plain = Shape { scene, output: SCREEN, hdr: false, quality: 2 };
        let float = Shape { hdr: true, ..plain };
        assert!(is_picture_of(&picture(scene, FMT_BGRA8), plain) && is_picture_of(&picture(scene, FMT_BGRA8_TYPELESS), plain));
        assert!(is_picture_of(&picture(scene, 10), float));
        assert!(!is_picture_of(&picture(scene, 10), plain) && !is_picture_of(&picture(scene, FMT_BGRA8), float));
        assert!(!is_picture_of(&picture((640, 360), FMT_BGRA8), plain));
    }
}

/// One test, for the two flags are the process's.
#[test]
fn the_library_s_picture_is_made_at_the_draw_once_that_is_known_to_come() {
    let mut f = Finished::default();
    // Only looked for: a draw of something else, then the one.
    f.look(None);
    assert!(looks_at_draws() && !waits_for_picture() && !f.expected());
    assert!(!f.looked(false) && looks_at_draws());
    assert!(!f.looked(true) && !looks_at_draws(), "nothing to make");
    assert!(f.frame_over() && f.expected());

    // Waited for, and it comes.
    f.look(Some(STEP));
    assert!(looks_at_draws() && waits_for_picture());
    assert!(!f.looked(false) && waits_for_picture());
    assert!(f.looked(true) && !waits_for_picture() && !looks_at_draws());
    assert_eq!(f.step.take(), Some(STEP));
    assert!(f.frame_over() && f.expected());

    // Waited for, and the interface is not drawn: that is told, and it is not waited for again.
    f.look(Some(STEP));
    assert!(!f.frame_over() && !f.expected() && !waits_for_picture() && !looks_at_draws());

    // Not among the first draws: looked for no further.
    f.look(Some(STEP));
    assert!((0..MAX_LOOKS).all(|_| looks_at_draws() && !f.looked(false)));
    assert!(!looks_at_draws() && !waits_for_picture() && !f.frame_over());
}
