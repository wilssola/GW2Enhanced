//! DLAA and DLSS on the 3D scene of Guild Wars 2, off by default, one at a time. See `docs/dlaa-dlss.md`.
//!
//! * `dlaa.rs`: DLAA. `dlss.rs`: DLSS, with the size of the scene (`render_scale.rs`). `antialias.rs`: the choice between the two.
//! * `scene.rs` and the rest serve both: the passes of a frame, the movement of the picture, the vectors, NVIDIA's library (`ngx.rs`).
//!
//! The mod hooks Direct3D itself and hands the calls over (`hooks.rs`).

mod antialias;
#[allow(dead_code)] // it is also used with hooks of its own, which need more of it
mod com;
mod dlaa;
mod dlss;
mod dxbc;
mod edges;
mod finished;
mod float_scene;
mod frame;
mod hooks;
mod log;
mod movers;
mod ngx;
mod objects;
mod output;
mod picture;
mod render_scale;
mod scene;
mod shaders;
mod vstwin;

pub use antialias::{Antialias, frame_begin, init, running, set_wanted, status_text, support, working};
pub use com::{Obj, Viewport};
pub use dlss::{DlssMode, mip_bias};
pub use finished::{after_draw, looks_at_draws, waits_for_picture};
pub use hooks::{Host, note_vertex_shader};
pub use ngx::Support;
pub use render_scale::{missing as scale_missing, scene_size};
pub use scene::{active, before_copy, failed, on_draw, on_targets, on_viewports};
