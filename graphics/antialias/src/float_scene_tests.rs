//! Tests of the passes of a float scene, on a software Direct3D device (no NVIDIA code runs here).

use super::*;
use crate::com::{describe, immediate_context_of};
use crate::scene::compile_blobs;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::core::Interface;

const SIZE: (u32, u32) = (16, 8);
/// A picture of the scene's own size.
const SHAPE: Shape = Shape { scene: SIZE, output: SIZE, hdr: true, quality: 5 };

fn device() -> Option<ID3D11Device> {
    let mut dev = None;
    let r = unsafe { D3D11CreateDevice(None::<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&mut dev), None, None) };
    if r.is_err() {
        println!("skipped: WARP device creation failed: {r:?}");
    }
    dev
}

/// The texels of a `FMT_RGBA16F` texture.
fn read(dev: &ID3D11Device, texture: Obj) -> Vec<[f32; 4]> {
    let half = |h: u16| {
        let (e, m) = (((h >> 10) & 0x1f) as i32, (h & 0x3ff) as f32);
        let v = if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
        if h >> 15 == 1 { -v } else { v }
    };
    unsafe {
        let from = ID3D11Texture2D::from_raw_borrowed(&texture).unwrap();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        from.GetDesc(&mut desc);
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let mut to = None;
        dev.CreateTexture2D(&desc, None, Some(&mut to)).unwrap();
        let (to, ctx) = (to.unwrap(), dev.GetImmediateContext().unwrap());
        ctx.CopyResource(&to, from);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&to, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let texels = (0..SIZE.1).flat_map(|y| (0..SIZE.0).map(move |x| (x, y))).map(|(x, y)| (*((m.pData as *const u8).add((y * m.RowPitch + x * 8) as usize) as *const [u16; 4])).map(half)).collect();
        ctx.Unmap(&to, 0);
        texels
    }
}

fn near(got: &[[f32; 4]], want: [f32; 4]) {
    assert_eq!(got.len(), (SIZE.0 * SIZE.1) as usize);
    for t in got {
        assert!(t.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "{t:?}, not {want:?}");
    }
}

#[test]
fn the_scene_goes_in_as_linear_light_and_comes_back_encoded_with_its_alpha() {
    let Some(dev) = device() else { return };
    compile();
    let raw = dev.as_raw();
    unsafe {
        let ctx = immediate_context_of(raw);
        let g = Gpu::new(raw, &compile_blobs().unwrap()).unwrap();
        let mut slot = None;
        let f = FloatScene::ensure(&mut slot, raw, SHAPE).unwrap();
        let scene = Canvas::new(raw, SIZE, FMT_RGBA16F).unwrap();
        let clear = |view: Obj, c: [f32; 4]| dev.GetImmediateContext().unwrap().ClearRenderTargetView(ID3D11RenderTargetView::from_raw_borrowed(&view).unwrap(), &c);

        clear(scene.rtv, [0.5, 1.0, 2.0, 0.4]);
        f.decode(ctx.0, &g, scene.tex).unwrap();
        near(&read(&dev, f.linear.tex), [0.25, 1.0, 4.0, 1.0]);

        // What NVIDIA's library would have written: brighter than white stays.
        let texel = [0.25f32, 1.0, 9.0, 0.0].map(|v| if v == 0.0 { 0 } else { (((v.log2().floor() as i32 + 15) as u16) << 10) | ((v / 2f32.powf(v.log2().floor()) - 1.0) * 1024.0) as u16 });
        let texels = [texel; (SIZE.0 * SIZE.1) as usize];
        dev.GetImmediateContext().unwrap().UpdateSubresource(ID3D11Texture2D::from_raw_borrowed(&f.result.texture.0).unwrap(), 0, None, texels.as_ptr().cast(), SIZE.0 * 8, 0);
        f.result.put(ctx.0, &g, scene.rtv, f.ps_encode.0);
        near(&read(&dev, scene.tex), [0.5, 1.0, 3.0, 0.4]);

        let same: *const FloatScene = f;
        assert!(std::ptr::eq(FloatScene::ensure(&mut slot, raw, SHAPE).unwrap(), same));
        let other = FloatScene::ensure(&mut slot, raw, Shape { scene: (8, 4), ..SHAPE }).unwrap();
        let sizes = [other.linear.tex, other.result.texture.0].map(|t| describe(t).map(|d| (d.width, d.height)));
        assert_eq!(sizes, [Some((8, 4)), Some(SIZE)], "made anew for a smaller scene, whose picture is larger");
        let mut scene = scene;
        scene.free();
    }
}

#[test]
fn only_a_float_scene_is_taken_for_the_engine_s_own() {
    let t = |fmt| Target { w: 2560, h: 1440, fmt };
    assert_eq!(as_plain(t(FMT_RGBA16F)), t(FMT_BGRA8));
    for fmt in [0, FMT_BGRA8, crate::frame::FMT_R32_FLOAT] {
        assert_eq!(as_plain(t(fmt)), t(fmt));
    }
}
