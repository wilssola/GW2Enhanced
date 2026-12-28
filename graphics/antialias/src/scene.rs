//! The 3D scene of a frame, for DLAA and DLSS: moves its picture and makes what NVIDIA's library needs besides. `antialias.rs` says what runs
//! and what becomes of it.
//!
//! What is needed and where it comes from:
//! * Picture: the scene's colour target at the end of the effects pass, before the bloom, the tone and the interface (the engine draws the
//!   whole scene in that pass and only reads the target afterwards), or the picture the engine finishes later: `dlaa.rs` and `dlss.rs`
//!   say which.
//! * Jitter: the viewport of the opaque and the effects pass is moved by less than half a pixel, a different amount each frame.
//!   The engine's scene shaders look up the light buffers by pixel position, so they keep reading the right texel.
//! * Depth: the engine's depth buffer.
//! * Motion: the engine has no vectors. The camera's are computed from the depth and the view-projection matrix of this frame and
//!   the last. The matrix is copied ON THE GPU from the vertex constants of one draw of the effects pass (every draw carries the
//!   same one); which row it starts at depends on the vertex shader and is learned once per shader, by a read-back that never waits.
//!   What moves by itself has vectors of its own (`objects.rs`).
//!
//! Without NVIDIA's library, an RTX card or a recognised frame nothing is moved or drawn.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::com::{Canvas, CreateViewFn, NO_CANVAS, Obj, Owned, StateGuard, Viewport, adapter_of, buffer_width, device_of, release, resource_of, target_of, texture_of, vfn, vt};
use crate::edges::Edges;
use crate::frame::{Colours, FMT_BGRA8, FMT_R32_FLOAT, Frame, Stage, Target};
use crate::ngx::{self, Inputs, Ngx, Support};
use crate::objects::{self, Objects};
use crate::{antialias, float_scene, log, shaders};

/// The shaders of this file.
const HLSL: &str = include_str!("../shaders/antialias.hlsl");

const FMT_RGBA32F: u32 = 2;
const FMT_RG16F: u32 = 34;
pub const FMT_BGRA8_TYPELESS: u32 = 90;

// Pixel shader slots the engine leaves alone, emptied after the passes.
pub const SLOT_COLOR: u32 = 10;
const SLOT_DEPTH: u32 = 11;
const SLOT_COUNT: usize = 4;

/// Jitter positions before the sequence repeats: NVIDIA's minimum at native resolution.
pub const PHASES: u32 = 8;
/// Bytes of a view-projection matrix in the constants.
const MATRIX_BYTES: u32 = 64;
/// Largest constant buffer looked at for the matrix (a D3D11 constant buffer has up to 64 KB; the matrix sits in the first rows).
const MAX_CB: u32 = 65536;
/// Rows searched for the matrix.
const SEARCH_ROWS: usize = 64;
/// Draws looked at per frame while no known shader has come up.
const MAX_LOOKS: u32 = 256;
/// Frames after which a copy for the processor is asked for. DXVK first waits for its own thread to get to the last use of the buffer, even
/// when told not to wait: right after the copy that took up to 100 ms.
pub const BACK: u32 = 3;
/// Frames without a camera matrix after which the shaders that seemed to have none are looked at again.
pub const BLIND_FRAMES: u32 = 300;

// ---- plain decisions ----

/// Element `i` (from 1) of the Halton sequence in `base`.
fn halton(mut i: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0f32, 0.0f32);
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

/// How far frame `n` of a sequence of `phases` is moved, in pixels, right and down; always inside (-0.5, 0.5), so that at most the last column and row are lost
/// (`edges.rs`).
fn jitter(n: u32, phases: u32) -> (f32, f32) {
    let i = n % phases + 1;
    (halton(i, 2) - 0.5, halton(i, 3) - 0.5)
}

/// Row of the view-projection matrix in vertex constants, if exactly one place holds one: rows x, y, z, w of a perspective
/// projection of the screen's aspect, with world units kept (a matrix that also scales an object is not the camera's).
pub fn find_matrix(rows: &[[f32; 4]], aspect: f64) -> Option<usize> {
    let mut found = None;
    for k in 0..rows.len().min(SEARCH_ROWS).saturating_sub(3) {
        if is_view_projection(&rows[k..k + 4], aspect) {
            if found.is_some() {
                return None;
            }
            found = Some(k);
        }
    }
    found
}

/// Whether four rows are the camera's matrix, as `find_matrix` describes it.
fn is_view_projection(m: &[[f32; 4]], aspect: f64) -> bool {
    if m.iter().flatten().any(|v| !v.is_finite()) {
        return false;
    }
    let v = |i: usize| [m[i][0] as f64, m[i][1] as f64, m[i][2] as f64];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let len = |a: [f64; 3]| dot(a, a).sqrt();
    let (x, y, z, w) = (v(0), v(1), v(2), v(3));
    let (nx, ny, nz, nw) = (len(x), len(y), len(z), len(w));
    if (nw - 1.0).abs() > 0.01 || !(0.2..20.0).contains(&nx) || !(0.2..20.0).contains(&ny) {
        return false;
    }
    let cross = [z[1] * w[2] - z[2] * w[1], z[2] * w[0] - z[0] * w[2], z[0] * w[1] - z[1] * w[0]];
    (ny / nx / aspect - 1.0).abs() < 0.02
        && dot(x, y).abs() < 0.01 * nx * ny
        && dot(x, w).abs() < 0.05 * nx * nw
        && dot(y, w).abs() < 0.05 * ny * nw
        && len(cross) < 1e-3 * nw * nz.max(nw)
        && nz > 0.5
}

/// Format to read a depth buffer's depth with, by the format of its texture.
fn depth_view_format(texture: u32) -> Option<u32> {
    match texture {
        39..=41 => Some(FMT_R32_FLOAT), // R32_TYPELESS, D32_FLOAT, R32_FLOAT
        44 | 45 => Some(46),                 // R24G8_TYPELESS, D24_UNORM_S8_UINT -> R24_UNORM_X8_TYPELESS
        19 | 20 => Some(21),                 // R32G8X24 -> R32_FLOAT_X8X24_TYPELESS
        _ => None,
    }
}

/// The viewports `vps`, moved by `j` pixels.
fn moved(vps: &[Viewport], j: (f32, f32)) -> Vec<Viewport> {
    vps.iter().map(|v| Viewport { x: v.x + j.0, y: v.y + j.1, ..*v }).collect()
}

/// Where in the frame the engine is.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Phase {
    /// Before the effects pass.
    #[default]
    Before,
    Effects,
    /// The effects pass is over (or the frame is not one of ours).
    Done,
}

/// (colour, depth) textures of a pass. Textures, not views, tell the passes apart: the engine binds one depth buffer through several
/// views. Compared only, never used.
type Pass = (usize, usize);

/// Follows the passes of a frame: which ones are moved, and where the scene is complete.
#[derive(Default)]
pub struct Track {
    phase: Phase,
    effects: Pass,
    /// The passes with a depth buffer before the effects pass, in order.
    seen: Vec<Pass>,
    /// The last frame's opaque pass: how this frame's is recognised when it starts.
    opaque: Option<Pass>,
    /// The last frame's picture was made: this one may be moved.
    pub ready: bool,
    count: u32,
    /// Length of the jitter sequence, if it has to be longer than `PHASES`.
    pub phases: u32,
    /// This frame's movement; None: the frame is drawn as the engine does.
    jitter: Option<(f32, f32)>,
}

impl Track {
    /// A frame starts. `ready`: the picture of the last one was made.
    fn frame(&mut self, on: bool, ready: bool) {
        self.phase = if on { Phase::Before } else { Phase::Done };
        self.ready = ready;
        self.seen.clear();
        self.jitter = None;
        self.count = self.count.wrapping_add(1);
        if !on {
            self.opaque = None;
        }
    }

    /// Whether binding `pass` ends the effects pass.
    fn ends_effects(&self, pass: Pass) -> bool {
        self.phase == Phase::Effects && self.effects != pass
    }

    /// `pass` is bound, `effects`: as the effects pass. Returns how far it is moved.
    fn bind(&mut self, pass: Pass, effects: bool) -> Option<(f32, f32)> {
        if self.ends_effects(pass) {
            self.phase = Phase::Done;
        }
        if self.phase == Phase::Before && pass.0 != 0 && pass.1 != 0 {
            if effects {
                // The opaque pass filled the same depth buffer last (the clear of the effects target comes with that depth too).
                self.opaque = self.seen.iter().rev().find(|p| p.1 == pass.1 && p.0 != pass.0).copied();
                self.phase = Phase::Effects;
                self.effects = pass;
            } else {
                if self.seen.last() != Some(&pass) {
                    self.seen.push(pass);
                }
                // The opaque pass starts: from here on this frame is moved.
                if self.ready && self.jitter.is_none() && self.opaque == Some(pass) {
                    self.jitter = Some(jitter(self.count, self.phases.max(PHASES)));
                }
            }
        }
        // Everything that is tested against the moved depth moves with it.
        let here = match self.phase {
            Phase::Before => self.opaque.is_some_and(|o| o.1 == pass.1),
            Phase::Effects => true,
            Phase::Done => false,
        };
        self.jitter.filter(|_| here)
    }
}

// ---- the choice ----

/// The player chose it.
static WANTED: AtomicBool = AtomicBool::new(false);
/// It runs in this frame: chosen, supported, and nothing failed.
static ON: AtomicBool = AtomicBool::new(false);
/// Something went wrong: it stays off until the player chooses again.
static FAILED: AtomicBool = AtomicBool::new(false);
/// The effects pass is being drawn and its matrix is still wanted.
static WANT_MATRIX: AtomicBool = AtomicBool::new(false);
/// The effects pass is being drawn (every draw is looked at, for what moves by itself).
static IN_EFFECTS: AtomicBool = AtomicBool::new(false);
/// Objects on the graphics card are held (they are given back when it goes off).
static HOLDS: AtomicBool = AtomicBool::new(false);
/// The viewports are moved right now: mirrors `State::applied` for the fast path of the hooks.
static APPLIED: AtomicBool = AtomicBool::new(false);
/// The context the game draws its frames with. Only compared.
static CONTEXT: AtomicUsize = AtomicUsize::new(0);
/// Where `nvngx_dlss.dll` is.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
/// NGX's answer about this computer, once it is there.
static SUPPORT: OnceLock<Support> = OnceLock::new();
/// The compiled shaders, once they are there.
static BLOBS: OnceLock<Result<Blobs, String>> = OnceLock::new();

/// The shaders' code: the triangle's vertex shader and one pixel shader per pass.
pub struct Blobs {
    vs: Vec<u8>,
    vectors: Vec<u8>,
    object: Vec<u8>,
    store: Vec<u8>,
}

/// Compiles all of them; the error says which one failed.
pub fn compile_blobs() -> Result<Blobs, String> {
    let c = |entry: &str, profile: &str| shaders::compile(HLSL, entry, profile).map_err(|e| format!("{entry}: {e}"));
    Ok(Blobs { vs: c("vs_main", "vs_5_0")?, vectors: c("ps_vectors", "ps_5_0")?, object: c("ps_object", "ps_5_0")?, store: c("ps_store", "ps_5_0")? })
}

/// Before anything else, once. `folder`: where `nvngx_dlss.dll` is.
pub fn init(folder: &Path) {
    let _ = FOLDER.set(folder.to_path_buf());
}

/// Where `nvngx_dlss.dll` is.
pub fn folder() -> &'static Path {
    FOLDER.get().map_or(Path::new("."), |f| f)
}

/// Compiles the shaders, once, which takes a moment. Nothing runs before they are there.
pub fn compile() {
    let r = compile_blobs();
    if let Err(e) = &r {
        log!("antialias: the shaders did not compile: {e}");
    }
    let _ = BLOBS.set(r);
}

/// Takes the player's choice, from the next frame on. Choosing it again gives it another try after a failure.
pub fn choose(on: bool) {
    if on {
        FAILED.store(false, Relaxed);
    }
    if WANTED.swap(on, Relaxed) != on {
        log!("antialias: {}", if on { "chosen" } else { "not chosen any more" });
    }
}

/// This computer can run it.
fn offered() -> bool {
    SUPPORT.get() == Some(&Support::Yes) && matches!(BLOBS.get(), Some(Ok(_))) && crate::hooks::complete()
}

/// The shaders are there, or did not compile.
pub fn started() -> bool {
    BLOBS.get().is_some()
}

/// The answer about this computer, once it is there.
pub fn support() -> Option<Support> {
    SUPPORT.get().copied()
}

/// It gave up: the log says why.
pub fn failed() -> bool {
    FAILED.load(Relaxed) || matches!(BLOBS.get(), Some(Err(_)))
}

/// The hooks have something to do: it runs, or a movement has to be undone.
pub fn active() -> bool {
    is_on() || APPLIED.load(Relaxed)
}

/// Objects on the graphics card are held.
pub fn holds() -> bool {
    HOLDS.load(Relaxed)
}

/// The player chose it and it works.
pub fn chosen() -> bool {
    WANTED.load(Relaxed) && !FAILED.load(Relaxed) && offered()
}

/// Once: asks NGX about the game's graphics card on a thread of its own (it takes about a second). Nothing starts before the answer, so NGX is
/// never used from two threads.
unsafe fn find_support(ctx: Obj) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let adapter = unsafe { adapter_of(device_of(ctx).0) };
    let raw = adapter.0 as usize;
    std::mem::forget(adapter); // given back by the thread
    let _ = std::thread::Builder::new().name("gw2g-antialias-support".into()).spawn(move || {
        let _quiet = crate::hooks::Quiet::enter();
        let adapter = Owned(raw as Obj);
        let r = if raw == 0 { Support::Other } else { unsafe { ngx::support(adapter.0, folder()) } };
        log!("antialias: support: {r:?}");
        let _ = SUPPORT.set(r);
    });
}

// ---- state ----

/// A constant buffer on its way back from the GPU.
struct Probe {
    /// Frames until it is asked for.
    left: u32,
    shader: u32,
    buffer: Owned,
    bytes: u32,
}

/// Everything that is kept from call to call.
#[derive(Default)]
pub struct State {
    pub gpu: Option<Gpu>,
    pub ngx: Option<Ngx>,
    frame: Frame,
    pub track: Track,
    /// Of the scene that is looked for in the frame (0: not known yet).
    screen: (u32, u32),
    /// The views bound right now (colour, depth): used only while they are bound.
    bound: (usize, usize),
    /// This frame's picture was made.
    pub resolved: bool,
    /// Of the scene of the last picture that was made.
    size: (u32, u32),
    /// The viewports on the context are moved right now.
    applied: bool,
    /// The engine's own, while they are moved.
    viewports: Vec<Viewport>,
    /// The engine writes its linear depth, from the depth of the moved picture, into the bound target.
    linear_depth: bool,
    /// Matrix row by vertex shader hash; None: that shader has no camera matrix we can use.
    rows: HashMap<u32, Option<u32>>,
    probe: Option<Probe>,
    looks: u32,
    captured: bool,
    /// Frames in a row without a camera matrix.
    blind: u32,
    /// The log has said that characters are followed.
    followed: bool,
    /// What the log has already.
    told: Vec<&'static str>,
    /// What `antialias.rs` keeps from call to call.
    pub antialias: antialias::Run,
}

// The pointers are only used under the mutex, from the render thread.
unsafe impl Send for State {}

/// Made with the first frame.
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Runs `f` on the state; None if it is in use or `f` panicked.
pub fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let mut g = STATE.try_lock().ok()?;
    let s = g.get_or_insert_with(State::default);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s))).ok()
}

/// Turns it off, with the reason in the log.
pub fn fail(why: &str) {
    if !FAILED.swap(true, Relaxed) {
        log!("antialias: off: {why}");
    }
    ON.store(false, Relaxed);
    stop_looking();
}

/// The draws are nobody's business until the next effects pass.
fn stop_looking() {
    WANT_MATRIX.store(false, Relaxed);
    IN_EFFECTS.store(false, Relaxed);
}

/// It runs in this frame.
fn is_on() -> bool {
    ON.load(Relaxed)
}

/// The game shows a frame, so a new one starts.
///
/// # Safety
/// `ctx`: the live immediate context of the device the frame was drawn with. Called from a hook.
pub unsafe fn frame_begin(ctx: Obj, screen: (u32, u32)) {
    unsafe { find_support(ctx) };
    let now = chosen();
    stop_looking();
    if CONTEXT.swap(ctx as usize, Relaxed) != ctx as usize {
        APPLIED.store(false, Relaxed);
        with_state(|s| {
            // Another device: nothing of the last one is any good.
            *s = State { rows: std::mem::take(&mut s.rows), told: std::mem::take(&mut s.told), ..State::default() };
        });
        HOLDS.store(false, Relaxed);
    }
    if !now && !is_on() && !HOLDS.load(Relaxed) {
        return;
    }
    let was = ON.swap(now, Relaxed);
    with_state(|s| {
        if !was {
            s.bound = (0, 0); // not followed while it was off
        }
        s.screen = screen;
        s.frame.begin();
        s.track.frame(now, now && s.resolved);
        if let Some(g) = &mut s.gpu {
            g.objects.frame(s.resolved);
        }
        s.resolved = false;
        s.captured = false;
        s.looks = 0;
        if !now {
            unsafe { s.free(ctx) };
        }
    });
}

// ---- hooks ----

/// `ctx` is the context the game draws with.
pub fn ours(ctx: Obj) -> bool {
    CONTEXT.load(Relaxed) == ctx as usize
}

/// The engine is about to bind other targets on `ctx` (called before the original call).
///
/// # Safety
/// `ctx` a live immediate context, `rtvs` null or `num` render target views.
pub unsafe fn on_targets(ctx: Obj, num: u32, rtvs: *const Obj, dsv: Obj) {
    // The movement must be undone even in the frame it goes off, so the state is looked at while it is on OR moved.
    if !active() || !ours(ctx) {
        return;
    }
    let rtvs = if rtvs.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(rtvs, num.min(8) as usize) } };
    let rtv = rtvs.first().copied().unwrap_or(std::ptr::null_mut());
    let views = (rtv as usize, dsv as usize);
    with_state(|s| unsafe {
        let mut colours = Colours::default();
        for (c, view) in colours.iter_mut().zip(rtvs) {
            *c = float_scene::as_plain(target_of(*view, false));
        }
        let depth: Target = target_of(dsv, true);
        if s.track.phase == Phase::Before {
            s.screen = s.antialias.scene_size(colours[0], depth, s.screen);
        }
        let stage = s.frame.bind(colours, depth, s.screen);
        // The engine binds the same views again for many draws (they are alive, being bound: equal pointers are the same views).
        if s.bound == views && stage == Stage::Other {
            return;
        }
        let pass = (texture_id(rtv), texture_id(dsv));
        if (s.applied || s.linear_depth) && texture_id(s.bound.0 as Obj) != pass.0 {
            s.fill_edges(ctx);
        }
        if s.track.ends_effects(pass) {
            stop_looking();
            s.resolve(ctx);
        }
        let was = s.track.phase;
        let j = s.track.bind(pass, stage == Stage::Effects);
        if was == Phase::Before && s.track.phase == Phase::Effects {
            WANT_MATRIX.store(is_on(), Relaxed);
            IN_EFFECTS.store(is_on(), Relaxed);
        }
        if was == Phase::Done && s.resolved && s.track.effects == pass {
            s.tell("the engine draws on the scene again after its picture was made");
        }
        s.bound = views;
        s.linear_depth = stage == Stage::LinearDepth && s.track.jitter.is_some();
        s.apply_jitter(ctx, j);
    });
}

/// The engine sets `vps`: the viewports to set instead, if the current pass is a moved one. One atomic load otherwise.
pub fn on_viewports(ctx: Obj, vps: &[Viewport]) -> Option<Vec<Viewport>> {
    if !APPLIED.load(Relaxed) || !ours(ctx) {
        return None;
    }
    with_state(|s| {
        s.viewports.clear();
        s.viewports.extend_from_slice(vps);
        s.track.jitter.map(|j| moved(vps, j))
    })
    .flatten()
}

/// The engine is about to copy `src` on `ctx`: the scene so far, for what refracts it. One atomic load outside the moved passes.
///
/// # Safety
/// `ctx` a live immediate context, `src` a live resource.
pub unsafe fn before_copy(ctx: Obj, src: Obj) {
    if !APPLIED.load(Relaxed) || !ours(ctx) {
        return;
    }
    with_state(|s| unsafe {
        if s.applied && texture_id(s.bound.0 as Obj) == src as usize {
            s.fill_edges(ctx);
        }
    });
}

/// A draw of the engine on `ctx`: takes the camera matrix from the first draw of the effects pass whose shader is known, and
/// follows what moves by itself. `indexed`: the arguments of a plain `DrawIndexed` (how all of that is drawn).
///
/// # Safety
/// `ctx` a live immediate context.
pub unsafe fn on_draw(ctx: Obj, indexed: Option<(u32, u32, i32)>) {
    if !is_on() || !ours(ctx) {
        return;
    }
    crate::frame::note_draw();
    let matrix = WANT_MATRIX.load(Relaxed);
    let object = indexed.filter(|_| IN_EFFECTS.load(Relaxed));
    if !(matrix || object.is_some()) {
        return;
    }
    with_state(|s| unsafe {
        if matrix {
            s.look_for_matrix(ctx);
        }
        if let (Some(args), Some(g)) = (object, &mut s.gpu) {
            g.objects.note(g.device as Obj, ctx, args);
        }
    });
}

// ---- the GPU objects ----

pub type CreateShaderFn = unsafe extern "system" fn(Obj, *const u8, usize, Obj, *mut Obj) -> i32;
pub type CreateBufferFn = unsafe extern "system" fn(Obj, *const [u32; 6], *const c_void, *mut Obj) -> i32;

/// How far a frame was moved, and whether it starts over: the history does not belong to it.
pub type Step = ((f32, f32), bool);

/// Device objects, valid for one device only.
pub struct Gpu {
    pub device: usize,
    pub vs: Obj,
    ps_vectors: Obj,
    ps_object: Obj,
    pub ps_store: Obj,
    pub cb: Obj,
    /// Writes RGB, keeps alpha.
    pub blend: Obj,
    /// The matrix of this frame and of the last (`cur` is this frame's).
    matrices: [(Obj, Obj); 2],
    cur: usize,
    /// Of the textures below.
    size: (u32, u32),
    motion: Canvas,
    depth: Canvas,
    depth_srv: Obj,
    depth_key: usize,
    /// Draws both sides, cuts nothing: the depth decides which pixels count.
    rasterizer: Obj,
    pub objects: Objects,
    edges: Edges,
}

impl Gpu {
    pub unsafe fn new(dev: Obj, b: &Blobs) -> Option<Gpu> {
        let nul: Obj = std::ptr::null_mut();
        let mut g = Gpu {
            device: dev as usize,
            vs: nul,
            ps_vectors: nul,
            ps_object: nul,
            ps_store: nul,
            cb: nul,
            blend: nul,
            matrices: [(nul, nul); 2],
            cur: 0,
            size: (0, 0),
            motion: NO_CANVAS,
            depth: NO_CANVAS,
            depth_srv: nul,
            depth_key: 0,
            rasterizer: nul,
            objects: Objects::default(),
            edges: Edges::default(),
        };
        unsafe {
            let create_vs: CreateShaderFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_VERTEX_SHADER));
            let create_ps: CreateShaderFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_PIXEL_SHADER));
            let create_buffer: CreateBufferFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_BUFFER));
            let create_srv: CreateViewFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_SRV));
            let create_blend: unsafe extern "system" fn(Obj, *const [u32; 66], *mut Obj) -> i32 = std::mem::transmute(vfn(dev, vt::DEV_CREATE_BLEND_STATE));
            let mut ok = create_vs(dev, b.vs.as_ptr(), b.vs.len(), nul, &mut g.vs) >= 0;
            for (code, out) in [(&b.vectors, &mut g.ps_vectors), (&b.object, &mut g.ps_object), (&b.store, &mut g.ps_store)] {
                ok &= create_ps(dev, code.as_ptr(), code.len(), nul, out) >= 0;
            }
            // D3D11_BUFFER_DESC { ByteWidth, Usage, BindFlags, CPUAccessFlags, MiscFlags, StructureByteStride }
            ok &= create_buffer(dev, &[32, 2 /* DYNAMIC */, 4 /* CONSTANT_BUFFER */, 0x10000 /* WRITE */, 0, 0], std::ptr::null(), &mut g.cb) >= 0;
            for m in &mut g.matrices {
                ok &= create_buffer(dev, &[MATRIX_BYTES, 0, 8 /* SHADER_RESOURCE */, 0, 0, 0], std::ptr::null(), &mut m.0) >= 0
                    && create_srv(dev, m.0, &[FMT_RGBA32F, 1 /* BUFFER */, 0, MATRIX_BYTES / 16, 0, 0], &mut m.1) >= 0;
            }
            let mut bd = [0u32; 66];
            bd[2..10].copy_from_slice(&[0, 2, 1, 1, 2, 1, 1, 7 /* RGB */]);
            ok &= create_blend(dev, &bd, &mut g.blend) >= 0;
            // D3D11_RASTERIZER_DESC: solid, no culling, no depth bias, depth clip on, no scissor.
            let create_rs: unsafe extern "system" fn(Obj, *const [u32; 10], *mut Obj) -> i32 = std::mem::transmute(vfn(dev, vt::DEV_CREATE_RASTERIZER_STATE));
            ok &= create_rs(dev, &[3, 1, 0, 0, 0, 0, 1, 0, 0, 0], &mut g.rasterizer) >= 0;
            ok.then_some(g)
        }
    }

    /// Gives back the textures of one size.
    unsafe fn free_targets(&mut self) {
        unsafe {
            self.motion.free();
            self.depth.free();
        }
        self.size = (0, 0);
    }

    /// Makes the textures for a scene of `size`, unless they are there.
    unsafe fn ensure_targets(&mut self, dev: Obj, size: (u32, u32)) -> bool {
        if self.size == size {
            return true;
        }
        unsafe {
            self.free_targets();
            let (motion, depth) = (Canvas::new(dev, size, FMT_RG16F), Canvas::new(dev, size, FMT_R32_FLOAT));
            let complete = motion.is_some() && depth.is_some();
            self.motion = motion.unwrap_or(NO_CANVAS);
            self.depth = depth.unwrap_or(NO_CANVAS);
            if !complete {
                self.free_targets();
                return false;
            }
        }
        self.size = size;
        true
    }

    /// View of the engine's depth, kept while the texture is the same (the view keeps it alive, so an equal pointer is the same one).
    unsafe fn ensure_depth_view(&mut self, dev: Obj, depth: Obj, format: u32) -> bool {
        if !self.depth_srv.is_null() && self.depth_key == depth as usize {
            return true;
        }
        unsafe {
            release(self.depth_srv);
            self.depth_srv = std::ptr::null_mut();
            let create_srv: CreateViewFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_SRV));
            if create_srv(dev, depth, &[format, 4, 0, 1, 0, 0], &mut self.depth_srv) < 0 {
                self.depth_srv = std::ptr::null_mut();
                return false;
            }
        }
        self.depth_key = depth as usize;
        true
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            self.free_targets();
            for o in [self.depth_srv, self.matrices[0].1, self.matrices[0].0, self.matrices[1].1, self.matrices[1].0, self.rasterizer, self.blend, self.cb, self.ps_store, self.ps_object, self.ps_vectors, self.vs] {
                release(o);
            }
        }
    }
}

/// Identity of the texture behind a view (0 for none). Only to compare: no reference is kept.
unsafe fn texture_id(view: Obj) -> usize {
    unsafe { resource_of(view) }.0 as usize
}

/// Waits until the GPU has done everything `ctx` sent so far (NGX: a feature may only be released then). For rare moments, like a
/// change of resolution; gives up after a second.
unsafe fn wait_for_gpu(ctx: Obj) {
    unsafe {
        let dev = device_of(ctx);
        let mut q: Obj = std::ptr::null_mut();
        let create: unsafe extern "system" fn(Obj, *const [u32; 2], *mut Obj) -> i32 = std::mem::transmute(vfn(dev.0, vt::DEV_CREATE_QUERY));
        if create(dev.0, &[0 /* D3D11_QUERY_EVENT */, 0], &mut q) < 0 || q.is_null() {
            return;
        }
        let q = Owned(q);
        let end: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_END));
        let get: unsafe extern "system" fn(Obj, Obj, *mut c_void, u32, u32) -> i32 = std::mem::transmute(vfn(ctx, vt::CTX_GET_DATA));
        end(ctx, q.0);
        let started = std::time::Instant::now();
        while get(ctx, q.0, std::ptr::null_mut(), 0, 0) == 1 /* S_FALSE */ && started.elapsed().as_millis() < 1000 {
            std::thread::yield_now();
        }
    }
}

pub type CopyRegionFn = unsafe extern "system" fn(Obj, Obj, u32, u32, u32, u32, Obj, u32, *const [u32; 6]);
pub type MapFn = unsafe extern "system" fn(Obj, Obj, u32, u32, u32, *mut [usize; 3]) -> i32;
pub type UnmapFn = unsafe extern "system" fn(Obj, Obj, u32);

impl State {
    /// Moves the viewports of the current pass by `j`, or puts the engine's back.
    unsafe fn apply_jitter(&mut self, ctx: Obj, j: Option<(f32, f32)>) {
        if j.is_some() == self.applied {
            return;
        }
        unsafe {
            if j.is_some() {
                let mut n = 16u32;
                let mut v = [Viewport::default(); 16];
                let get: unsafe extern "system" fn(Obj, *mut u32, *mut Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_GET_VIEWPORTS));
                get(ctx, &mut n, v.as_mut_ptr());
                self.viewports.clear();
                self.viewports.extend_from_slice(&v[..n.min(16) as usize]);
            }
            let vps = j.map_or_else(|| self.viewports.clone(), |j| moved(&self.viewports, j));
            if !vps.is_empty() {
                let set: unsafe extern "system" fn(Obj, u32, *const Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_VIEWPORTS));
                set(ctx, vps.len() as u32, vps.as_ptr());
            }
        }
        self.applied = j.is_some();
        APPLIED.store(self.applied, Relaxed);
    }

    /// The bound target was drawn with the picture moved, or read from one that was: what it lost at the end is filled in.
    unsafe fn fill_edges(&mut self, ctx: Obj) {
        let (Some(g), Some(j)) = (&mut self.gpu, self.track.jitter) else { return };
        unsafe {
            let texture = resource_of(self.bound.0 as Obj);
            if !texture.0.is_null() {
                g.edges.fill(g.device as Obj, ctx, texture.0, j);
            }
        }
    }

    /// Gives back everything held on the graphics card. What was learned about the shaders stays.
    unsafe fn free(&mut self, ctx: Obj) {
        unsafe { wait_for_gpu(ctx) };
        self.probe = None;
        self.gpu = None;
        if let Some(n) = &mut self.ngx {
            n.drop_feature();
        }
        HOLDS.store(false, Relaxed);
    }

    /// Makes the device objects, unless they are there.
    unsafe fn ensure_gpu(&mut self, dev: Obj) -> bool {
        if self.gpu.as_ref().is_some_and(|g| g.device == dev as usize) {
            return true;
        }
        self.gpu = None;
        let Some(Ok(b)) = BLOBS.get() else { return false };
        HOLDS.store(true, Relaxed);
        self.gpu = unsafe { Gpu::new(dev, b) };
        if self.gpu.is_none() {
            fail("could not create the Direct3D objects");
        }
        self.gpu.is_some()
    }

    /// A draw of the effects pass: copies the camera's matrix if its shader is known, or asks for its constants to learn it.
    unsafe fn look_for_matrix(&mut self, ctx: Obj) {
        self.looks += 1;
        if self.captured || self.looks > MAX_LOOKS {
            WANT_MATRIX.store(false, Relaxed);
            return;
        }
        unsafe {
            let mut vs: Obj = std::ptr::null_mut();
            let get_vs: unsafe extern "system" fn(Obj, *mut Obj, *mut Obj, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_SHADER));
            get_vs(ctx, &mut vs, std::ptr::null_mut(), std::ptr::null_mut());
            let vs = Owned(vs);
            let Some(shader) = shaders::hash_of(vs.0 as usize) else { return };
            let known = self.rows.get(&shader).copied();
            if known == Some(None) || (known.is_none() && self.probe.is_some()) {
                return;
            }
            let mut cb: Obj = std::ptr::null_mut();
            let get_cb: unsafe extern "system" fn(Obj, u32, u32, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_CBS));
            get_cb(ctx, 0, 1, &mut cb);
            let cb = Owned(cb);
            if cb.0.is_null() {
                return;
            }
            let bytes = buffer_width(cb.0);
            let copy: CopyRegionFn = std::mem::transmute(vfn(ctx, vt::CTX_COPY_SUBRESOURCE_REGION));
            let dev = device_of(ctx);
            match known {
                Some(Some(row)) if (row * 16 + MATRIX_BYTES) <= bytes && self.ensure_gpu(dev.0) => {
                    let Some(g) = self.gpu.as_mut() else { return };
                    g.cur ^= 1;
                    copy(ctx, g.matrices[g.cur].0, 0, 0, 0, 0, cb.0, 0, &[row * 16, 0, 0, row * 16 + MATRIX_BYTES, 1, 1]);
                    self.captured = true;
                    WANT_MATRIX.store(false, Relaxed);
                }
                None if (MATRIX_BYTES..=MAX_CB).contains(&bytes) => {
                    let mut buffer: Obj = std::ptr::null_mut();
                    let create: CreateBufferFn = std::mem::transmute(vfn(dev.0, vt::DEV_CREATE_BUFFER));
                    if create(dev.0, &[bytes, 3 /* STAGING */, 0, 0x20000 /* READ */, 0, 0], std::ptr::null(), &mut buffer) >= 0 && !buffer.is_null() {
                        copy(ctx, buffer, 0, 0, 0, 0, cb.0, 0, std::ptr::null());
                        self.probe = Some(Probe { left: BACK, shader, buffer: Owned(buffer), bytes });
                    }
                }
                _ => {}
            }
        }
    }

    /// Reads the pending constants if the GPU is done with them; never waits.
    unsafe fn finish_probe(&mut self, ctx: Obj) {
        let Some(mut p) = self.probe.take() else { return };
        if p.left > 0 {
            p.left -= 1;
            self.probe = Some(p);
            return;
        }
        unsafe {
            let map: MapFn = std::mem::transmute(vfn(ctx, vt::CTX_MAP));
            let mut m = [0usize; 3];
            let r = map(ctx, p.buffer.0, 0, 1 /* READ */, 0x100000 /* DO_NOT_WAIT */, &mut m);
            if r as u32 == 0x887a_000a {
                self.probe = Some(p); // DXGI_ERROR_WAS_STILL_DRAWING
                return;
            }
            if r >= 0 && m[0] != 0 {
                let rows = std::slice::from_raw_parts(m[0] as *const [f32; 4], p.bytes as usize / 16);
                let row = find_matrix(rows, self.screen.0 as f64 / self.screen.1.max(1) as f64);
                let unmap: UnmapFn = std::mem::transmute(vfn(ctx, vt::CTX_UNMAP));
                unmap(ctx, p.buffer.0, 0);
                if row.is_some() {
                    log!("antialias: camera matrix of vs#{:08x} at row {}", p.shader, row.unwrap_or(0));
                }
                self.rows.insert(p.shader, row.map(|r| r as u32));
            }
        }
    }

    /// Logs `why` once a session (a reason can come and go with every frame).
    pub fn tell(&mut self, why: &'static str) {
        if !self.told.contains(&why) {
            self.told.push(why);
            log!("antialias: {why}");
        }
    }

    /// The effects pass is over and still bound: makes the vectors, and the picture if it is not made later.
    unsafe fn resolve(&mut self, ctx: Obj) {
        unsafe { self.finish_probe(ctx) };
        if !is_on() {
            return;
        }
        if !self.captured {
            self.blind += 1;
            if self.blind.is_multiple_of(BLIND_FRAMES) {
                self.rows.retain(|_, r| r.is_some()); // a shader may have been judged by a draw that was not typical
            }
            return self.tell("no camera matrix in this frame yet");
        }
        self.blind = 0;
        let dev = unsafe { device_of(ctx) };
        let (rtv, dsv) = (self.bound.0 as Obj, self.bound.1 as Obj);
        let (Some((color, cd)), Some((depth, dd))) = (unsafe { (texture_of(rtv), texture_of(dsv)) }) else { return self.tell("the scene is not a texture") };
        let size = (cd.width, cd.height);
        if !(matches!(cd.format, FMT_BGRA8 | FMT_BGRA8_TYPELESS) || float_scene::is_float(&cd)) || cd.samples != 1 || (dd.width, dd.height) != size {
            return self.tell("unexpected scene targets");
        }
        let Some(depth_format) = depth_view_format(dd.format) else { return self.tell("unexpected depth format") };
        let shape = self.antialias.shape(&cd);
        unsafe {
            if self.ngx.as_ref().is_none_or(|n| n.device() != dev.0 as usize) {
                self.ngx = None;
                let started = std::time::Instant::now();
                match Ngx::new(dev.0, folder()) {
                    Ok(n) => self.ngx = Some(n),
                    Err(e) => return fail(&e),
                }
                log!("antialias: NGX ready in {} ms", started.elapsed().as_millis());
            }
            let (Some(g), Some(ngx)) = (self.gpu.as_mut(), self.ngx.as_mut()) else { return };
            if (g.size != size || ngx.outdated(shape)) && HOLDS.load(Relaxed) {
                wait_for_gpu(ctx); // what was made for the other size may still be in use
            }
            if !g.ensure_targets(dev.0, size) || !g.ensure_depth_view(dev.0, depth.0, depth_format) {
                return fail("could not create the textures");
            }
            let jitter = self.track.jitter.unwrap_or((0.0, 0.0));
            let state = StateGuard::save(ctx);
            let made = match ngx.ensure_feature(ctx, shape) {
                Ok(made) => made,
                Err(e) => return fail(&e),
            };
            let reset = made || !self.track.ready;
            if !g.prepare(ctx, jitter, !reset) {
                return fail("could not fill the constants");
            }
            match self.antialias.finish(ctx, g, ngx, &Bound { view: rtv, texture: color.0 }, (jitter, reset)) {
                Ok(true) => {}
                Ok(false) => return, // the picture is made later
                Err(e) => return fail(&e),
            }
            drop(state);
        }
        self.done(size);
    }

    /// The picture went through.
    pub fn done(&mut self, size: (u32, u32)) {
        self.resolved = true;
        let same = std::mem::replace(&mut self.size, size) == size; // else the passes have new textures, known from the next frame on
        if !same {
            log!("antialias: on, {}x{}", size.0, size.1);
        } else if self.track.ready && self.track.jitter.is_none() {
            // The picture is still filtered, but with nothing new to learn from frame to frame.
            return self.tell("the opaque pass was not recognised: the picture is not moved");
        }
        if let Some((moving, own @ 1..)) = self.gpu.as_ref().map(|g| g.objects.counts).filter(|_| !self.followed) {
            self.followed = true;
            log!("antialias: characters and objects: {own} of {moving} moving draws with their own vectors");
        }
    }
}

/// The scene's colour target while it is bound.
pub struct Bound {
    pub view: Obj,
    pub texture: Obj,
}

/// The context calls the passes make.
pub struct Pipe {
    pub ctx: Obj,
}

type SetSlotsFn = unsafe extern "system" fn(Obj, u32, u32, *const Obj);
type SetShaderFn = unsafe extern "system" fn(Obj, Obj, *const Obj, u32);

impl Pipe {
    /// Binds render targets, without a depth buffer.
    pub unsafe fn targets(&self, rtvs: &[Obj]) {
        let f: unsafe extern "system" fn(Obj, u32, *const Obj, Obj) = unsafe { std::mem::transmute(vfn(self.ctx, vt::CTX_OM_SET_RENDER_TARGETS)) };
        unsafe { f(self.ctx, rtvs.len() as u32, rtvs.as_ptr(), std::ptr::null_mut()) }
    }

    /// Binds pixel shader textures from slot `first` on.
    pub unsafe fn textures(&self, first: u32, srvs: &[Obj]) {
        let f: SetSlotsFn = unsafe { std::mem::transmute(vfn(self.ctx, vt::CTX_PS_SET_SRVS)) };
        unsafe { f(self.ctx, first, srvs.len() as u32, srvs.as_ptr()) }
    }

    /// Binds a blend state (null: the picture replaces what was there).
    pub unsafe fn blend(&self, state: Obj) {
        let f: unsafe extern "system" fn(Obj, Obj, *const f32, u32) = unsafe { std::mem::transmute(vfn(self.ctx, vt::CTX_OM_SET_BLEND)) };
        unsafe { f(self.ctx, state, [1.0f32; 4].as_ptr(), 0xffff_ffff) }
    }

    /// Everything a full-screen triangle needs but the targets, the textures and the pixel shader.
    pub unsafe fn full_screen(&self, vs: Obj, cb: Obj, size: (u32, u32)) {
        let (ctx, nul) = (self.ctx, std::ptr::null_mut());
        let vp = Viewport { x: 0.0, y: 0.0, w: size.0 as f32, h: size.1 as f32, min_depth: 0.0, max_depth: 1.0 };
        unsafe {
            let set_vp: unsafe extern "system" fn(Obj, u32, *const Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_VIEWPORTS));
            let set_rs: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_STATE));
            let set_depth: unsafe extern "system" fn(Obj, Obj, u32) = std::mem::transmute(vfn(ctx, vt::CTX_OM_SET_DEPTH));
            let set_layout: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_LAYOUT));
            let set_topology: unsafe extern "system" fn(Obj, u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_TOPOLOGY));
            let set_vs: SetShaderFn = std::mem::transmute(vfn(ctx, vt::CTX_VS_SET_SHADER));
            let set_gs: SetShaderFn = std::mem::transmute(vfn(ctx, vt::CTX_GS_SET_SHADER));
            let set_cb: SetSlotsFn = std::mem::transmute(vfn(ctx, vt::CTX_PS_SET_CBS));
            set_vp(ctx, 1, &vp);
            set_rs(ctx, nul);
            set_depth(ctx, nul, 0);
            set_layout(ctx, nul);
            set_topology(ctx, 4 /* TRIANGLELIST */);
            set_vs(ctx, vs, std::ptr::null(), 0);
            set_gs(ctx, nul, std::ptr::null(), 0);
            set_cb(ctx, 0, 1, &cb);
        }
    }

    /// Draws the triangle with a pixel shader.
    pub unsafe fn draw(&self, ps: Obj) {
        unsafe {
            let set_ps: SetShaderFn = std::mem::transmute(vfn(self.ctx, vt::CTX_PS_SET_SHADER));
            set_ps(self.ctx, ps, std::ptr::null(), 0);
            let f: unsafe extern "system" fn(Obj, u32, u32) = std::mem::transmute(vfn(self.ctx, vt::CTX_DRAW));
            f(self.ctx, 3, 0);
        }
    }
}

impl Gpu {
    /// Draws the motion vectors (the camera's, then the characters' over them) and the depth copy. Leaves nothing bound for writing.
    /// The caller holds a `StateGuard`.
    unsafe fn prepare(&mut self, ctx: Obj, jitter: (f32, f32), have_prev: bool) -> bool {
        let nul: Obj = std::ptr::null_mut();
        unsafe {
            let map: MapFn = std::mem::transmute(vfn(ctx, vt::CTX_MAP));
            let unmap: UnmapFn = std::mem::transmute(vfn(ctx, vt::CTX_UNMAP));
            let mut m = [0usize; 3];
            if map(ctx, self.cb, 0, 4 /* WRITE_DISCARD */, 0, &mut m) < 0 || m[0] == 0 {
                return false;
            }
            *(m[0] as *mut [f32; 8]) = [self.size.0 as f32, self.size.1 as f32, jitter.0, jitter.1, have_prev as u32 as f32, 0.0, 0.0, 0.0];
            unmap(ctx, self.cb, 0);

            let p = Pipe { ctx };
            p.targets(&[self.motion.rtv, self.depth.rtv]);
            p.full_screen(self.vs, self.cb, self.size);
            p.blend(nul);
            p.textures(SLOT_DEPTH, &[self.depth_srv, self.matrices[self.cur].1, self.matrices[self.cur ^ 1].1]);
            p.draw(self.ps_vectors);
            self.objects.look(ctx);
            if have_prev {
                p.targets(&[self.motion.rtv]);
                self.objects.draw(ctx, &objects::Pass { pixel_shader: self.ps_object, rasterizer: self.rasterizer });
            }
            p.textures(SLOT_COLOR, &[nul; SLOT_COUNT]);
            p.targets(&[nul, nul]);
        }
        true
    }

    /// What NVIDIA's library gets: `color` in, `output` out, and what `prepare` made.
    pub fn inputs(&self, color: Obj, output: Obj, (jitter, reset): Step) -> Inputs {
        Inputs { color, depth: self.depth.tex, motion: self.motion.tex, output, jitter, reset }
    }
}

#[cfg(test)]
#[path = "scene_tests.rs"]
mod tests;
