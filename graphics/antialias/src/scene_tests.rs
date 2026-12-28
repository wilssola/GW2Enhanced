//! Tests of the scene's own parts: the jitter, the search for the camera matrix, the motion vectors (camera and characters) and the
//! write-back (WARP; no NVIDIA code runs here). The picture is synthetic, no game file is needed.

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::*;
use crate::edges::lost;
use crate::picture::{FMT_RGBA8, Picture};

const W: u32 = 160;
const H: u32 = 90;
const SIZE: (u32, u32) = (W, H);
const ASPECT: f64 = W as f64 / H as f64;

/// View-projection rows like the engine's: world units kept in w, near and far as measured in the game, a camera thousands of units out.
fn camera(yaw: f64, pitch: f64, at: [f64; 3]) -> [[f64; 4]; 4] {
    let (sy, cy, sp, cp) = (yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos());
    let right = [cy, 0.0, -sy];
    let fwd = [sy * cp, sp, cy * cp];
    let up = [-sy * sp, cp, -cy * sp];
    let t = |v: [f64; 3]| -(v[0] * at[0] + v[1] * at[1] + v[2] * at[2]);
    let (fx, a, b) = (1.0, 1.0004808, -13.2963);
    let row = |v: [f64; 3], s: f64| [v[0] * s, v[1] * s, v[2] * s, t(v) * s];
    let w = row(fwd, 1.0);
    [row(right, fx), row(up, fx * ASPECT), [w[0] * a, w[1] * a, w[2] * a, w[3] * a + b], w]
}

fn rows(m: &[[f64; 4]; 4]) -> [[f32; 4]; 4] {
    m.map(|r| r.map(|v| v as f32))
}

#[test]
fn jitter_covers_the_pixel_and_repeats() {
    // At native resolution, and for smaller scenes.
    for phases in [PHASES, 18, 24, 32] {
        let all: Vec<_> = (0..phases).map(|n| jitter(n, phases)).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.0.abs() < 0.5 && a.1.abs() < 0.5);
            assert!(all[..i].iter().all(|b| b != a), "two frames in a row share a position");
        }
        assert_eq!(jitter(phases, phases), jitter(0, phases));
        let mean = all.iter().fold((0.0, 0.0), |s, a| (s.0 + a.0 / phases as f32, s.1 + a.1 / phases as f32));
        assert!(mean.0.abs() < 0.1 && mean.1.abs() < 0.1, "{mean:?}");
    }
}

// Textures of the game's frame (captured order): 3 = scene, 4 = its depth, 5 = the mirror's colour, 6 = the opaque pass's, 18 = the UI's depth.
const SCENE: Pass = (3, 4);
const MIRROR: Pass = (5, 4);
const OPAQUE: Pass = (6, 4);

/// One frame of the game: how far each pass was moved, in order.
fn game_frame(t: &mut Track, extra: &[Pass]) -> Vec<(Pass, Option<(f32, f32)>)> {
    let before = [SCENE, MIRROR, OPAQUE].iter().chain(extra).chain(&[(7, 0), (12, 0)]).map(|&p| (p, false));
    let after = [(13, 0), (24, 4), (17, 18), (30, 0)].map(|p| (p, false));
    before.chain([(SCENE, true)]).chain(after).map(|(p, e)| (p, t.bind(p, e))).collect()
}

fn moved_passes(f: &[(Pass, Option<(f32, f32)>)]) -> Vec<Pass> {
    f.iter().filter(|m| m.1.is_some()).map(|m| m.0).collect()
}

#[test]
fn only_the_opaque_and_the_effects_pass_are_moved_and_by_the_same_amount() {
    let mut t = Track::default();
    t.frame(true, false);
    assert!(moved_passes(&game_frame(&mut t, &[])).is_empty(), "the first frame has no history to add to");
    let mut last = None;
    for _ in 0..PHASES {
        t.frame(true, true);
        let f = game_frame(&mut t, &[]);
        assert_eq!(moved_passes(&f), [OPAQUE, SCENE], "not the clear, the mirror or anything after the scene");
        let by: Vec<_> = f.iter().filter_map(|m| m.1).collect();
        assert_eq!(by[0], by[1]);
        assert_ne!(Some(by[0]), last);
        last = Some(by[0]);
    }
}

#[test]
fn passes_with_other_depths_do_not_hide_the_opaque_pass() {
    let mut t = Track::default();
    let portrait = (40, 41);
    t.frame(true, false);
    game_frame(&mut t, &[portrait]);
    t.frame(true, true);
    assert_eq!(moved_passes(&game_frame(&mut t, &[portrait])), [OPAQUE, SCENE]);
}

#[test]
fn a_pass_on_the_moved_depth_moves_with_it() {
    let mut t = Track::default();
    let decals = (50, 4);
    t.frame(true, false);
    game_frame(&mut t, &[decals, OPAQUE]);
    t.frame(true, true);
    assert_eq!(moved_passes(&game_frame(&mut t, &[decals, OPAQUE])), [OPAQUE, decals, OPAQUE, SCENE]);
}

#[test]
fn nothing_is_moved_after_a_frame_without_a_picture_or_when_it_is_off() {
    let mut t = Track::default();
    for (on, ready) in [(true, false), (true, true), (true, false), (false, false), (true, false)] {
        t.frame(on, ready);
        assert_eq!(!moved_passes(&game_frame(&mut t, &[])).is_empty(), ready);
    }
}

#[test]
fn the_effects_pass_ends_once() {
    let mut t = Track::default();
    t.frame(true, true);
    assert!(!t.ends_effects(OPAQUE));
    t.bind(OPAQUE, false);
    t.bind(SCENE, true);
    assert!(!t.ends_effects(SCENE), "bound again: the same pass goes on");
    assert!(t.ends_effects((13, 0)));
    t.bind((13, 0), false);
    t.bind(SCENE, true);
    assert!(!t.ends_effects((13, 0)), "one picture per frame");
}

#[test]
fn the_camera_matrix_is_found_where_it_is() {
    let m = rows(&camera(0.7, -0.2, [-3120.0, 410.0, 7239.0]));
    let mut cb = vec![[0.3f32, 0.1, 0.0, 1.0]; 24];
    cb[6..10].copy_from_slice(&m);
    assert_eq!(find_matrix(&cb, ASPECT), Some(6));
    assert_eq!(find_matrix(&cb, 1.0), None, "a projection of another aspect is not the screen's");
}

#[test]
fn other_matrices_are_not_taken_for_the_camera() {
    let m = rows(&camera(0.7, -0.2, [-3120.0, 410.0, 7239.0]));
    // An object's own matrix (scaled by 100, as the sky draws of the game have next to the camera's).
    let scaled = m.map(|r| [r[0] * 100.0, r[1] * 100.0, r[2] * 100.0, r[3]]);
    let mut cb = vec![[0.0f32; 4]; 16];
    cb[9..13].copy_from_slice(&scaled);
    assert_eq!(find_matrix(&cb, ASPECT), None);
    cb[1..5].copy_from_slice(&m);
    assert_eq!(find_matrix(&cb, ASPECT), Some(1));
    // Two cameras: no way to tell.
    cb[9..13].copy_from_slice(&m);
    assert_eq!(find_matrix(&cb, ASPECT), None);
    // An object-to-world matrix, not-a-number, too few rows.
    assert_eq!(find_matrix(&[[1.0, 0.0, 0.0, 5.0], [0.0, 1.0, 0.0, 6.0], [0.0, 0.0, 1.0, 7.0], [0.0, 0.0, 0.0, 1.0]], ASPECT), None);
    assert_eq!(find_matrix(&[[f32::NAN; 4]; 8], ASPECT), None);
    assert_eq!(find_matrix(&m[..3], ASPECT), None);
}

#[test]
fn every_viewport_is_moved_and_keeps_its_size() {
    let v = Viewport { x: 0.0, y: 10.0, w: 2560.0, h: 1440.0, min_depth: 0.0, max_depth: 1.0 };
    let m = moved(&[v, v], (0.25, -0.125));
    assert_eq!(m.len(), 2);
    for n in m {
        assert_eq!((n.x, n.y, n.w, n.h, n.min_depth, n.max_depth), (0.25, 9.875, 2560.0, 1440.0, 0.0, 1.0));
    }
}

// ---- WARP --------------------------------------------------------------------------------------------

struct Rig {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
}

fn rig() -> Option<Rig> {
    let (mut dev, mut ctx) = (None, None);
    let r = unsafe { D3D11CreateDevice(None::<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)) };
    match (r, dev, ctx) {
        (Ok(()), Some(dev), Some(ctx)) => Some(Rig { dev, ctx }),
        (r, ..) => {
            println!("skipped: WARP device creation failed: {r:?}");
            None
        }
    }
}

fn blobs() -> &'static Blobs {
    static B: OnceLock<Blobs> = OnceLock::new();
    B.get_or_init(|| compile_blobs().unwrap_or_else(|e| panic!("antialias.hlsl does not compile: {e}")))
}

impl Rig {
    fn texture(&self, format: DXGI_FORMAT, bind: i32, staging: bool) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: W,
            Height: H,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: bind as u32,
            CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&desc, None, Some(&mut t)).unwrap() };
        t.unwrap()
    }

    /// 4-byte texels of `t`, row by row.
    fn read(&self, t: &ID3D11Texture2D, format: DXGI_FORMAT) -> Vec<[u8; 4]> {
        let s = self.texture(format, 0, true);
        let mut out = Vec::new();
        unsafe {
            self.ctx.CopyResource(&s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            for y in 0..H as usize {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize) as *const [u8; 4];
                out.extend((0..W as usize).map(|x| *row.add(x)));
            }
            self.ctx.Unmap(&s, 0);
        }
        out
    }

    /// A D24S8 depth buffer filled with `z`, like the engine's.
    fn depth(&self, z: f32) -> ID3D11Texture2D {
        let t = self.texture(DXGI_FORMAT_R24G8_TYPELESS, D3D11_BIND_DEPTH_STENCIL.0 | D3D11_BIND_SHADER_RESOURCE.0, false);
        let desc = D3D11_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D24_UNORM_S8_UINT, ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut v = None;
        unsafe {
            self.dev.CreateDepthStencilView(&t, Some(&desc), Some(&mut v)).unwrap();
            self.ctx.ClearDepthStencilView(&v.unwrap(), (D3D11_CLEAR_DEPTH.0 | D3D11_CLEAR_STENCIL.0) as u32, z, 0);
        }
        t
    }

    /// The vectors the shader writes for a picture at depth `z` everywhere.
    fn vectors(&self, z: f32, prev: &[[f32; 4]; 4], cur: &[[f32; 4]; 4], jitter: (f32, f32), have_prev: bool) -> Vec<[f32; 2]> {
        let depth = self.depth(z);
        unsafe {
            let mut g = Gpu::new(self.dev.as_raw(), blobs()).expect("Gpu::new");
            self.run_vectors(&mut g, &depth, prev, cur, jitter, have_prev)
        }
    }

    /// The vectors `g` writes for the scene's depth and the two cameras.
    unsafe fn run_vectors(&self, g: &mut Gpu, depth: &ID3D11Texture2D, prev: &[[f32; 4]; 4], cur: &[[f32; 4]; 4], jitter: (f32, f32), have_prev: bool) -> Vec<[f32; 2]> {
        unsafe {
            assert!(g.ensure_targets(self.dev.as_raw(), SIZE));
            assert!(g.ensure_depth_view(self.dev.as_raw(), depth.as_raw(), depth_view_format(44).unwrap()));
            for (i, m) in [(g.cur, cur), (g.cur ^ 1, prev)] {
                let b = ID3D11Buffer::from_raw_borrowed(&g.matrices[i].0).unwrap();
                self.ctx.UpdateSubresource(b, 0, None, m.as_ptr().cast(), 0, 0);
            }
            assert!(g.prepare(self.ctx.as_raw(), jitter, have_prev));
            let t = ID3D11Texture2D::from_raw_borrowed(&g.motion.tex).unwrap();
            self.read(t, DXGI_FORMAT_R16G16_FLOAT).iter().map(|b| [half(u16::from_le_bytes([b[0], b[1]])), half(u16::from_le_bytes([b[2], b[3]]))]).collect()
        }
    }

    /// A white texture.
    fn white(&self) -> ID3D11ShaderResourceView {
        let t = self.texture(DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0, false);
        let (mut target, mut view) = (None, None);
        unsafe {
            self.dev.CreateRenderTargetView(&t, None, Some(&mut target)).unwrap();
            self.ctx.ClearRenderTargetView(&target.unwrap(), &[1.0; 4]);
            self.dev.CreateShaderResourceView(&t, None, Some(&mut view)).unwrap();
        }
        view.unwrap()
    }

    fn buffer<T>(&self, data: &[T], bind: D3D11_BIND_FLAG) -> ID3D11Buffer {
        let desc = D3D11_BUFFER_DESC { ByteWidth: std::mem::size_of_val(data) as u32, BindFlags: bind.0 as u32, ..Default::default() };
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), ..Default::default() };
        let mut b = None;
        unsafe { self.dev.CreateBuffer(&desc, Some(&init), Some(&mut b)).unwrap() };
        b.unwrap()
    }
}

fn half(h: u16) -> f32 {
    let (e, m) = (((h >> 10) & 0x1f) as i32, (h & 0x3ff) as f32);
    let v = if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
    if h >> 15 == 1 { -v } else { v }
}

/// The same motion in double precision, the plain way: pixel -> world with this frame's camera -> pixel with the last one's.
fn expected(px: f64, py: f64, z: f64, prev: &[[f64; 4]; 4], cur: &[[f64; 4]; 4]) -> [f64; 2] {
    let ndc = [px / W as f64 * 2.0 - 1.0, 1.0 - py / H as f64 * 2.0];
    let (a, b) = (1.0004808, -13.2963);
    let cw = b / (z - a);
    // Camera axes are orthogonal: world = at + sum(axis * coordinate).
    let axis = |r: &[f64; 4]| {
        let n = r[0] * r[0] + r[1] * r[1] + r[2] * r[2];
        ([r[0] / n, r[1] / n, r[2] / n], r[3])
    };
    let parts = [(axis(&cur[0]), ndc[0] * cw), (axis(&cur[1]), ndc[1] * cw), (axis(&cur[3]), cw)];
    let mut p = [0.0f64; 3];
    for ((v, t), c) in parts {
        for i in 0..3 {
            p[i] += v[i] * (c - t);
        }
    }
    let q = |r: &[f64; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3];
    let w = q(&prev[3]);
    [(q(&prev[0]) / w - ndc[0]) * 0.5 * W as f64, (q(&prev[1]) / w - ndc[1]) * -0.5 * H as f64]
}

#[test]
fn vectors_point_to_where_the_pixel_was() {
    let Some(r) = rig() else { return };
    let cur = camera(0.70, -0.20, [-3120.0, 410.0, 7239.0]);
    // Turned, moved, and both.
    for prev in [camera(0.68, -0.21, [-3120.0, 410.0, 7239.0]), camera(0.70, -0.20, [-3131.0, 408.0, 7225.0]), camera(0.71, -0.19, [-3110.0, 411.0, 7250.0])] {
        for (z, jitter) in [(0.95f32, (0.0, 0.0)), (0.998, (0.375, -0.25)), (1.0, (0.0, 0.0))] {
            let got = r.vectors(z, &rows(&prev), &rows(&cur), jitter, true);
            let z = (z as f64 * 16777215.0).round() / 16777215.0;
            for (x, y) in [(0u32, 0u32), (80, 45), (159, 89), (20, 70)] {
                let want = expected(x as f64 + 0.5 - jitter.0 as f64, y as f64 + 0.5 - jitter.1 as f64, z, &prev, &cur);
                let g = got[(y * W + x) as usize];
                let off = (g[0] as f64 - want[0]).hypot(g[1] as f64 - want[1]);
                assert!(off < 0.03, "z {z} at {x},{y}: {g:?}, expected {want:?}");
            }
        }
    }
}

#[test]
fn a_still_camera_or_a_first_frame_has_no_motion() {
    let Some(r) = rig() else { return };
    let a = rows(&camera(0.70, -0.20, [-3120.0, 410.0, 7239.0]));
    let b = rows(&camera(0.60, -0.10, [-3000.0, 400.0, 7000.0]));
    assert!(r.vectors(0.97, &a, &a, (0.3, 0.3), true).iter().all(|v| *v == [0.0, 0.0]));
    assert!(r.vectors(0.97, &b, &a, (0.0, 0.0), false).iter().all(|v| *v == [0.0, 0.0]));
}

#[test]
fn the_result_replaces_the_colour_and_keeps_the_material_mask() {
    let Some(r) = rig() else { return };
    let scene = r.texture(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0, false);
    unsafe {
        let g = Gpu::new(r.dev.as_raw(), blobs()).unwrap();
        let result = Picture::new(r.dev.as_raw(), SIZE, FMT_RGBA8).unwrap();
        let mut rtv = None;
        r.dev.CreateRenderTargetView(&scene, None, Some(&mut rtv)).unwrap();
        let rtv = rtv.unwrap();
        r.ctx.ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 0.4]);
        let texels = [[255u8, 128, 0, 255]; (W * H) as usize]; // RGBA
        r.ctx.UpdateSubresource(ID3D11Texture2D::from_raw_borrowed(&result.texture.0).unwrap(), 0, None, texels.as_ptr().cast(), W * 4, 0);
        result.put(r.ctx.as_raw(), &g, rtv.as_raw(), g.ps_store);
        assert!(r.read(&scene, DXGI_FORMAT_B8G8R8A8_UNORM).iter().all(|t| *t == [0, 128, 255, 102]), "BGRA, alpha untouched");
    }
}

// ---- characters --------------------------------------------------------------------------------------

/// A skinned vertex shader laid out like the engine's: camera and bones (three rows each, four apart) in buffer 0, more outputs than
/// the position. `LOOPED` adds the bones up in a loop, as some of the engine's do; `TEXTURED` weighs them with a texture (white here),
/// `ARRAYED` gathers them in an array first.
const SKIN_HLSL: &str = "
cbuffer C : register(b0) { float4 eye; float4 vp[4]; float4 uvm[2]; float4 bones[1024]; };
struct V { float3 pos : POSITION; uint4 bone : BLENDINDICES; float4 weight : BLENDWEIGHT; };
Texture2D pattern : register(t4); SamplerState smooth : register(s4);
struct O { float2 uv : TEXCOORD0; float dist : TEXCOORD1; float4 n : TEXCOORD2; float4 pos : SV_Position; };
O main(V v) {
    O o;
    float4 p = float4(v.pos, 1), x = 0, y = 0, z = 0;
#ifdef LOOPED
    uint n = uint(eye.w);
    [loop] for (uint i = 0; i < n; i++) { uint b = (v.bone.x + i) * 4; float w = i < 2 ? 0.5 : 0; x += bones[b] * w; y += bones[b + 1] * w; z += bones[b + 2] * w; }
#elif defined(ARRAYED)
    float4 rows[6];
    [loop] for (uint i = 0; i < 6; i++) rows[i] = bones[(i < 3 ? v.bone.x : v.bone.y) * 4 + i % 3];
    x = rows[0] * v.weight.x + rows[3] * v.weight.y;
    y = rows[1] * v.weight.x + rows[4] * v.weight.y;
    z = rows[2] * v.weight.x + rows[5] * v.weight.y;
#else
    uint4 b = v.bone * 4;
#ifdef TEXTURED
    v.weight *= pattern.SampleLevel(smooth, v.pos.xy, 0).x;
#endif
    x = bones[b.x] * v.weight.x + bones[b.y] * v.weight.y;
    y = bones[b.x + 1] * v.weight.x + bones[b.y + 1] * v.weight.y;
    z = bones[b.x + 2] * v.weight.x + bones[b.y + 2] * v.weight.y;
#endif
    float4 w = float4(dot(p, x), dot(p, y), dot(p, z), 1);
    o.uv = float2(dot(p, uvm[0]), dot(p, uvm[1]));
    o.dist = length(eye.xyz - w.xyz);
    o.n = float4(normalize(w.xyz - eye.xyz), o.dist);
    o.pos = float4(dot(w, vp[0]), dot(w, vp[1]), dot(w, vp[2]), dot(w, vp[3]));
    return o;
}";
/// A rigid object's shader, laid out like the engine's: the object's own matrix after the camera's.
const RIGID_HLSL: &str = "
cbuffer C : register(b0) { float4 eye; float4 vp[4]; float4 place[3]; float4 rest[4]; };
struct O { float2 uv : TEXCOORD0; float4 pos : SV_Position; };
O main(float3 pos : POSITION) {
    O o;
    float4 p = float4(pos, 1), w = float4(dot(p, place[0]), dot(p, place[1]), dot(p, place[2]), 1);
    o.uv = w.xy * rest[0].xy;
    o.pos = float4(dot(w, vp[0]), dot(w, vp[1]), dot(w, vp[2]), dot(w, vp[3]));
    return o;
}";
/// How the rigid object lies in its own space: its place turns it back to face the camera.
const TURN: [[f32; 3]; 3] = [[0.6, 0.0, 0.8], [0.48, 0.8, -0.36], [-0.64, 0.6, 0.48]];
/// How the card is animated.
#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    Bones,
    BonesInALoop,
    BonesAndATexture,
    BonesInAnArray,
    Place,
}
const EYE: [f64; 3] = [-3120.0, 410.0, 7239.0];
const FAR: f64 = 200.0;
const CB_ROWS: usize = 7 + 1024;

/// A character or an object (a flat card of 60 x 40 units, `FAR` in front of the camera) and what the engine has bound to draw it.
struct Actor<'a> {
    rig: &'a Rig,
    vs: ID3D11VertexShader,
    layout: ID3D11InputLayout,
    vertices: ID3D11Buffer,
    indices: ID3D11Buffer,
    constants: ID3D11Buffer,
    /// Of the vertex shader, in slot 4.
    pattern: Option<ID3D11ShaderResourceView>,
    by: By,
}

impl<'a> Actor<'a> {
    fn new(rig: &'a Rig, by: By) -> Actor<'a> {
        let hlsl = match by {
            By::Bones => SKIN_HLSL.to_string(),
            By::BonesInALoop => format!("#define LOOPED\n{SKIN_HLSL}"),
            By::BonesAndATexture => format!("#define TEXTURED\n{SKIN_HLSL}"),
            By::BonesInAnArray => format!("#define ARRAYED\n{SKIN_HLSL}"),
            By::Place => RIGID_HLSL.to_string(),
        };
        let code = shaders::compile(&hlsl, "main", "vs_5_0").unwrap();
        let element = |name: windows::core::PCSTR, format, at| D3D11_INPUT_ELEMENT_DESC { SemanticName: name, SemanticIndex: 0, Format: format, InputSlot: 0, AlignedByteOffset: at, InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, InstanceDataStepRate: 0 };
        let elements = &[
            element(windows::core::s!("POSITION"), DXGI_FORMAT_R32G32B32_FLOAT, 0),
            element(windows::core::s!("BLENDINDICES"), DXGI_FORMAT_R8G8B8A8_UINT, 12),
            element(windows::core::s!("BLENDWEIGHT"), DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
        ];
        let vertices: Vec<[u32; 8]> = [(-30.0f32, -20.0f32), (30.0, -20.0), (-30.0, 20.0), (30.0, 20.0)]
            .map(|(x, y)| if by == By::Place { [0, 1, 2].map(|i| x * TURN[0][i] + y * TURN[1][i]) } else { [x, y, 0.0] })
            .map(|[x, y, z]| [x.to_bits(), y.to_bits(), z.to_bits(), 0x0100, 0.5f32.to_bits(), 0.5f32.to_bits(), 0, 0])
            .to_vec();
        let (mut vs, mut layout) = (None, None);
        unsafe {
            rig.dev.CreateVertexShader(&code, None, Some(&mut vs)).unwrap();
            rig.dev.CreateInputLayout(if by == By::Place { &elements[..1] } else { elements }, &code, Some(&mut layout)).unwrap();
        }
        let vs = vs.unwrap();
        let hash = shaders::fnv1a32(&code);
        shaders::note(vs.as_raw() as usize, hash);
        objects::note_shader(hash, &code);
        Actor {
            rig,
            vs,
            layout: layout.unwrap(),
            vertices: rig.buffer(&vertices, D3D11_BIND_VERTEX_BUFFER),
            indices: rig.buffer(&[[0u16, 2], [1, 1], [2, 3]], D3D11_BIND_INDEX_BUFFER),
            constants: rig.buffer(&vec![[0f32; 4]; CB_ROWS], D3D11_BIND_CONSTANT_BUFFER),
            pattern: (by == By::BonesAndATexture).then(|| rig.white()),
            by,
        }
    }

    /// The engine draws it `by` away from its place, into the depth buffer `z`; the draw is seen.
    fn draw(&self, g: &mut Gpu, z: &ID3D11Texture2D, camera: &[[f32; 4]; 4], by: [f64; 3], jitter: (f32, f32)) {
        let mut cb = vec![[0f32; 4]; CB_ROWS];
        cb[0] = [EYE[0] as f32, EYE[1] as f32, EYE[2] as f32, 3.0];
        cb[1..5].copy_from_slice(camera);
        // Two bones that pull to either side: their mean is the place.
        let bones: &[(usize, f64)] = if self.by == By::Place { &[] } else { &[(0, -5.0), (1, 5.0)] };
        if self.by == By::Place {
            for (i, axis) in TURN.iter().enumerate() {
                cb[5 + i] = [axis[0], axis[1], axis[2], (EYE[i] + by[i] + if i == 2 { FAR } else { 0.0 }) as f32];
            }
        }
        for &(bone, side) in bones {
            let t = [EYE[0] + by[0] + side, EYE[1] + by[1], EYE[2] + FAR + by[2]];
            for i in 0..3 {
                let mut row = [0f32; 4];
                row[i] = 1.0;
                row[3] = t[i] as f32;
                cb[7 + 4 * bone + i] = row;
            }
        }
        let ctx = &self.rig.ctx;
        unsafe {
            ctx.UpdateSubresource(&self.constants, 0, None, cb.as_ptr().cast(), 0, 0);
            let desc = D3D11_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D24_UNORM_S8_UINT, ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut dsv = None;
            self.rig.dev.CreateDepthStencilView(z, Some(&desc), Some(&mut dsv)).unwrap();
            ctx.OMSetRenderTargets(None, dsv.as_ref());
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: jitter.0, TopLeftY: jitter.1, Width: W as f32, Height: H as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            ctx.IASetVertexBuffers(0, 1, Some(&Some(self.vertices.clone())), Some(&32), Some(&0));
            ctx.IASetIndexBuffer(&self.indices, DXGI_FORMAT_R16_UINT, 0);
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.VSSetShaderResources(4, Some(&[self.pattern.clone()]));
            ctx.PSSetShader(None, None);
            g.objects.note(self.rig.dev.as_raw(), ctx.as_raw(), (6, 0, 0));
            ctx.DrawIndexed(6, 0, 0);
            ctx.VSSetShaderResources(4, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }
    }

    /// The vectors of a frame in which the camera went from `prev` to `cur` and the character from `from` to `to`, over a background at
    /// depth `z`.
    fn vectors(&self, z: f32, (prev, cur): (&[[f32; 4]; 4], &[[f32; 4]; 4]), (from, to): ([f64; 3], [f64; 3]), jitter: (f32, f32)) -> (Vec<[f32; 2]>, (usize, usize)) {
        let rig = self.rig;
        let mut g = unsafe { Gpu::new(rig.dev.as_raw(), blobs()) }.expect("Gpu::new");
        self.draw(&mut g, &rig.depth(1.0), prev, from, (0.0, 0.0));
        g.objects.frame(true);
        let depth = rig.depth(z);
        self.draw(&mut g, &depth, cur, to, jitter);
        let out = unsafe { rig.run_vectors(&mut g, &depth, prev, cur, jitter, true) };
        (out, g.objects.counts)
    }
}

fn pixel(x: u32, y: u32) -> usize {
    (y * W + x) as usize
}

/// Where the point of the character seen at a pixel was in the last frame, in double precision.
fn expected_step(x: u32, y: u32, jitter: (f32, f32), prev: &[[f64; 4]; 4], step: [f64; 3]) -> [f64; 2] {
    let (px, py) = (x as f64 + 0.5 - jitter.0 as f64, y as f64 + 0.5 - jitter.1 as f64);
    let ndc = [px / W as f64 * 2.0 - 1.0, 1.0 - py / H as f64 * 2.0];
    let p = [EYE[0] + ndc[0] * FAR - step[0], EYE[1] + ndc[1] * FAR / ASPECT - step[1], EYE[2] + FAR - step[2]];
    let clip = |r: &[f64; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3];
    let w = clip(&prev[3]);
    [(clip(&prev[0]) / w + 1.0) / 2.0 * W as f64 - px, (1.0 - clip(&prev[1]) / w) / 2.0 * H as f64 - py]
}

#[test]
fn a_character_has_the_vectors_of_its_bones_and_the_ground_those_of_the_camera() {
    let Some(rig) = rig() else { return };
    // Wine's software renderer rounds a viewport that is moved by a part of a pixel, so the point seen is not quite the same one.
    for (by, jitter, within) in [(By::Bones, (0.0, 0.0), 0.01), (By::BonesInALoop, (0.0, 0.0), 0.01), (By::BonesAndATexture, (0.0, 0.0), 0.01), (By::BonesInAnArray, (0.0, 0.0), 0.01), (By::Bones, (0.25, -0.375), 0.03)] {
        let actor = Actor::new(&rig, by);
        let (prev, cur) = (camera(0.01, -0.004, [EYE[0] + 1.0, EYE[1], EYE[2] - 2.0]), camera(0.0, 0.0, EYE));
        let step = [3.0, -1.5, 0.0];
        let (v, counts) = actor.vectors(0.99, (&rows(&prev), &rows(&cur)), ([-step[0], -step[1], 0.0], [0.0; 3]), jitter);
        assert_eq!(counts, (1, 1));
        for (x, y) in [(80, 45), (70, 40), (90, 50), (72, 48)] {
            let (got, want) = (v[pixel(x, y)], expected_step(x, y, jitter, &prev, step));
            assert!((got[0] as f64 - want[0]).abs() < within && (got[1] as f64 - want[1]).abs() < within, "{by:?}, {jitter:?} ({x}, {y}): {got:?}, not {want:?}");
        }
        let only_camera = rig.vectors(0.99, &rows(&prev), &rows(&cur), jitter, true);
        for (x, y) in [(5, 5), (150, 80), (80, 5)] {
            assert_eq!(v[pixel(x, y)], only_camera[pixel(x, y)], "the ground at ({x}, {y})");
        }
    }
}

#[test]
fn a_hidden_or_a_wrongly_paired_character_leaves_the_vectors_alone() {
    let Some(rig) = rig() else { return };
    let actor = Actor::new(&rig, By::Bones);
    let still = rows(&camera(0.0, 0.0, EYE));
    let (hidden, _) = actor.vectors(0.5, (&still, &still), ([3.0, 0.0, 0.0], [0.0; 3]), (0.0, 0.0));
    assert!(hidden.iter().all(|v| *v == [0.0, 0.0]), "a wall in front of it");
    let (far, counts) = actor.vectors(0.99, (&still, &still), ([60.0, 0.0, 0.0], [0.0; 3]), (0.0, 0.0));
    assert_eq!(counts, (1, 1));
    assert!(far.iter().all(|v| *v == [0.0, 0.0]), "another one just like it, far away");
}

#[test]
fn drawing_the_characters_leaves_the_engine_s_buffers_bound() {
    let Some(rig) = rig() else { return };
    let actor = Actor::new(&rig, By::BonesAndATexture);
    let still = rows(&camera(0.0, 0.0, EYE));
    actor.vectors(0.99, (&still, &still), ([3.0, 0.0, 0.0], [0.0; 3]), (0.0, 0.0));
    unsafe {
        let (mut vb, mut stride, mut offset) = (None, 0, 0);
        rig.ctx.IAGetVertexBuffers(0, 1, Some(&mut vb), Some(&mut stride), Some(&mut offset));
        assert_eq!((vb, stride, offset), (Some(actor.vertices.clone()), 32, 0));
        let (mut ib, mut format, mut at) = (None, DXGI_FORMAT_UNKNOWN, 0);
        rig.ctx.IAGetIndexBuffer(Some(&mut ib), Some(&mut format), Some(&mut at));
        assert_eq!((ib, format, at), (Some(actor.indices.clone()), DXGI_FORMAT_R16_UINT, 0));
        let mut cbs = [None, None];
        rig.ctx.VSGetConstantBuffers(0, Some(&mut cbs));
        assert_eq!(cbs, [Some(actor.constants.clone()), None]);
        let mut textures = [None];
        rig.ctx.VSGetShaderResources(4, Some(&mut textures));
        assert_eq!(textures, [None], "the engine had taken it away");
    }
}

/// Frames of `actor` at the places `at` gives, until it is followed; false if it never is.
fn followed(actor: &Actor, g: &mut Gpu, at: impl Fn(u32) -> [f64; 3]) -> bool {
    let (rig, camera) = (actor.rig, rows(&camera(0.0, 0.0, EYE)));
    let depth = rig.depth(0.99);
    (0..60).any(|n| {
        actor.draw(g, &depth, &camera, at(n), (0.0, 0.0));
        unsafe { rig.run_vectors(g, &depth, &camera, &camera, (0.0, 0.0), true) };
        g.objects.frame(true);
        g.objects.counts.0 > 0
    })
}

#[test]
fn a_rigid_object_is_followed_only_when_it_moves() {
    let Some(rig) = rig() else { return };
    let actor = Actor::new(&rig, By::Place);
    let mut g = unsafe { Gpu::new(rig.dev.as_raw(), blobs()) }.expect("Gpu::new");
    assert!(!followed(&actor, &mut g, |_| [0.0; 3]), "scenery");
    assert!(followed(&actor, &mut g, |n| [n as f64 * 0.5, 0.0, 0.0]));

    let (prev, cur) = (camera(0.01, -0.004, [EYE[0] + 1.0, EYE[1], EYE[2] - 2.0]), camera(0.0, 0.0, EYE));
    let step = [3.0, -1.5, 0.0];
    actor.draw(&mut g, &rig.depth(1.0), &rows(&prev), [-step[0], -step[1], 0.0], (0.0, 0.0));
    g.objects.frame(true);
    let depth = rig.depth(0.99);
    actor.draw(&mut g, &depth, &rows(&cur), [0.0; 3], (0.0, 0.0));
    let v = unsafe { rig.run_vectors(&mut g, &depth, &rows(&prev), &rows(&cur), (0.0, 0.0), true) };
    assert_eq!(g.objects.counts, (1, 1));
    for (x, y) in [(80, 45), (70, 40), (90, 50)] {
        let (got, want) = (v[pixel(x, y)], expected_step(x, y, (0.0, 0.0), &prev, step));
        assert!((got[0] as f64 - want[0]).abs() < 0.01 && (got[1] as f64 - want[1]).abs() < 0.01, "({x}, {y}): {got:?}, not {want:?}");
    }
}

// ---- the last column and row ---------------------------------------------------------------------------

/// Every move of the sequence, and what it loses at the end.
#[test]
fn a_picture_moved_left_or_up_loses_its_last_column_or_row() {
    for (j, (column, row)) in [((0.25, 0.1), (false, false)), ((0.0, 0.0), (false, false)), ((-0.004, 0.1), (true, false)), ((0.25, -0.4), (false, true)), ((-0.25, -0.1), (true, true))] {
        assert_eq!(lost(j), (column, row), "{j:?}");
    }
}

impl Rig {
    /// A texture with `texel(x, y)` in each texel.
    fn filled(&self, format: DXGI_FORMAT, texel: impl Fn(u32, u32) -> [u8; 4]) -> ID3D11Texture2D {
        let data: Vec<[u8; 4]> = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).map(|(x, y)| texel(x, y)).collect();
        let t = self.texture(format, D3D11_BIND_SHADER_RESOURCE.0, false);
        unsafe { self.ctx.UpdateSubresource(&t, 0, None, data.as_ptr().cast(), W * 4, 0) };
        t
    }
}

#[test]
fn the_neighbour_fills_what_was_lost_and_nothing_else_changes() {
    let Some(r) = rig() else { return };
    let texel = |x: u32, y: u32| [x as u8, (x >> 8) as u8, y as u8, (y >> 8) as u8];
    let mut edges = Edges::default();
    for format in [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32_FLOAT] {
        for j in [(0.25, 0.1), (-0.25, 0.1), (0.25, -0.1), (-0.25, -0.1)] {
            let t = r.filled(format, texel);
            unsafe { edges.fill(r.dev.as_raw(), r.ctx.as_raw(), t.as_raw(), j) };
            let (column, row) = lost(j);
            let from = |v: u32, end: u32, lost: bool| if lost { v.min(end - 2) } else { v };
            for (i, got) in r.read(&t, format).iter().enumerate() {
                let (x, y) = (i as u32 % W, i as u32 / W);
                assert_eq!(*got, texel(from(x, W, column), from(y, H, row)), "{j:?} at {x}, {y}");
            }
        }
    }
}

#[test]
fn the_depth_of_what_was_lost_is_the_neighbours() {
    let Some(r) = rig() else { return };
    // The engine clears the depth to 1; the scene is at 0.5 and never got to the last column and row.
    let depth = r.filled(DXGI_FORMAT_R32_FLOAT, |x, y| if x == W - 1 || y == H - 1 { 1f32 } else { 0.5 }.to_le_bytes());
    let cur = rows(&camera(0.7, -0.2, [-3120.0, 410.0, 7239.0]));
    let mut g = unsafe { Gpu::new(r.dev.as_raw(), blobs()) }.expect("Gpu::new");
    for (j, far) in [((-0.25, -0.1), 0), ((-0.25, 0.1), W), ((0.25, -0.1), H), ((0.25, 0.1), W + H - 1)] {
        unsafe {
            assert!(g.ensure_targets(r.dev.as_raw(), SIZE));
            assert!(g.ensure_depth_view(r.dev.as_raw(), depth.as_raw(), depth_view_format(41).unwrap()));
            for m in &g.matrices {
                r.ctx.UpdateSubresource(ID3D11Buffer::from_raw_borrowed(&m.0).unwrap(), 0, None, cur.as_ptr().cast(), 0, 0);
            }
            assert!(g.prepare(r.ctx.as_raw(), j, true));
        }
        let got = r.read(unsafe { ID3D11Texture2D::from_raw_borrowed(&g.depth.tex) }.unwrap(), DXGI_FORMAT_R32_FLOAT);
        // Lost to the left: the last column has its neighbour's depth, but for the corner, whose neighbour in the row is as far.
        assert_eq!(got.iter().filter(|d| f32::from_le_bytes(**d) == 1.0).count() as u32, far, "{j:?}");
    }
}
