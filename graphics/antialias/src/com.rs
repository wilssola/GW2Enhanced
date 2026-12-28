//! Direct3D 11 and DXGI through their raw method tables: no binding crate is needed for the few calls this makes.

use std::ffi::c_void;

pub type Obj = *mut c_void;

/// Method table slots, counted from the `*Vtbl` structures of the Windows SDK 10.0.26100 (`d3d11.h`, `dxgi.h`, `dxgi1_2.h`).
pub mod vt {
    pub const QUERY_INTERFACE: usize = 0;
    pub const RELEASE: usize = 2;
    pub const DEV_CREATE_TEXTURE2D: usize = 5;
    pub const DEV_CREATE_SRV: usize = 7;
    pub const DEV_CREATE_RTV: usize = 9;
    pub const DEV_CREATE_PIXEL_SHADER: usize = 15;
    pub const DEV_CREATE_BLEND_STATE: usize = 20;
    pub const DEV_CREATE_RASTERIZER_STATE: usize = 22;
    pub const DEV_CREATE_QUERY: usize = 24;
    pub const DEV_GET_IMMEDIATE_CONTEXT: usize = 40;
    pub const DEV_CREATE_BUFFER: usize = 3;
    pub const DEV_CREATE_VERTEX_SHADER: usize = 12;
    pub const CTX_PS_SET_SRVS: usize = 8;
    pub const CTX_PS_SET_SHADER: usize = 9;
    pub const CTX_VS_SET_CBS: usize = 7;
    pub const CTX_VS_SET_SHADER: usize = 11;
    pub const CTX_MAP: usize = 14;
    pub const CTX_UNMAP: usize = 15;
    pub const CTX_PS_SET_CBS: usize = 16;
    pub const CTX_IA_SET_LAYOUT: usize = 17;
    pub const CTX_IA_SET_VBS: usize = 18;
    pub const CTX_IA_SET_IB: usize = 19;
    pub const CTX_GS_SET_SHADER: usize = 23;
    pub const CTX_IA_SET_TOPOLOGY: usize = 24;
    pub const CTX_VS_SET_SRVS: usize = 25;
    pub const CTX_VS_SET_SAMPLERS: usize = 26;
    pub const CTX_OM_SET_BLEND: usize = 35;
    pub const CTX_OM_SET_DEPTH: usize = 36;
    pub const CTX_RS_SET_STATE: usize = 43;
    pub const CTX_RS_SET_VIEWPORTS: usize = 44;
    pub const CTX_RS_SET_SCISSORS: usize = 45;
    pub const CTX_VS_GET_CBS: usize = 72;
    pub const CTX_PS_GET_SRVS: usize = 73;
    pub const CTX_PS_GET_SHADER: usize = 74;
    pub const CTX_VS_GET_SHADER: usize = 76;
    pub const CTX_PS_GET_CBS: usize = 77;
    pub const CTX_IA_GET_LAYOUT: usize = 78;
    pub const CTX_IA_GET_VBS: usize = 79;
    pub const CTX_IA_GET_IB: usize = 80;
    pub const CTX_GS_GET_SHADER: usize = 82;
    pub const CTX_IA_GET_TOPOLOGY: usize = 83;
    pub const CTX_VS_GET_SRVS: usize = 84;
    pub const CTX_VS_GET_SAMPLERS: usize = 85;
    pub const CTX_OM_GET_RTS: usize = 89;
    pub const CTX_OM_GET_BLEND: usize = 91;
    pub const CTX_OM_GET_DEPTH: usize = 92;
    pub const CTX_RS_GET_STATE: usize = 94;
    pub const CTX_RS_GET_VIEWPORTS: usize = 95;
    pub const CTX_RS_GET_SCISSORS: usize = 96;
    pub const CHILD_GET_DEVICE: usize = 3;
    pub const CTX_DRAW_INDEXED: usize = 12;
    pub const CTX_DRAW: usize = 13;
    pub const CTX_DRAW_INDEXED_INSTANCED: usize = 20;
    pub const CTX_DRAW_INSTANCED: usize = 21;
    pub const CTX_END: usize = 28;
    pub const CTX_GET_DATA: usize = 29;
    pub const CTX_OM_SET_RENDER_TARGETS: usize = 33;
    pub const CTX_OM_SET_RTS_AND_UAVS: usize = 34;
    pub const CTX_COPY_SUBRESOURCE_REGION: usize = 46;
    pub const CTX_COPY_RESOURCE: usize = 47;
    pub const VIEW_GET_RESOURCE: usize = 7;
    pub const VIEW_GET_DESC: usize = 8;
    pub const RES_GET_TYPE: usize = 7;
    pub const BUFFER_GET_DESC: usize = 10;
    pub const TEX2D_GET_DESC: usize = 10;
    pub const DXGI_DEVICE_GET_ADAPTER: usize = 7;
    pub const DXGI_OBJECT_GET_PARENT: usize = 6;
    pub const FACTORY_CREATE_SWAP_CHAIN: usize = 10;
    pub const SWAPCHAIN_GET_DESC: usize = 12;
    pub const DXGI_SUBOBJECT_GET_DEVICE: usize = 7;
    pub const FACTORY2_CREATE_SWAP_CHAIN_FOR_HWND: usize = 15;
    pub const SWAPCHAIN_PRESENT: usize = 8;
}

#[repr(C)]
pub struct Guid(u32, u16, u16, [u8; 8]);
const IID_DXGI_DEVICE: Guid = Guid(0x54ec77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);
pub const IID_DXGI_FACTORY: Guid = Guid(0x7b7166ec, 0x21c7, 0x44ae, [0xb2, 0x1a, 0xc9, 0xae, 0x32, 0x1a, 0xe3, 0x69]);
pub const IID_DXGI_FACTORY2: Guid = Guid(0x50c83a1c, 0xe072, 0x4c48, [0x87, 0xb0, 0x36, 0x30, 0xfa, 0x36, 0xa6, 0xd0]);
const IID_D3D11_DEVICE: Guid = Guid(0xdb6f6ddb, 0xac77, 0x4e88, [0x82, 0x53, 0x81, 0x9d, 0xf9, 0xbb, 0xf1, 0x40]);

const RESOURCE_TEXTURE2D: u32 = 3;

/// `D3D11_TEXTURE2D_DESC`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Tex2dDesc {
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    pub array: u32,
    pub format: u32,
    pub samples: u32,
    pub quality: u32,
    pub usage: u32,
    pub bind: u32,
    pub cpu: u32,
    pub misc: u32,
}

/// `D3D11_VIEWPORT`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub min_depth: f32,
    pub max_depth: f32,
}

/// Address of method `slot` of a live object.
pub unsafe fn vfn(obj: Obj, slot: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(slot) }
}

pub unsafe fn release(obj: Obj) {
    if !obj.is_null() {
        unsafe {
            let f: unsafe extern "system" fn(Obj) -> u32 = std::mem::transmute(vfn(obj, vt::RELEASE));
            f(obj);
        }
    }
}

/// A reference that is given back when it goes out of scope (null: none).
pub struct Owned(pub Obj);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { release(self.0) };
    }
}

/// `obj` as another interface; null when it does not have it.
pub unsafe fn query(obj: Obj, iid: &Guid) -> Owned {
    unsafe { get_by_iid(obj, vt::QUERY_INTERFACE, iid) }
}

/// Calls a method that takes an interface id and gives an object of it.
unsafe fn get_by_iid(obj: Obj, slot: usize, iid: &Guid) -> Owned {
    let mut out: Obj = std::ptr::null_mut();
    if !obj.is_null() {
        unsafe {
            let f: unsafe extern "system" fn(Obj, *const Guid, *mut Obj) -> i32 = std::mem::transmute(vfn(obj, slot));
            if f(obj, iid, &mut out) < 0 {
                out = std::ptr::null_mut();
            }
        }
    }
    Owned(out)
}

/// The `IDXGIAdapter` a device was made on.
pub unsafe fn adapter_of(device: Obj) -> Owned {
    unsafe {
        let dxgi = query(device, &IID_DXGI_DEVICE);
        let mut adapter: Obj = std::ptr::null_mut();
        if !dxgi.0.is_null() {
            let f: unsafe extern "system" fn(Obj, *mut Obj) -> i32 = std::mem::transmute(vfn(dxgi.0, vt::DXGI_DEVICE_GET_ADAPTER));
            if f(dxgi.0, &mut adapter) < 0 {
                adapter = std::ptr::null_mut();
            }
        }
        Owned(adapter)
    }
}

/// The DXGI factory behind a device.
pub unsafe fn factory_of(device: Obj) -> Owned {
    unsafe {
        let adapter = adapter_of(device);
        get_by_iid(adapter.0, vt::DXGI_OBJECT_GET_PARENT, &IID_DXGI_FACTORY)
    }
}

pub unsafe fn device_of_swapchain(sc: Obj) -> Owned {
    unsafe { get_by_iid(sc, vt::DXGI_SUBOBJECT_GET_DEVICE, &IID_D3D11_DEVICE) }
}

pub unsafe fn immediate_context_of(device: Obj) -> Owned {
    let mut ctx: Obj = std::ptr::null_mut();
    unsafe {
        let f: unsafe extern "system" fn(Obj, *mut Obj) = std::mem::transmute(vfn(device, vt::DEV_GET_IMMEDIATE_CONTEXT));
        f(device, &mut ctx);
    }
    Owned(ctx)
}

/// The device a context or a resource belongs to.
pub unsafe fn device_of(child: Obj) -> Owned {
    let mut device: Obj = std::ptr::null_mut();
    unsafe {
        let f: unsafe extern "system" fn(Obj, *mut Obj) = std::mem::transmute(vfn(child, vt::CHILD_GET_DEVICE));
        f(child, &mut device);
    }
    Owned(device)
}

/// Size of the picture a swap chain shows.
pub unsafe fn swapchain_size(sc: Obj) -> Option<(u32, u32)> {
    // DXGI_SWAP_CHAIN_DESC: 72 bytes, the width and the height first.
    let mut desc = [0u64; 9];
    let r = unsafe {
        let f: unsafe extern "system" fn(Obj, *mut u64) -> i32 = std::mem::transmute(vfn(sc, vt::SWAPCHAIN_GET_DESC));
        f(sc, desc.as_mut_ptr())
    };
    (r >= 0).then_some((desc[0] as u32, (desc[0] >> 32) as u32))
}

/// Bytes of a constant buffer (0 for none).
pub unsafe fn buffer_width(buffer: Obj) -> u32 {
    if buffer.is_null() {
        return 0;
    }
    let mut desc = [0u32; 6];
    unsafe {
        let f: unsafe extern "system" fn(Obj, *mut [u32; 6]) = std::mem::transmute(vfn(buffer, vt::BUFFER_GET_DESC));
        f(buffer, &mut desc);
    }
    desc[0]
}

/// Description of a resource, if it is a 2D texture.
pub unsafe fn describe(res: Obj) -> Option<Tex2dDesc> {
    if res.is_null() {
        return None;
    }
    unsafe {
        let mut kind = 0u32;
        let get_type: unsafe extern "system" fn(Obj, *mut u32) = std::mem::transmute(vfn(res, vt::RES_GET_TYPE));
        get_type(res, &mut kind);
        if kind != RESOURCE_TEXTURE2D {
            return None;
        }
        let mut d = Tex2dDesc::default();
        let get_desc: unsafe extern "system" fn(Obj, *mut Tex2dDesc) = std::mem::transmute(vfn(res, vt::TEX2D_GET_DESC));
        get_desc(res, &mut d);
        Some(d)
    }
}

/// The resource behind a view.
pub unsafe fn resource_of(view: Obj) -> Owned {
    let mut res: Obj = std::ptr::null_mut();
    if !view.is_null() {
        unsafe {
            let f: unsafe extern "system" fn(Obj, *mut Obj) = std::mem::transmute(vfn(view, vt::VIEW_GET_RESOURCE));
            f(view, &mut res);
        }
    }
    Owned(res)
}

/// The texture behind a view and its description.
pub unsafe fn texture_of(view: Obj) -> Option<(Owned, Tex2dDesc)> {
    let res = unsafe { resource_of(view) };
    unsafe { describe(res.0) }.map(|d| (res, d))
}

/// Size and format of what a view draws to: the view's own format counts (the texture may be typeless), and the size of its mip level.
/// All zero for no view and for what is not a 2D texture.
pub unsafe fn target_of(view: Obj, is_depth: bool) -> crate::frame::Target {
    let Some((_texture, d)) = (unsafe { texture_of(view) }) else { return Default::default() };
    // D3D11_RENDER_TARGET_VIEW_DESC { Format, ViewDimension, union }, D3D11_DEPTH_STENCIL_VIEW_DESC { Format, ViewDimension, Flags, union };
    // for a 2D texture and an array of them the union starts with the mip level.
    let mut v = [0u32; 8];
    unsafe {
        let f: unsafe extern "system" fn(Obj, *mut u32) = std::mem::transmute(vfn(view, vt::VIEW_GET_DESC));
        f(view, v.as_mut_ptr());
    }
    let (plain, array, union) = if is_depth { (3, 4, 3) } else { (4, 5, 2) };
    let mip = if v[1] == plain || v[1] == array { v[union].min(31) } else { 0 };
    crate::frame::Target { w: (d.width >> mip).max(1), h: (d.height >> mip).max(1), fmt: if v[0] != 0 { v[0] } else { d.format } }
}

/// A texture that is drawn to and read.
pub struct Canvas {
    pub tex: Obj,
    pub srv: Obj,
    pub rtv: Obj,
}

pub const NO_CANVAS: Canvas = Canvas { tex: std::ptr::null_mut(), srv: std::ptr::null_mut(), rtv: std::ptr::null_mut() };

pub type CreateViewFn = unsafe extern "system" fn(Obj, Obj, *const [u32; 6], *mut Obj) -> i32;
pub type CreateTextureFn = unsafe extern "system" fn(Obj, *const Tex2dDesc, *const c_void, *mut Obj) -> i32;

impl Canvas {
    pub unsafe fn new(device: Obj, (width, height): (u32, u32), format: u32) -> Option<Canvas> {
        let mut c = NO_CANVAS;
        let desc = Tex2dDesc { width, height, mips: 1, array: 1, format, samples: 1, bind: 0x28 /* SHADER_RESOURCE | RENDER_TARGET */, ..Default::default() };
        unsafe {
            let create: CreateTextureFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_TEXTURE2D));
            let create_srv: CreateViewFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_SRV));
            let create_rtv: CreateViewFn = std::mem::transmute(vfn(device, vt::DEV_CREATE_RTV));
            if create(device, &desc, std::ptr::null(), &mut c.tex) < 0 || create_srv(device, c.tex, &[format, 4, 0, 1, 0, 0], &mut c.srv) < 0 || create_rtv(device, c.tex, &[format, 4, 0, 0, 0, 0], &mut c.rtv) < 0 {
                c.free();
                return None;
            }
        }
        Some(c)
    }

    pub unsafe fn free(&mut self) {
        for o in [self.rtv, self.srv, self.tex] {
            unsafe { release(o) };
        }
        *self = NO_CANVAS;
    }
}

// ---- state guard ----

const MAX_VIEWPORTS: usize = 16;

/// Keeps the pipeline state this crate's passes change and puts it back on drop, giving back every reference the reads took.
/// NOT kept: hull, domain and compute shaders, class instances, and the pixel shader's textures from slot 2 on (the passes leave the
/// scratch slots they use empty).
pub struct StateGuard {
    ctx: Obj,
    rtvs: [Obj; 8],
    dsv: Obj,
    viewports: [Viewport; MAX_VIEWPORTS],
    n_viewports: u32,
    scissors: [[i32; 4]; MAX_VIEWPORTS],
    n_scissors: u32,
    rasterizer: Obj,
    blend: Obj,
    blend_factor: [f32; 4],
    sample_mask: u32,
    depth_stencil: Obj,
    stencil_ref: u32,
    vs: Obj,
    ps: Obj,
    gs: Obj,
    layout: Obj,
    topology: u32,
    srv0: Obj,
    srv1: Obj,
    cb0: Obj,
}

impl StateGuard {
    /// # Safety
    /// `ctx` must be a live `ID3D11DeviceContext`.
    pub unsafe fn save(ctx: Obj) -> StateGuard {
        let mut g = StateGuard {
            ctx,
            rtvs: [std::ptr::null_mut(); 8],
            dsv: std::ptr::null_mut(),
            viewports: [Viewport::default(); MAX_VIEWPORTS],
            n_viewports: MAX_VIEWPORTS as u32,
            scissors: [[0; 4]; MAX_VIEWPORTS],
            n_scissors: MAX_VIEWPORTS as u32,
            rasterizer: std::ptr::null_mut(),
            blend: std::ptr::null_mut(),
            blend_factor: [1.0; 4],
            sample_mask: 0xffff_ffff,
            depth_stencil: std::ptr::null_mut(),
            stencil_ref: 0,
            vs: std::ptr::null_mut(),
            ps: std::ptr::null_mut(),
            gs: std::ptr::null_mut(),
            layout: std::ptr::null_mut(),
            topology: 0,
            srv0: std::ptr::null_mut(),
            srv1: std::ptr::null_mut(),
            cb0: std::ptr::null_mut(),
        };
        unsafe {
            type F1 = unsafe extern "system" fn(Obj, *mut Obj);
            let f: unsafe extern "system" fn(Obj, u32, *mut Obj, *mut Obj) = std::mem::transmute(vfn(ctx, vt::CTX_OM_GET_RTS));
            f(ctx, 8, g.rtvs.as_mut_ptr(), &mut g.dsv);
            let f: unsafe extern "system" fn(Obj, *mut u32, *mut Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_GET_VIEWPORTS));
            f(ctx, &mut g.n_viewports, g.viewports.as_mut_ptr());
            g.n_viewports = g.n_viewports.min(MAX_VIEWPORTS as u32);
            let f: unsafe extern "system" fn(Obj, *mut u32, *mut [i32; 4]) = std::mem::transmute(vfn(ctx, vt::CTX_RS_GET_SCISSORS));
            f(ctx, &mut g.n_scissors, g.scissors.as_mut_ptr());
            g.n_scissors = g.n_scissors.min(MAX_VIEWPORTS as u32);
            let f: F1 = std::mem::transmute(vfn(ctx, vt::CTX_RS_GET_STATE));
            f(ctx, &mut g.rasterizer);
            let f: unsafe extern "system" fn(Obj, *mut Obj, *mut f32, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_OM_GET_BLEND));
            f(ctx, &mut g.blend, g.blend_factor.as_mut_ptr(), &mut g.sample_mask);
            let f: unsafe extern "system" fn(Obj, *mut Obj, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_OM_GET_DEPTH));
            f(ctx, &mut g.depth_stencil, &mut g.stencil_ref);
            type GetShader = unsafe extern "system" fn(Obj, *mut Obj, *mut Obj, *mut u32);
            let f: GetShader = std::mem::transmute(vfn(ctx, vt::CTX_VS_GET_SHADER));
            f(ctx, &mut g.vs, std::ptr::null_mut(), std::ptr::null_mut());
            let f: GetShader = std::mem::transmute(vfn(ctx, vt::CTX_PS_GET_SHADER));
            f(ctx, &mut g.ps, std::ptr::null_mut(), std::ptr::null_mut());
            let f: GetShader = std::mem::transmute(vfn(ctx, vt::CTX_GS_GET_SHADER));
            f(ctx, &mut g.gs, std::ptr::null_mut(), std::ptr::null_mut());
            let f: F1 = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_LAYOUT));
            f(ctx, &mut g.layout);
            let f: unsafe extern "system" fn(Obj, *mut u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_GET_TOPOLOGY));
            f(ctx, &mut g.topology);
            type GetSlot0 = unsafe extern "system" fn(Obj, u32, u32, *mut Obj);
            let f: GetSlot0 = std::mem::transmute(vfn(ctx, vt::CTX_PS_GET_SRVS));
            f(ctx, 0, 1, &mut g.srv0);
            f(ctx, 1, 1, &mut g.srv1);
            let f: GetSlot0 = std::mem::transmute(vfn(ctx, vt::CTX_PS_GET_CBS));
            f(ctx, 0, 1, &mut g.cb0);
        }
        g
    }
}

impl Drop for StateGuard {
    fn drop(&mut self) {
        let ctx = self.ctx;
        unsafe {
            let f: unsafe extern "system" fn(Obj, u32, *const Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_OM_SET_RENDER_TARGETS));
            f(ctx, 8, self.rtvs.as_ptr(), self.dsv);
            let f: unsafe extern "system" fn(Obj, u32, *const Viewport) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_VIEWPORTS));
            f(ctx, self.n_viewports, self.viewports.as_ptr());
            let f: unsafe extern "system" fn(Obj, u32, *const [i32; 4]) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_SCISSORS));
            f(ctx, self.n_scissors, self.scissors.as_ptr());
            let f: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_RS_SET_STATE));
            f(ctx, self.rasterizer);
            let f: unsafe extern "system" fn(Obj, Obj, *const f32, u32) = std::mem::transmute(vfn(ctx, vt::CTX_OM_SET_BLEND));
            f(ctx, self.blend, self.blend_factor.as_ptr(), self.sample_mask);
            let f: unsafe extern "system" fn(Obj, Obj, u32) = std::mem::transmute(vfn(ctx, vt::CTX_OM_SET_DEPTH));
            f(ctx, self.depth_stencil, self.stencil_ref);
            type SetShader = unsafe extern "system" fn(Obj, Obj, *const Obj, u32);
            let f: SetShader = std::mem::transmute(vfn(ctx, vt::CTX_VS_SET_SHADER));
            f(ctx, self.vs, std::ptr::null(), 0);
            let f: SetShader = std::mem::transmute(vfn(ctx, vt::CTX_PS_SET_SHADER));
            f(ctx, self.ps, std::ptr::null(), 0);
            let f: SetShader = std::mem::transmute(vfn(ctx, vt::CTX_GS_SET_SHADER));
            f(ctx, self.gs, std::ptr::null(), 0);
            let f: unsafe extern "system" fn(Obj, Obj) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_LAYOUT));
            f(ctx, self.layout);
            let f: unsafe extern "system" fn(Obj, u32) = std::mem::transmute(vfn(ctx, vt::CTX_IA_SET_TOPOLOGY));
            f(ctx, self.topology);
            type SetSlot0 = unsafe extern "system" fn(Obj, u32, u32, *const Obj);
            let f: SetSlot0 = std::mem::transmute(vfn(ctx, vt::CTX_PS_SET_SRVS));
            f(ctx, 0, 1, &self.srv0);
            f(ctx, 1, 1, &self.srv1);
            let f: SetSlot0 = std::mem::transmute(vfn(ctx, vt::CTX_PS_SET_CBS));
            f(ctx, 0, 1, &self.cb0);
            for o in self.rtvs.iter().copied().chain([self.dsv, self.rasterizer, self.blend, self.depth_stencil, self.vs, self.ps, self.gs, self.layout, self.srv0, self.srv1, self.cb0]) {
                release(o);
            }
        }
    }
}


