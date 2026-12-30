//! Motion vectors of what moves by itself (`scene.rs` has the camera's): characters, creatures and pets, which have a skeleton,
//! and the rigid objects that change place (`movers.rs`).
//!
//! The camera's vectors know where a still point was. A running foot was somewhere else, and without vectors of its own it would be mixed with the ground.
//! * `note`, for each of their draws in the effects pass: keeps its mesh and copies its constants (the bones or the place, and the camera).
//! * `draw`, when the pass is over: draws each mesh once into the vectors with the twin of its shader (`vstwin.rs`), which works
//!   out the position with the constants of this frame and with those of the last one. The pixel shader keeps the pixels whose depth is the
//!   scene's, so nothing hidden is written and holes in hair or leaves stay as they were.
//!
//! The pictures of the engine are not touched. A draw without its match in the last frame keeps the camera's vectors.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use crate::com::{Obj, Owned, Viewport, buffer_width, vfn, vt};
use crate::log;
use crate::movers::Movers;
use crate::shaders;
use crate::vstwin::{Moves, TEXTURE_SLOTS};

/// Draws followed per frame (17 KB of the card's memory each, twice). A full squad on screen stays below.
const MAX_DRAWS: usize = 512;
/// Vertex shaders kept (3 KB each; about 400 seen).
const MAX_SHADERS: usize = 4096;
/// Vertex buffer slots kept with a mesh.
const SLOTS: usize = 4;

/// Code of the vertex shaders that can move what they draw, by hash (`shaders::hash_of`).
static CODE: Mutex<Option<HashMap<u32, (Moves, Arc<Vec<u8>>)>>> = Mutex::new(None);

/// A vertex shader was made: keeps its code, as they may be wanted later.
pub fn note_shader(hash: u32, code: &[u8]) {
    let Some(moves) = crate::vstwin::moves(code) else { return };
    let mut g = CODE.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() < MAX_SHADERS {
        m.entry(hash).or_insert_with(|| (moves, Arc::new(code.to_vec())));
    }
}

fn code_of(shader: u32) -> Option<(Moves, Arc<Vec<u8>>)> {
    CODE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&shader).cloned()
}

/// What makes two draws the same mesh. The buffers are only compared.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub shader: u32,
    pub vertices: (usize, u32),
    pub indices: (usize, u32),
    pub count: u32,
    pub start: u32,
    pub base: i32,
    /// Which of the rigid objects alike in the frame it is. With a skeleton 0: `pair` tells them apart.
    pub turn: u32,
}

impl Key {
    unsafe fn read(ctx: Obj, shader: u32, (count, start, base): (u32, u32, i32)) -> Key {
        let (mut vb, mut stride, mut vertices_at): (Obj, u32, u32) = (std::ptr::null_mut(), 0, 0);
        let (mut ib, mut format, mut indices_at): (Obj, u32, u32) = (std::ptr::null_mut(), 0, 0);
        unsafe {
            let get_vbs: GetVertexBuffersFn = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_VBS));
            let get_ib: GetIndexBufferFn = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_IB));
            get_vbs(ctx, 0, 1, &mut vb, &mut stride, &mut vertices_at);
            get_ib(ctx, &mut ib, &mut format, &mut indices_at);
        }
        let (vb, ib) = (Owned(vb), Owned(ib));
        Key { shader, vertices: (vb.0 as usize, vertices_at), indices: (ib.0 as usize, indices_at), count, start, base, turn: 0 }
    }
}

/// For each draw of this frame its draw in the last one: the same mesh, and among several of the same (two guards alike) the one
/// with the same turn. The engine keeps its order while nobody comes or goes; a wrong pair is far off and the shader refuses it.
///
/// Some meshes with a skeleton are in a buffer the engine fills anew for every frame, two of them in turn: such a mesh has another place in
/// every frame. Between two buffers that are each in one of the frames only, the same shader and size make the same mesh.
pub fn pair(last: &[Key], now: &[Key]) -> Vec<Option<usize>> {
    let mut pairs = in_turn(last, now, |k| Some(*k));
    if pairs.iter().all(Option::is_some) {
        return pairs;
    }
    let buffers = |keys: &[Key]| keys.iter().map(|k| k.vertices.0).collect::<HashSet<_>>();
    let (before, after) = (buffers(last), buffers(now));
    let refilled = in_turn(last, now, |k| (before.contains(&k.vertices.0) != after.contains(&k.vertices.0)).then_some((k.shader, k.count)));
    for (p, r) in pairs.iter_mut().zip(refilled) {
        *p = p.or(r);
    }
    pairs
}

/// Pairs the draws `alike` gives the same answer for, the first with the first and so on; None: that draw is left out.
fn in_turn<K: Eq + Hash>(last: &[Key], now: &[Key], alike: impl Fn(&Key) -> Option<K>) -> Vec<Option<usize>> {
    let mut places: HashMap<K, VecDeque<usize>> = HashMap::new();
    for (i, k) in last.iter().enumerate() {
        if let Some(k) = alike(k) {
            places.entry(k).or_default().push_back(i);
        }
    }
    now.iter().map(|k| places.get_mut(&alike(k)?)?.pop_front()).collect()
}

/// The vertex buffers bound to the first slots.
struct VertexBuffers {
    buffers: [Obj; SLOTS],
    strides: [u32; SLOTS],
    offsets: [u32; SLOTS],
}

/// The textures and samplers of the vertex shader. References are held.
struct Textures {
    views: [Obj; TEXTURE_SLOTS],
    samplers: [Obj; TEXTURE_SLOTS],
}

impl Textures {
    unsafe fn read(ctx: Obj) -> Textures {
        let mut t = Textures { views: [std::ptr::null_mut(); TEXTURE_SLOTS], samplers: [std::ptr::null_mut(); TEXTURE_SLOTS] };
        unsafe {
            for (slot, to) in [(vt::CTX_VS_GET_SRVS, &mut t.views), (vt::CTX_VS_GET_SAMPLERS, &mut t.samplers)] {
                let get: GetSlotsFn = std::mem::transmute(vfn(ctx, slot));
                get(ctx, 0, TEXTURE_SLOTS as u32, to.as_mut_ptr());
            }
        }
        t
    }

    unsafe fn bind(&self, ctx: Obj) {
        unsafe {
            for (slot, from) in [(vt::CTX_VS_SET_SRVS, &self.views), (vt::CTX_VS_SET_SAMPLERS, &self.samplers)] {
                let set: SetSlotsFn = std::mem::transmute(vfn(ctx, slot));
                set(ctx, 0, TEXTURE_SLOTS as u32, from.as_ptr());
            }
        }
    }
}

impl Drop for Textures {
    fn drop(&mut self) {
        for o in self.views.into_iter().chain(self.samplers) {
            unsafe { crate::com::release(o) };
        }
    }
}

/// The mesh of a draw and how it is read. References are held: the engine may let go of them before the pass is over.
struct Mesh {
    vertices: VertexBuffers,
    indices: Obj,
    index_format: u32,
    index_offset: u32,
    layout: Obj,
    topology: u32,
    /// Only for a shader that reads some.
    textures: Option<Textures>,
}

type SetSlotsFn = unsafe extern "system" fn(Obj, u32, u32, *const Obj);
type GetSlotsFn = unsafe extern "system" fn(Obj, u32, u32, *mut Obj);
type GetVertexBuffersFn = unsafe extern "system" fn(Obj, u32, u32, *mut Obj, *mut u32, *mut u32);
type GetIndexBufferFn = unsafe extern "system" fn(Obj, *mut Obj, *mut u32, *mut u32);
type SetVertexBuffersFn = unsafe extern "system" fn(Obj, u32, u32, *const Obj, *const u32, *const u32);

impl Mesh {
    unsafe fn read(ctx: Obj, textures: bool) -> Mesh {
        let nul: Obj = std::ptr::null_mut();
        let mut m = Mesh { vertices: VertexBuffers { buffers: [nul; SLOTS], strides: [0; SLOTS], offsets: [0; SLOTS] }, indices: nul, index_format: 0, index_offset: 0, layout: nul, topology: 0, textures: textures.then(|| unsafe { Textures::read(ctx) }) };
        unsafe {
            let get_vbs: GetVertexBuffersFn = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_VBS));
            let get_ib: GetIndexBufferFn = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_IB));
            let get_layout: unsafe extern "system" fn(Obj, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_LAYOUT));
            let get_topology: unsafe extern "system" fn(Obj, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_TOPOLOGY));
            let v = &mut m.vertices;
            get_vbs(ctx, 0, SLOTS as u32, v.buffers.as_mut_ptr(), v.strides.as_mut_ptr(), v.offsets.as_mut_ptr());
            get_ib(ctx, &mut m.indices, &mut m.index_format, &mut m.index_offset);
            get_layout(ctx, &mut m.layout);
            get_topology(ctx, &mut m.topology);
        }
        m
    }

    unsafe fn bind(&self, ctx: Obj) {
        unsafe {
            let set_vbs: SetVertexBuffersFn = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_VBS));
            let set_ib: unsafe extern "system" fn(Obj, Obj, u32, u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_IB));
            let set_layout: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_LAYOUT));
            let set_topology: unsafe extern "system" fn(Obj, u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_TOPOLOGY));
            let v = &self.vertices;
            set_vbs(ctx, 0, SLOTS as u32, v.buffers.as_ptr(), v.strides.as_ptr(), v.offsets.as_ptr());
            set_ib(ctx, self.indices, self.index_format, self.index_offset);
            set_layout(ctx, self.layout);
            set_topology(ctx, self.topology);
            if let Some(t) = &self.textures {
                t.bind(ctx);
            }
        }
    }
}

impl Drop for Mesh {
    fn drop(&mut self) {
        for o in self.vertices.buffers.into_iter().chain([self.indices, self.layout]) {
            unsafe { crate::com::release(o) };
        }
    }
}

/// Copy of a constant buffer, on the card.
struct Constants {
    buffer: Owned,
    bytes: u32,
}

struct Object {
    key: Key,
    constants: Constants,
    /// Only in the frame it was drawn in.
    mesh: Option<Mesh>,
}

/// The twin of a shader, on the card.
struct Twin {
    shader: Owned,
    textures: bool,
}

/// What `draw` needs from `scene.rs`.
pub struct Pass {
    /// Reads `cb0` (size, jitter) and the scene's depth and matrices, which are bound.
    pub pixel_shader: Obj,
    pub rasterizer: Obj,
}

/// Belongs to one device.
#[derive(Default)]
pub struct Objects {
    now: Vec<Object>,
    last: Vec<Object>,
    /// Copies free to be used again.
    free: Vec<Constants>,
    /// Twin by shader hash; None: that shader has none.
    twins: HashMap<u32, Option<Twin>>,
    /// The engine's viewport of the pass, moved as its pictures are.
    viewport: Option<Viewport>,
    /// How each shader moves what it draws; None: it cannot.
    kinds: HashMap<u32, Option<Moves>>,
    movers: Movers,
    /// Rigid objects alike drawn so far in this frame.
    turns: HashMap<Key, u32>,
    /// Of the last frame: draws that move, and those with vectors of their own.
    pub counts: (usize, usize),
}

impl Objects {
    /// A frame starts: this one becomes the last. `keep`: its picture was made, so its constants are of the frame just before.
    pub fn frame(&mut self, keep: bool) {
        let old = std::mem::replace(&mut self.last, std::mem::take(&mut self.now));
        self.free.extend(old.into_iter().map(|o| o.constants));
        for o in &mut self.last {
            o.mesh = None;
        }
        if !keep {
            self.free.extend(self.last.drain(..).map(|o| o.constants));
        }
        self.free.truncate(2 * MAX_DRAWS);
        self.viewport = None;
        self.turns.clear();
        self.movers.next_frame();
    }

    /// The engine draws `args` (indices, first index, base vertex) on `ctx` in the effects pass. Keeps the draw if it moves by itself.
    ///
    /// # Safety
    /// `ctx`: the game's live immediate context, on `dev`. Called from a hook.
    pub unsafe fn note(&mut self, dev: Obj, ctx: Obj, args: (u32, u32, i32)) {
        if self.now.len() >= MAX_DRAWS {
            return;
        }
        unsafe {
            let mut vs: Obj = std::ptr::null_mut();
            let get_vs: unsafe extern "system" fn(Obj, *mut Obj, *mut Obj, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_SHADER));
            get_vs(ctx, &mut vs, std::ptr::null_mut(), std::ptr::null_mut());
            let vs = Owned(vs);
            let Some(shader) = shaders::hash_of(vs.0 as usize) else { return };
            let Some(moves) = *self.kinds.entry(shader).or_insert_with(|| code_of(shader).map(|c| c.0)) else { return };
            if moves == Moves::Whole && !self.movers.knows(shader) {
                return;
            }
            let mut cb: Obj = std::ptr::null_mut();
            let get_cb: unsafe extern "system" fn(Obj, u32, u32, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_CBS));
            get_cb(ctx, 0, 1, &mut cb);
            let cb = Owned(cb);
            if self.viewport.is_none() {
                let (mut n, mut v) = (1u32, Viewport::default());
                let get: unsafe extern "system" fn(Obj, *mut u32, *mut Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_GET_VIEWPORTS));
                get(ctx, &mut n, &mut v);
                self.viewport = Some(v);
            }
            let mut key = Key::read(ctx, shader, args);
            if moves == Moves::Whole {
                let turns = self.turns.entry(key).or_default();
                key.turn = *turns;
                *turns += 1;
                if !self.movers.follows(dev, ctx, key, cb.0) {
                    return;
                }
            }
            let Some(textures) = self.twin(dev, shader).map(|t| t.textures) else { return };
            let Some(constants) = self.copy(dev, ctx, cb.0) else { return };
            self.now.push(Object { key, constants, mesh: Some(Mesh::read(ctx, textures)) });
        }
    }

    unsafe fn twin(&mut self, dev: Obj, shader: u32) -> Option<&Twin> {
        self.twins.entry(shader).or_insert_with(|| unsafe { Self::make_twin(dev, shader) }).as_ref()
    }

    unsafe fn make_twin(dev: Obj, shader: u32) -> Option<Twin> {
        let (_, code) = code_of(shader)?;
        let made = crate::vstwin::twin(&code).and_then(|t| {
            let mut out: Obj = std::ptr::null_mut();
            let r = unsafe {
                let create: unsafe extern "system" fn(Obj, *const u8, usize, Obj, *mut Obj) -> i32 = std::mem::transmute(vfn(dev, vt::DEV_CREATE_VERTEX_SHADER));
                create(dev, t.code.as_ptr(), t.code.len(), std::ptr::null_mut(), &mut out)
            };
            if r >= 0 && !out.is_null() { Ok(Twin { shader: Owned(out), textures: t.textures }) } else { Err("Direct3D did not take it".into()) }
        });
        if let Err(why) = &made {
            log!("antialias: vs#{shader:08x} moves without vectors of its own: {why}");
        }
        made.ok()
    }

    unsafe fn copy(&mut self, dev: Obj, ctx: Obj, from: Obj) -> Option<Constants> {
        let bytes = unsafe { buffer_width(from) };
        if bytes == 0 {
            return None;
        }
        let to = match self.free.iter().position(|c| c.bytes == bytes) {
            Some(i) => self.free.swap_remove(i),
            None => {
                let mut b: Obj = std::ptr::null_mut();
                let create: unsafe extern "system" fn(Obj, *const [u32; 6], *const c_void, *mut Obj) -> i32 = unsafe { std::mem::transmute(vfn(dev, vt::DEV_CREATE_BUFFER)) };
                if unsafe { create(dev, &[bytes, 0 /* DEFAULT */, 4 /* CONSTANT_BUFFER */, 0, 0, 0], std::ptr::null(), &mut b) } < 0 || b.is_null() {
                    return None;
                }
                Constants { buffer: Owned(b), bytes }
            }
        };
        unsafe {
            let copy: unsafe extern "system" fn(Obj, Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_COPY_RESOURCE));
            copy(ctx, to.buffer.0, from);
        }
        Some(to)
    }

    /// The pass is over: looks at which rigid objects changed place.
    ///
    /// # Safety
    /// As `note`.
    pub unsafe fn look(&mut self, ctx: Obj) {
        if let Some(v) = self.viewport.filter(|v| v.w > 0.0 && v.h > 0.0) {
            unsafe { self.movers.read(ctx, v.w as f64 / v.h as f64) };
        }
    }

    /// Draws the vectors of this frame's objects over the camera's, into the target that is bound. The caller holds a `StateGuard`,
    /// which does not know the vertex and index buffers and the vertex shader's constants and textures: they are put back here.
    ///
    /// # Safety
    /// As `note`.
    pub unsafe fn draw(&mut self, ctx: Obj, pass: &Pass) {
        let keys = |v: &[Object]| v.iter().map(|o| o.key).collect::<Vec<_>>();
        let pairs = pair(&keys(&self.last), &keys(&self.now));
        self.counts = (pairs.len(), pairs.iter().flatten().count());
        let Some(viewport) = self.viewport.filter(|_| self.counts.1 > 0) else { return };
        unsafe {
            let set_shader = |slot: usize, s: Obj| {
                let f: unsafe extern "system" fn(Obj, Obj, *const Obj, u32) = std::mem::transmute(vfn(ctx, slot));
                f(ctx, s, std::ptr::null(), 0);
            };
            let set_cbs: SetSlotsFn = std::mem::transmute(vfn(ctx, vt::CTX_VS_SET_CBS));
            let get_cbs: unsafe extern "system" fn(Obj, u32, u32, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_CBS));
            let set_rs: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_STATE));
            let set_vp: unsafe extern "system" fn(Obj, u32, *const Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_VIEWPORTS));
            let draw: unsafe extern "system" fn(Obj, u32, u32, i32) = std::mem::transmute(vfn(ctx, vt::CTX_DRAW_INDEXED));

            let engine = Mesh::read(ctx, true);
            let mut cbs: [Obj; 2] = [std::ptr::null_mut(); 2];
            get_cbs(ctx, 0, 2, cbs.as_mut_ptr());
            let _held = cbs.map(Owned);

            set_rs(ctx, pass.rasterizer);
            set_vp(ctx, 1, &viewport);
            set_shader(vt::CTX_PS_SET_SHADER, pass.pixel_shader);
            for (o, p) in self.now.iter().zip(&pairs) {
                let (Some(p), Some(mesh), Some(Some(twin))) = (p, &o.mesh, self.twins.get(&o.key.shader)) else { continue };
                mesh.bind(ctx);
                set_shader(vt::CTX_VS_SET_SHADER, twin.shader.0);
                set_cbs(ctx, 0, 2, [o.constants.buffer.0, self.last[*p].constants.buffer.0].as_ptr());
                draw(ctx, o.key.count, o.key.start, o.key.base);
            }
            set_cbs(ctx, 0, 2, cbs.as_ptr());
            engine.bind(ctx);
        }
        for o in &mut self.now {
            o.mesh = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(vertices: usize, count: u32) -> Key {
        Key { shader: 1, vertices: (vertices, 0), indices: (9, 0), count, start: 0, base: 0, turn: 0 }
    }

    #[test]
    fn a_draw_is_paired_with_the_same_mesh_wherever_it_was() {
        let (a, b, c) = (mesh(1, 30), mesh(2, 30), mesh(1, 60));
        assert_eq!(pair(&[a, b, c], &[c, a, b]), [Some(2), Some(0), Some(1)]);
        assert_eq!(pair(&[a], &[b, a]), [None, Some(0)], "somebody new has no last frame");
        assert_eq!(pair(&[], &[a]), [None]);
    }

    #[test]
    fn meshes_alike_are_paired_in_turn() {
        let a = mesh(1, 30);
        assert_eq!(pair(&[a, a], &[a, a, a]), [Some(0), Some(1), None]);
    }

    #[test]
    fn a_mesh_in_the_other_one_of_two_buffers_is_paired_by_its_shape() {
        let at = |buffer: usize, offset: u32, count: u32| Key { vertices: (buffer, offset), indices: (buffer + 1, 0), start: offset / 8, ..mesh(buffer, count) };
        let still = mesh(1, 30);
        // Two alike (in turn) and one of another size, all a little further on in the second buffer.
        let (last, now) = ([at(10, 0, 60), still, at(10, 800, 60), at(10, 1600, 90)], [at(20, 40, 60), at(20, 840, 60), still, at(20, 1640, 90)]);
        assert_eq!(pair(&last, &now), [Some(0), Some(2), Some(1), Some(3)]);
        assert_eq!(pair(&now, &last), [Some(0), Some(2), Some(1), Some(3)], "and back");
        // A buffer that is in both frames was not filled anew: what is new in it stays without a pair.
        assert_eq!(pair(&[at(10, 0, 60), still], &[at(10, 800, 60), still]), [None, Some(1)]);
        assert_eq!(pair(&[at(10, 0, 60)], &[at(20, 0, 90)]), [None], "another size");
        assert_eq!(pair(&[at(10, 0, 60)], &[Key { shader: 2, ..at(20, 0, 60) }]), [None], "another shader");
    }
}
