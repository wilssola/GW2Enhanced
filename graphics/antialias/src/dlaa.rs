//! DLAA: NVIDIA's library makes the scene again in its own size, and the result goes back into the same target.
//!
//! That happens at the end of the effects pass, before the engine's bloom and tone. With a scene the mod keeps in float it takes the engine's
//! finished picture instead (`finished.rs`): the mod's effects take their light from pixels far brighter than white, and the library dims
//! small ones among them. The effects then also get the scene, its depth and its masks moved alike, and the library steadies what they add.

use crate::com::Tex2dDesc;
use crate::float_scene::is_float;
use crate::ngx::Shape;
use crate::scene::Step;

/// NVSDK_NGX_PerfQuality_Value_DLAA: an output of the size of the picture.
const QUALITY: i32 = 5;

/// What DLAA keeps from call to call.
#[derive(Default)]
pub struct Dlaa {
    /// The last picture was made of the engine's finished one.
    was_finished: bool,
}

/// What it asks NVIDIA's library for.
pub fn shape(scene: &Tex2dDesc) -> Shape {
    let size = (scene.width, scene.height);
    Shape { scene: size, output: size, hdr: is_float(scene), quality: QUALITY }
}

impl Dlaa {
    /// The step to make this frame's picture with; `finished`: of the engine's finished one. The library starts anew when that changes: what it
    /// remembers looks different.
    pub fn step(&mut self, (jitter, reset): Step, finished: bool) -> Step {
        (jitter, reset || std::mem::replace(&mut self.was_finished, finished) != finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::FMT_BGRA8;

    const SIZE: (u32, u32) = (2560, 1440);

    fn scene(format: u32) -> Tex2dDesc {
        Tex2dDesc { width: SIZE.0, height: SIZE.1, format, samples: 1, ..Default::default() }
    }

    #[test]
    fn the_picture_keeps_the_size_of_the_scene() {
        assert_eq!(shape(&scene(FMT_BGRA8)), Shape { scene: SIZE, output: SIZE, hdr: false, quality: 5 });
        assert!(shape(&scene(10)).hdr);
    }

    #[test]
    fn it_starts_anew_when_it_gets_the_other_kind_of_picture() {
        let (j, mut d) = ((0.25, -0.25), Dlaa::default());
        assert_eq!(d.step((j, false), false), (j, false));
        assert_eq!(d.step((j, false), true), (j, true));
        assert_eq!(d.step((j, false), true), (j, false));
        assert_eq!(d.step((j, true), true), (j, true), "asked for by the scene");
        assert_eq!(d.step((j, false), false), (j, true));
    }
}
