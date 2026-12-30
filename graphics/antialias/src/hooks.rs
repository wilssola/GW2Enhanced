//! The mod hooks Direct3D and hands the calls over; this is what else is needed of it.

use std::any::Any;
use std::fmt::Arguments;
use std::sync::OnceLock;

use crate::com::Obj;
use crate::{objects, shaders};

/// What the mod does for this crate.
pub struct Host {
    /// Writes a line to the log.
    pub log: fn(Arguments),
    /// Every Direct3D call this crate has to see is hooked.
    pub complete: fn() -> bool,
    /// While the value lives, the hooks leave the calls of this thread alone.
    pub quiet: fn() -> Box<dyn Any>,
}

/// Set once, before anything else runs.
static HOST: OnceLock<Host> = OnceLock::new();

/// The mod introduces itself.
pub(crate) fn set_host(host: Host) {
    let _ = HOST.set(host);
}

/// None until it has.
pub(crate) fn host() -> Option<&'static Host> {
    HOST.get()
}

/// `Host::complete`; no without a host.
pub(crate) fn complete() -> bool {
    host().is_some_and(|h| (h.complete)())
}

/// While it lives, the calls of this thread go through unseen.
pub(crate) struct Quiet(#[allow(dead_code)] Box<dyn Any>);

impl Quiet {
    /// None when there are no hooks to keep quiet.
    pub fn enter() -> Option<Quiet> {
        host().map(|h| Quiet((h.quiet)()))
    }
}

/// The engine made a vertex shader. All are kept: it makes most of them once, before they are wanted.
pub fn note_vertex_shader(shader: Obj, code: &[u8]) {
    let hash = shaders::fnv1a32(code);
    shaders::note(shader as usize, hash);
    objects::note_shader(hash, code);
}
