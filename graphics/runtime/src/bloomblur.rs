//! Keeps the size of the engine's bloom on the screen while DLSS has the scene drawn smaller.
//!
//! The engine blurs its bloom (`ps#b73c3be3`) by a number of texels, so a smaller scene gets a wider and stronger glow.
//! A substitute of that shader shortens the blur by as much as the scene is smaller. It is installed only while the scene is
//! smaller, and it also runs with the effects of the mod off: the glow it corrects is the engine's own.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::classify::Sizes;
use crate::shaders::{install_substitute, remove_substitute};

/// `ps#b73c3be3`, the bloom blur.
pub const BLUR_HASH: u32 = 0xb73c3be3;
const BLUR_HLSL: &str = include_str!("../shaders/bloom_blur.hlsl");
const BLUR_ENTRY: &str = "bloom_blur";

const FULL: f32 = 1.0;
/// Scene size / screen size the installed substitute is made for (f32 bits); `FULL`: none is installed.
static SCALE: AtomicU32 = AtomicU32::new(FULL.to_bits());

fn scale_of(sizes: Sizes) -> f32 {
    if sizes.scene == sizes.screen || sizes.screen.1 == 0 { FULL } else { sizes.scene.1 as f32 / sizes.screen.1 as f32 }
}

fn source(scale: f32) -> String {
    format!("#define SCALE {scale:?}\n{BLUR_HLSL}")
}

/// Frame boundary: installs or removes the substitute when the size of the scene changed.
pub fn frame_begin(sizes: Sizes) {
    let scale = scale_of(sizes);
    if SCALE.swap(scale.to_bits(), Relaxed) == scale.to_bits() {
        return;
    }
    if scale == FULL {
        remove_substitute(BLUR_HASH);
    } else {
        install_substitute(BLUR_HASH, &source(scale), BLUR_ENTRY);
    }
}

/// The substitute is installed.
pub fn active() -> bool {
    f32::from_bits(SCALE.load(Relaxed)) != FULL
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_scale_is_the_share_of_the_screen_the_scene_has() {
        let screen = (2560, 1440);
        assert_eq!(scale_of(Sizes::from(screen)), FULL);
        assert_eq!(scale_of(Sizes { scene: (1280, 720), screen }), 0.5);
        assert_eq!(scale_of(Sizes { scene: (0, 0), screen: (0, 0) }), FULL);
    }

    /// The compiled substitute for a scale, for the comparison with the engine's shader (`hdr_shaders_tests`).
    pub(crate) fn compiled(scale: f32) -> Vec<u8> {
        crate::shaders::compile_ps(&source(scale), BLUR_ENTRY).unwrap()
    }
}
