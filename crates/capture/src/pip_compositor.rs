use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use screenrec_core::config::{WebcamConfig, WebcamPosition, WebcamShape};
use screenrec_core::error::{AppError, AppResult};
use windows::core::*;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::d3d11::D3D11Context;
use crate::webcam::WebcamFrame;

/// Short freshness threshold (150 ms): frames newer than this are considered live.
pub const DEFAULT_FRESHNESS_WINDOW_MS: f64 = 150.0;
/// Stall / disconnection timeout (500 ms): frames older than this hide the overlay cleanly.
pub const DEFAULT_STALL_TIMEOUT_MS: f64 = 500.0;
/// Bounded output texture pool size tuned for 60 FPS async Hardware MFT surface retention.
pub const DEFAULT_OUTPUT_POOL_SIZE: usize = 8;

/// HLSL source for both full-screen aspect-preserving scaling blit and PiP overlay composition
const COMPOSITOR_HLSL: &str = r#"
cbuffer OverlayConstants : register(b0) {
    float2 u_resolution;      // Overlay viewport dimensions (px)
    float  u_shape_mode;      // 0.0 = Circle, 1.0 = RoundedRect
    float  u_corner_radius;   // Corner radius in px
    float  u_mirror;          // 1.0 = Flip horizontal, 0.0 = Normal
    float  u_pad0;            // Padding
    float2 u_uv_min;          // Aspect ratio crop min UV
    float2 u_uv_max;          // Aspect ratio crop max UV
    float  u_border_width;    // Border thickness (px)
    float  u_pad1;            // Padding
    float4 u_border_color;    // Subtle border color
};

Texture2D g_Texture : register(t0);
SamplerState g_SamplerState : register(s0);

struct VS_INPUT {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD0;
};

struct PS_INPUT {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

// Blit Vertex Shader: renders a quad in NDC
PS_INPUT VSBlit(VS_INPUT input) {
    PS_INPUT output;
    output.pos = float4(input.pos, 0.0, 1.0);
    output.uv = input.uv;
    return output;
}

// Blit Pixel Shader: bilinear scaling of desktop source texture
float4 PSBlit(PS_INPUT input) : SV_TARGET {
    return g_Texture.Sample(g_SamplerState, input.uv);
}

// PiP Overlay Vertex Shader: positions quad in viewport
PS_INPUT VSOverlay(VS_INPUT input) {
    PS_INPUT output;
    output.pos = float4(input.pos, 0.0, 1.0);
    output.uv = input.uv;
    return output;
}

// Signed distance function for rounded box
float sdRoundedBox(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + float2(r, r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

// PiP Overlay Pixel Shader: shape masking, aspect-ratio crop, border & anti-aliasing
float4 PSOverlay(PS_INPUT input) : SV_TARGET {
    float2 pixel_pos = input.uv * u_resolution;
    float dist = 0.0;
    if (u_shape_mode < 0.5) {
        // Circle mode: distance from center in pixel coordinates
        float2 center = u_resolution * 0.5;
        float radius = min(u_resolution.x, u_resolution.y) * 0.5;
        dist = length(pixel_pos - center) - radius;
    } else {
        // Rounded rectangle mode
        float2 half_size = u_resolution * 0.5;
        float2 p = pixel_pos - half_size;
        dist = sdRoundedBox(p, half_size, u_corner_radius);
    }

    // Anti-aliased outer edge coverage
    float alpha = 1.0 - smoothstep(-0.75, 0.75, dist);
    if (alpha <= 0.0) {
        discard;
    }

    // Apply mirroring if requested
    float2 uv = input.uv;
    if (u_mirror > 0.5) {
        uv.x = 1.0 - uv.x;
    }

    // Map unit quad UV to cropped aspect ratio UV sub-rectangle
    float2 mapped_uv = lerp(u_uv_min, u_uv_max, uv);
    float4 cam_color = g_Texture.Sample(g_SamplerState, mapped_uv);

    // Subtle anti-aliased border for contrast against dark/light desktops
    if (u_border_width > 0.0) {
        float border_mask = 1.0 - smoothstep(0.0, 1.0, abs(dist + u_border_width * 0.5) - u_border_width * 0.5);
        cam_color = lerp(cam_color, u_border_color, border_mask * u_border_color.a);
    }

    return float4(cam_color.rgb, alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct OverlayConstants {
    resolution: [f32; 2],
    shape_mode: f32,
    corner_radius: f32,
    mirror: f32,
    _pad0: f32,
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    border_width: f32,
    _pad1: f32,
    border_color: [f32; 4],
}

/// Classification of the webcam frame freshness at composition time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFreshnessStatus {
    Disabled,
    Unavailable,
    /// Sample age is within the short live-freshness threshold (<= 150 ms).
    Fresh,
    /// Sample age exceeded the short freshness window (> 150 ms) but is within the stall timeout (<= 500 ms).
    HeldRecent,
    /// Sample age exceeded the stall/disconnection timeout (> 500 ms); overlay omitted.
    StaleTimedOut,
}

/// Performance and resource tracking telemetry for PipCompositor.
#[derive(Debug, Clone, Default)]
pub struct PipCompositorStats {
    pub frames_composited: u64,
    pub webcam_uploads: u64,
    pub webcam_upload_skips_unchanged: u64,
    pub fresh_overlay_frames: u64,
    pub held_recent_overlay_frames: u64,
    pub stale_timeout_skips: u64,
    pub unavailable_camera_skips: u64,
    pub unavailable_output_textures: u64,
    pub composition_failures: u64,
    pub peak_pool_occupancy: usize,
    pub max_slot_retention_ms: f64,
    pub pool_total_acquires: u64,
    pub pool_contended_acquires: u64,
    pub pool_wait_ms_sum: f64,
    pub max_pool_wait_ms: f64,
    pub pool_exhaustion_mf_retained: u64,
    pub pool_exhaustion_gpu_pending: u64,
    pub pool_total_retries: u64,
    pub pool_max_attempts: u32,
    pub pool_max_single_sleep_ms: f64,
    pub pool_timed_out_max_wait_ms: f64,
    pub last_upload_ms: f64,
    pub last_desktop_gpu_ms: f64,
    pub last_overlay_gpu_ms: f64,
    pub total_vram_bytes: u64,
    pub last_webcam_age_ms: Option<f64>,
    pub last_freshness_status: Option<FrameFreshnessStatus>,
}

struct PoolLeaseGuard {
    in_use_flag: Arc<AtomicBool>,
    acquired_at: Instant,
    max_retention_us: Arc<AtomicU64>,
}

impl Drop for PoolLeaseGuard {
    fn drop(&mut self) {
        let elapsed_us = self.acquired_at.elapsed().as_micros() as u64;
        self.max_retention_us.fetch_max(elapsed_us, Ordering::Relaxed);
        self.in_use_flag.store(false, Ordering::Release);
    }
}

/// An owned, ref-counted lease on an output texture from the pool.
///
/// Pool slot reuse enforces a three-layer contract without polling COM AddRef/Release counts:
/// 1. **Compositor lease & Media Foundation buffer lifetime (`in_use` via `PoolLeaseGuard`)**:
///    `OutputFrameLease::to_com_lease()` clones `Arc<PoolLeaseGuard>` into a standard COM `IUnknown`
///    object attached to `MFCreateDXGISurfaceBuffer` via `IMFDXGIBuffer::SetUnknown`. While any
///    Rust holder or MF `IMFMediaBuffer` / async MFT sample retains that buffer, `PoolLeaseGuard`
///    stays alive and `in_use` remains `true`.
/// 2. **Compositor GPU command completion (`D3D11_QUERY_EVENT`)**: Confirms that all preceding
///    D3D11 commands submitted on `PipCompositor`'s immediate context for this slot finished on GPU.
///    (Note: `D3D11_QUERY_EVENT` does NOT by itself track async Media Foundation MFT consumption;
///    that is handled by layer 1.)
#[derive(Clone)]
pub struct OutputFrameLease {
    texture: ID3D11Texture2D,
    _guard: Arc<PoolLeaseGuard>,
    pub pool_index: usize,
}

#[repr(C)]
struct ComPoolLeaseHolder {
    vtbl: *const windows::core::IUnknown_Vtbl,
    ref_count: std::sync::atomic::AtomicU32,
    _guard: Arc<PoolLeaseGuard>,
}

unsafe extern "system" fn pool_lease_qi(
    this: *mut core::ffi::c_void,
    iid: *const windows::core::GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() || iid.is_null() {
        return HRESULT(-2147467261); // E_POINTER
    }
    if *iid == <windows::core::IUnknown as Interface>::IID {
        *ppv = this;
        pool_lease_addref(this);
        HRESULT(0)
    } else {
        *ppv = std::ptr::null_mut();
        HRESULT(-2147467262) // E_NOINTERFACE
    }
}

unsafe extern "system" fn pool_lease_addref(this: *mut core::ffi::c_void) -> u32 {
    let obj = &*(this as *const ComPoolLeaseHolder);
    obj.ref_count
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        + 1
}

unsafe extern "system" fn pool_lease_release(this: *mut core::ffi::c_void) -> u32 {
    let obj = &*(this as *const ComPoolLeaseHolder);
    let prev = obj
        .ref_count
        .fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        drop(Box::from_raw(this as *mut ComPoolLeaseHolder));
    }
    prev - 1
}

static POOL_LEASE_VTBL: windows::core::IUnknown_Vtbl = windows::core::IUnknown_Vtbl {
    QueryInterface: pool_lease_qi,
    AddRef: pool_lease_addref,
    Release: pool_lease_release,
};

impl OutputFrameLease {
    /// Wrap a strong clone of this slot's `PoolLeaseGuard` inside a standard COM `IUnknown`
    /// object suitable for `IMFDXGIBuffer::SetUnknown`.
    ///
    /// While Media Foundation holds the DXGI surface buffer, the pool slot remains marked
    /// `in_use = true` and cannot be overwritten.
    pub fn to_com_lease(&self) -> windows::core::IUnknown {
        let holder = Box::new(ComPoolLeaseHolder {
            vtbl: &POOL_LEASE_VTBL,
            ref_count: std::sync::atomic::AtomicU32::new(1),
            _guard: Arc::clone(&self._guard),
        });
        unsafe { windows::core::IUnknown::from_raw(Box::into_raw(holder) as *mut core::ffi::c_void) }
    }
}

impl Deref for OutputFrameLease {
    type Target = ID3D11Texture2D;
    fn deref(&self) -> &Self::Target {
        &self.texture
    }
}

struct PoolSlot {
    texture: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    in_use: Arc<AtomicBool>,
    query: ID3D11Query,
    has_pending_gpu_work: bool,
}

impl PoolSlot {
    fn is_lease_idle(&self) -> bool {
        !self.in_use.load(Ordering::Acquire)
    }
}

/// Raw D3D11 GetData call preserving S_OK (0) vs S_FALSE (1), because windows-rs .ok()
/// treats S_FALSE as Ok(()).
unsafe fn raw_get_query_data<T>(
    context: &ID3D11DeviceContext,
    query: &ID3D11Query,
    out: &mut T,
    flags: u32,
) -> HRESULT {
    let async_obj: ID3D11Asynchronous = match query.cast() {
        Ok(a) => a,
        Err(e) => return e.code(),
    };
    (Interface::vtable(context).GetData)(
        Interface::as_raw(context),
        Interface::as_raw(&async_obj),
        out as *mut T as *mut core::ffi::c_void,
        std::mem::size_of::<T>() as u32,
        flags,
    )
}

/// Bounded output texture pool with explicit ownership tracking and GPU command fence verification.
pub struct OutputTexturePool {
    slots: Vec<PoolSlot>,
    width: u32,
    height: u32,
    next_index: usize,
    peak_occupancy: usize,
    max_retention_us: Arc<AtomicU64>,
    total_acquires: u64,
    contended_acquires: u64,
    wait_us_sum: u64,
    max_wait_us: u64,
    exhaustion_mf_retained: u64,
    exhaustion_gpu_pending: u64,
    total_retries: u64,
    max_attempts: u32,
    max_single_sleep_us: u64,
    timed_out_max_wait_us: u64,
}

impl OutputTexturePool {
    pub fn new(device: &ID3D11Device, width: u32, height: u32, count: usize) -> AppResult<Self> {
        let mut slots = Vec::with_capacity(count);

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let query_desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };

        for i in 0..count {
            let mut texture = None;
            let mut rtv = None;
            let mut query = None;

            unsafe {
                device
                    .CreateTexture2D(&tex_desc, None, Some(&mut texture))
                    .map_err(|e| AppError::Display(format!("Failed to create pool texture #{}: {:?}", i, e)))?;
                let texture = texture.unwrap();

                device
                    .CreateRenderTargetView(&texture, None, Some(&mut rtv))
                    .map_err(|e| AppError::Display(format!("Failed to create pool RTV #{}: {:?}", i, e)))?;
                let rtv = rtv.unwrap();

                device
                    .CreateQuery(&query_desc, Some(&mut query))
                    .map_err(|e| AppError::Display(format!("Failed to create pool event query #{}: {:?}", i, e)))?;
                let query = query.unwrap();

                slots.push(PoolSlot {
                    texture,
                    rtv,
                    in_use: Arc::new(AtomicBool::new(false)),
                    query,
                    has_pending_gpu_work: false,
                });
            }
        }

        Ok(Self {
            slots,
            width,
            height,
            next_index: 0,
            peak_occupancy: 0,
            max_retention_us: Arc::new(AtomicU64::new(0)),
            total_acquires: 0,
            contended_acquires: 0,
            wait_us_sum: 0,
            max_wait_us: 0,
            exhaustion_mf_retained: 0,
            exhaustion_gpu_pending: 0,
            total_retries: 0,
            max_attempts: 0,
            max_single_sleep_us: 0,
            timed_out_max_wait_us: 0,
        })
    }

    /// Acquire an available texture slot from the pool.
    /// Ensures that:
    ///   1. No Rust `OutputFrameLease` or Media Foundation `IMFDXGIBuffer::SetUnknown` COM lease
    ///      holder remains alive for this slot (`!in_use`), and
    ///   2. `PipCompositor`'s preceding GPU rendering commands on its immediate context for this
    ///      slot have completed (`D3D11_QUERY_EVENT` == `S_OK`, `signaled != 0`).
    ///      (Encoder MFT consumption lifetime is tracked by layer 1 via `to_com_lease()`.)
    pub fn acquire(
        &mut self,
        context: &ID3D11DeviceContext,
        max_wait: Duration,
    ) -> AppResult<(OutputFrameLease, ID3D11RenderTargetView, ID3D11Query)> {
        let start = Instant::now();
        let total_slots = self.slots.len();
        self.total_acquires += 1;
        let mut contended = false;
        let mut attempts: u32 = 0;

        loop {
            attempts += 1;
            if attempts > self.max_attempts {
                self.max_attempts = attempts;
            }
            for i in 0..total_slots {
                let idx = (self.next_index + i) % total_slots;
                let slot = &self.slots[idx];

                // 1. Check Rust + MF IMFDXGIBuffer::SetUnknown lease guard
                if slot.is_lease_idle() {
                    // 2. Check if compositor's preceding D3D11 GPU commands on this slot finished
                    let mut is_gpu_done = true;
                    if slot.has_pending_gpu_work {
                        unsafe {
                            let mut signaled: u32 = 0;
                            let hr = raw_get_query_data(context, &slot.query, &mut signaled, 0);
                            if hr != HRESULT(0) || signaled == 0 {
                                is_gpu_done = false;
                            }
                        }
                    }

                    if is_gpu_done {
                        let waited_us = start.elapsed().as_micros() as u64;
                        if contended {
                            self.contended_acquires += 1;
                            self.wait_us_sum += waited_us;
                            if waited_us > self.max_wait_us {
                                self.max_wait_us = waited_us;
                            }
                        }

                        slot.in_use.store(true, Ordering::Release);
                        self.next_index = (idx + 1) % total_slots;

                        let lease = OutputFrameLease {
                            texture: slot.texture.clone(),
                            _guard: Arc::new(PoolLeaseGuard {
                                in_use_flag: slot.in_use.clone(),
                                acquired_at: Instant::now(),
                                max_retention_us: self.max_retention_us.clone(),
                            }),
                            pool_index: idx,
                        };

                        let rtv = slot.rtv.clone();
                        let query = slot.query.clone();

                        let occ = self.occupied_count();
                        if occ > self.peak_occupancy {
                            self.peak_occupancy = occ;
                        }

                        return Ok((lease, rtv, query));
                    }
                }
            }

            let elapsed = start.elapsed();
            if elapsed >= max_wait {
                self.peak_occupancy = total_slots;
                let elapsed_us = elapsed.as_micros() as u64;
                if elapsed_us > self.timed_out_max_wait_us {
                    self.timed_out_max_wait_us = elapsed_us;
                }
                if self.slots.iter().any(|s| s.in_use.load(Ordering::Acquire)) {
                    self.exhaustion_mf_retained += 1;
                } else {
                    self.exhaustion_gpu_pending += 1;
                }
                break;
            }
            contended = true;
            self.total_retries += 1;
            if attempts <= 3 {
                // Yield briefly before sleeping so sub-millisecond MFT releases don't hit
                // Windows' ~15.6ms default sleep granularity and overshoot max_wait.
                std::thread::yield_now();
            } else {
                let sleep_t0 = Instant::now();
                std::thread::sleep(Duration::from_millis(1));
                let sleep_us = sleep_t0.elapsed().as_micros() as u64;
                if sleep_us > self.max_single_sleep_us {
                    self.max_single_sleep_us = sleep_us;
                }
            }
        }

        Err(AppError::Display(format!(
            "Output texture pool exhausted: all {} textures are retained by the downstream encoder",
            self.slots.len()
        )))
    }

    pub fn mark_gpu_work_submitted(&mut self, pool_index: usize) {
        if let Some(slot) = self.slots.get_mut(pool_index) {
            slot.has_pending_gpu_work = true;
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn peak_occupancy(&self) -> usize {
        self.peak_occupancy
    }

    pub fn max_lease_retention_ms(&self) -> f64 {
        self.max_retention_us.load(Ordering::Relaxed) as f64 / 1000.0
    }

    pub fn sync_pool_stats(&self, dst: &mut PipCompositorStats) {
        dst.pool_total_acquires = self.total_acquires;
        dst.pool_contended_acquires = self.contended_acquires;
        dst.pool_wait_ms_sum = self.wait_us_sum as f64 / 1000.0;
        dst.max_pool_wait_ms = self.max_wait_us as f64 / 1000.0;
        dst.pool_exhaustion_mf_retained = self.exhaustion_mf_retained;
        dst.pool_exhaustion_gpu_pending = self.exhaustion_gpu_pending;
        dst.pool_total_retries = self.total_retries;
        dst.pool_max_attempts = self.max_attempts;
        dst.pool_max_single_sleep_ms = self.max_single_sleep_us as f64 / 1000.0;
        dst.pool_timed_out_max_wait_ms = self.timed_out_max_wait_us as f64 / 1000.0;
    }

    pub fn available_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_lease_idle()).count()
    }

    pub fn occupied_count(&self) -> usize {
        self.slots.len() - self.available_count()
    }
}

/// Standalone Direct3D 11 GPU Picture-in-Picture Compositor
pub struct PipCompositor {
    d3d11: Arc<D3D11Context>,
    pub output_pool: OutputTexturePool,
    vs_blit: ID3D11VertexShader,
    ps_blit: ID3D11PixelShader,
    vs_overlay: ID3D11VertexShader,
    ps_overlay: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    constant_buffer: ID3D11Buffer,
    blend_state: ID3D11BlendState,
    rasterizer_state: ID3D11RasterizerState,
    sampler_linear: ID3D11SamplerState,
    quad_vertex_buffer: ID3D11Buffer,

    // Persistent webcam GPU texture (CPU-mediated upload target)
    webcam_texture: Option<ID3D11Texture2D>,
    webcam_srv: Option<ID3D11ShaderResourceView>,
    webcam_last_seq: u64,
    webcam_width: u32,
    webcam_height: u32,

    // GPU timestamp queries for profiling copy/scale vs overlay execution independently
    ts_disjoint_query: ID3D11Query,
    ts_start_query: ID3D11Query,
    ts_desktop_end_query: ID3D11Query,
    ts_overlay_end_query: ID3D11Query,

    // Freshness policy thresholds
    freshness_window_ms: f64,
    stall_timeout_ms: f64,

    stats: PipCompositorStats,
}

impl PipCompositor {
    pub fn new(d3d11: Arc<D3D11Context>, output_width: u32, output_height: u32) -> AppResult<Self> {
        let device = &d3d11.device;
        let pool = OutputTexturePool::new(device, output_width, output_height, DEFAULT_OUTPUT_POOL_SIZE)?;
        let pool_vram = (DEFAULT_OUTPUT_POOL_SIZE as u64) * (output_width as u64) * (output_height as u64) * 4;

        unsafe {
            // 1. Compile Shaders
            let vs_blit_blob = compile_shader(COMPOSITOR_HLSL, "VSBlit", "vs_4_0")?;
            let ps_blit_blob = compile_shader(COMPOSITOR_HLSL, "PSBlit", "ps_4_0")?;
            let vs_overlay_blob = compile_shader(COMPOSITOR_HLSL, "VSOverlay", "vs_4_0")?;
            let ps_overlay_blob = compile_shader(COMPOSITOR_HLSL, "PSOverlay", "ps_4_0")?;

            let mut vs_blit = None;
            device
                .CreateVertexShader(
                    std::slice::from_raw_parts(vs_blit_blob.GetBufferPointer() as *const u8, vs_blit_blob.GetBufferSize()),
                    None,
                    Some(&mut vs_blit),
                )
                .map_err(|e| AppError::Display(format!("CreateVertexShader(VSBlit) failed: {:?}", e)))?;
            let vs_blit = vs_blit.unwrap();

            let mut ps_blit = None;
            device
                .CreatePixelShader(
                    std::slice::from_raw_parts(ps_blit_blob.GetBufferPointer() as *const u8, ps_blit_blob.GetBufferSize()),
                    None,
                    Some(&mut ps_blit),
                )
                .map_err(|e| AppError::Display(format!("CreatePixelShader(PSBlit) failed: {:?}", e)))?;
            let ps_blit = ps_blit.unwrap();

            let mut vs_overlay = None;
            device
                .CreateVertexShader(
                    std::slice::from_raw_parts(vs_overlay_blob.GetBufferPointer() as *const u8, vs_overlay_blob.GetBufferSize()),
                    None,
                    Some(&mut vs_overlay),
                )
                .map_err(|e| AppError::Display(format!("CreateVertexShader(VSOverlay) failed: {:?}", e)))?;
            let vs_overlay = vs_overlay.unwrap();

            let mut ps_overlay = None;
            device
                .CreatePixelShader(
                    std::slice::from_raw_parts(ps_overlay_blob.GetBufferPointer() as *const u8, ps_overlay_blob.GetBufferSize()),
                    None,
                    Some(&mut ps_overlay),
                )
                .map_err(|e| AppError::Display(format!("CreatePixelShader(PSOverlay) failed: {:?}", e)))?;
            let ps_overlay = ps_overlay.unwrap();

            // 2. Input Layout
            let position_name = s!("POSITION");
            let texcoord_name = s!("TEXCOORD");
            let layout_desc = [
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: position_name,
                    SemanticIndex: 0,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 0,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: texcoord_name,
                    SemanticIndex: 0,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 8,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
            ];

            let mut input_layout = None;
            device
                .CreateInputLayout(
                    &layout_desc,
                    std::slice::from_raw_parts(vs_blit_blob.GetBufferPointer() as *const u8, vs_blit_blob.GetBufferSize()),
                    Some(&mut input_layout),
                )
                .map_err(|e| AppError::Display(format!("CreateInputLayout failed: {:?}", e)))?;
            let input_layout = input_layout.unwrap();

            // 3. Constant Buffer (64 bytes, 16-byte aligned)
            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<OverlayConstants>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut constant_buffer = None;
            device
                .CreateBuffer(&cb_desc, None, Some(&mut constant_buffer))
                .map_err(|e| AppError::Display(format!("CreateBuffer(constant) failed: {:?}", e)))?;
            let constant_buffer = constant_buffer.unwrap();

            // 4. Alpha Blend State
            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0].BlendEnable = BOOL(1);
            blend_desc.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
            blend_desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
            blend_desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
            blend_desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
            blend_desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
            blend_desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
            blend_desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;

            let mut blend_state = None;
            device
                .CreateBlendState(&blend_desc, Some(&mut blend_state))
                .map_err(|e| AppError::Display(format!("CreateBlendState failed: {:?}", e)))?;
            let blend_state = blend_state.unwrap();

            // 4b. Rasterizer State (Cull None)
            let rs_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                FrontCounterClockwise: BOOL(0),
                DepthBias: 0,
                DepthBiasClamp: 0.0,
                SlopeScaledDepthBias: 0.0,
                DepthClipEnable: BOOL(1),
                ScissorEnable: BOOL(0),
                MultisampleEnable: BOOL(0),
                AntialiasedLineEnable: BOOL(0),
            };
            let mut rasterizer_state = None;
            device
                .CreateRasterizerState(&rs_desc, Some(&mut rasterizer_state))
                .map_err(|e| AppError::Display(format!("CreateRasterizerState failed: {:?}", e)))?;
            let rasterizer_state = rasterizer_state.unwrap();

            // 5. Bilinear Sampler State
            let sampler_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: D3D11_FLOAT32_MAX,
            };
            let mut sampler_linear = None;
            device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler_linear))
                .map_err(|e| AppError::Display(format!("CreateSamplerState failed: {:?}", e)))?;
            let sampler_linear = sampler_linear.unwrap();

            // 6. Dynamic Quad Vertex Buffer (holds 6 vertices for 2 triangles)
            let vb_desc = D3D11_BUFFER_DESC {
                ByteWidth: (std::mem::size_of::<Vertex>() * 6) as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: std::mem::size_of::<Vertex>() as u32,
            };
            let mut quad_vertex_buffer = None;
            device
                .CreateBuffer(&vb_desc, None, Some(&mut quad_vertex_buffer))
                .map_err(|e| AppError::Display(format!("CreateBuffer(quad) failed: {:?}", e)))?;
            let quad_vertex_buffer = quad_vertex_buffer.unwrap();

            // 7. GPU Timestamp Queries for Profiling
            let disjoint_desc = D3D11_QUERY_DESC {
                Query: D3D11_QUERY_TIMESTAMP_DISJOINT,
                MiscFlags: 0,
            };
            let ts_desc = D3D11_QUERY_DESC {
                Query: D3D11_QUERY_TIMESTAMP,
                MiscFlags: 0,
            };

            let mut ts_disjoint_query = None;
            let mut ts_start_query = None;
            let mut ts_desktop_end_query = None;
            let mut ts_overlay_end_query = None;

            device
                .CreateQuery(&disjoint_desc, Some(&mut ts_disjoint_query))
                .map_err(|e| AppError::Display(format!("CreateQuery(disjoint) failed: {:?}", e)))?;
            device
                .CreateQuery(&ts_desc, Some(&mut ts_start_query))
                .map_err(|e| AppError::Display(format!("CreateQuery(ts_start) failed: {:?}", e)))?;
            device
                .CreateQuery(&ts_desc, Some(&mut ts_desktop_end_query))
                .map_err(|e| AppError::Display(format!("CreateQuery(ts_desktop_end) failed: {:?}", e)))?;
            device
                .CreateQuery(&ts_desc, Some(&mut ts_overlay_end_query))
                .map_err(|e| AppError::Display(format!("CreateQuery(ts_overlay_end) failed: {:?}", e)))?;

            let mut stats = PipCompositorStats::default();
            stats.total_vram_bytes = pool_vram;

            Ok(Self {
                d3d11,
                output_pool: pool,
                vs_blit,
                ps_blit,
                vs_overlay,
                ps_overlay,
                input_layout,
                constant_buffer,
                blend_state,
                rasterizer_state,
                sampler_linear,
                quad_vertex_buffer,
                webcam_texture: None,
                webcam_srv: None,
                webcam_last_seq: 0,
                webcam_width: 0,
                webcam_height: 0,
                ts_disjoint_query: ts_disjoint_query.unwrap(),
                ts_start_query: ts_start_query.unwrap(),
                ts_desktop_end_query: ts_desktop_end_query.unwrap(),
                ts_overlay_end_query: ts_overlay_end_query.unwrap(),
                freshness_window_ms: DEFAULT_FRESHNESS_WINDOW_MS,
                stall_timeout_ms: DEFAULT_STALL_TIMEOUT_MS,
                stats,
            })
        }
    }

    pub fn stats(&self) -> &PipCompositorStats {
        &self.stats
    }

    pub fn set_freshness_thresholds(&mut self, freshness_ms: f64, stall_timeout_ms: f64) {
        self.freshness_window_ms = freshness_ms;
        self.stall_timeout_ms = stall_timeout_ms;
    }

    /// Evaluate webcam frame freshness against an explicit QPC reference timestamp.
    pub fn evaluate_freshness(
        &self,
        webcam_enabled: bool,
        webcam_frame: Option<&WebcamFrame>,
        reference_qpc_100ns: Option<i64>,
    ) -> (FrameFreshnessStatus, Option<f64>) {
        if !webcam_enabled {
            return (FrameFreshnessStatus::Disabled, None);
        }
        let cam = match webcam_frame {
            Some(f) => f,
            None => return (FrameFreshnessStatus::Unavailable, None),
        };
        let ref_qpc = match reference_qpc_100ns {
            Some(q) => q,
            None => return (FrameFreshnessStatus::Fresh, Some(0.0)),
        };

        let age_ms = ((ref_qpc - cam.qpc_receipt_100ns).max(0) as f64) / 10_000.0;
        let status = if age_ms <= self.freshness_window_ms {
            FrameFreshnessStatus::Fresh
        } else if age_ms <= self.stall_timeout_ms {
            FrameFreshnessStatus::HeldRecent
        } else {
            FrameFreshnessStatus::StaleTimedOut
        };

        (status, Some(age_ms))
    }

    /// Upload a webcam frame into the persistent GPU texture if a new sequence number arrived.
    pub fn update_webcam_texture(&mut self, frame: &WebcamFrame) -> AppResult<()> {
        if frame.sequence_number == self.webcam_last_seq && self.webcam_texture.is_some() {
            self.stats.webcam_upload_skips_unchanged += 1;
            return Ok(());
        }

        let upload_start = Instant::now();
        unsafe {
            // Allocate or reallocate persistent texture only if webcam resolution changed
            if self.webcam_texture.is_none() || self.webcam_width != frame.width || self.webcam_height != frame.height {
                let tex_desc = D3D11_TEXTURE2D_DESC {
                    Width: frame.width,
                    Height: frame.height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };

                let mut tex = None;
                self.d3d11.device
                    .CreateTexture2D(&tex_desc, None, Some(&mut tex))
                    .map_err(|e| AppError::Display(format!("Failed to create webcam texture: {:?}", e)))?;
                let tex = tex.unwrap();

                let mut srv = None;
                self.d3d11.device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv))
                    .map_err(|e| AppError::Display(format!("Failed to create webcam SRV: {:?}", e)))?;
                let srv = srv.unwrap();

                self.webcam_texture = Some(tex);
                self.webcam_srv = Some(srv);
                self.webcam_width = frame.width;
                self.webcam_height = frame.height;

                let (pool_w, pool_h) = self.output_pool.dimensions();
                let pool_vram = (self.output_pool.capacity() as u64) * (pool_w as u64) * (pool_h as u64) * 4;
                let cam_vram = (frame.width as u64) * (frame.height as u64) * 4;
                self.stats.total_vram_bytes = pool_vram + cam_vram;
            }

            // CPU-mediated upload: UpdateSubresource into persistent GPU texture
            if let Some(ref tex) = self.webcam_texture {
                self.d3d11.context.UpdateSubresource(
                    tex,
                    0,
                    None,
                    frame.data.as_ptr() as *const _,
                    frame.row_pitch,
                    0,
                );
                self.webcam_last_seq = frame.sequence_number;
                self.stats.webcam_uploads += 1;
            }
        }
        self.stats.last_upload_ms = upload_start.elapsed().as_secs_f64() * 1000.0;
        Ok(())
    }

    /// Composite desktop frame and optional webcam overlay onto an acquired output texture.
    /// Convenience wrapper when QPC age checks are omitted (e.g. deterministic unit tests).
    pub fn composite_frame(
        &mut self,
        src_texture: &ID3D11Texture2D,
        src_width: u32,
        src_height: u32,
        webcam_frame: Option<&WebcamFrame>,
        webcam_config: &WebcamConfig,
    ) -> AppResult<OutputFrameLease> {
        self.composite_frame_with_qpc(src_texture, src_width, src_height, webcam_frame, webcam_config, None, false)
    }

    /// Composite desktop frame and optional webcam overlay with explicit QPC freshness checking
    /// and optional synchronous GPU timestamp readback for profiling.
    pub fn composite_frame_with_qpc(
        &mut self,
        src_texture: &ID3D11Texture2D,
        src_width: u32,
        src_height: u32,
        webcam_frame: Option<&WebcamFrame>,
        webcam_config: &WebcamConfig,
        screen_qpc_100ns: Option<i64>,
        measure_gpu_timing: bool,
    ) -> AppResult<OutputFrameLease> {
        let (out_w, out_h) = self.output_pool.dimensions();

        // 1. Evaluate webcam freshness vs stall timeout
        let (freshness, age_ms) = self.evaluate_freshness(webcam_config.enabled, webcam_frame, screen_qpc_100ns);
        self.stats.last_webcam_age_ms = age_ms;
        self.stats.last_freshness_status = Some(freshness);

        let should_render_overlay = match freshness {
            FrameFreshnessStatus::Fresh => {
                self.stats.fresh_overlay_frames += 1;
                if let Some(cam) = webcam_frame {
                    self.update_webcam_texture(cam)?;
                }
                true
            }
            FrameFreshnessStatus::HeldRecent => {
                self.stats.held_recent_overlay_frames += 1;
                if let Some(cam) = webcam_frame {
                    self.update_webcam_texture(cam)?;
                }
                true
            }
            FrameFreshnessStatus::StaleTimedOut => {
                self.stats.stale_timeout_skips += 1;
                false
            }
            FrameFreshnessStatus::Unavailable => {
                self.stats.unavailable_camera_skips += 1;
                false
            }
            FrameFreshnessStatus::Disabled => false,
        };

        // 2. Acquire available output texture from pool (15ms max wait for encoder backpressure)
        let (lease, rtv, query) = match self.output_pool.acquire(&self.d3d11.context, Duration::from_millis(15)) {
            Ok(acquired) => {
                self.output_pool.sync_pool_stats(&mut self.stats);
                acquired
            }
            Err(e) => {
                self.output_pool.sync_pool_stats(&mut self.stats);
                self.stats.unavailable_output_textures += 1;
                self.stats.composition_failures += 1;
                return Err(e);
            }
        };

        unsafe {
            let context = &self.d3d11.context;

            if measure_gpu_timing {
                context.Begin(&self.ts_disjoint_query);
                context.End(&self.ts_start_query);
            }

            // 3. Desktop Base Pass:
            // If source and output dimensions match, use hardware CopySubresourceRegion.
            // If dimensions differ (e.g. 1600x900 -> 1280x720), execute aspect-preserving D3D11 scaling pass.
            if src_width == out_w && src_height == out_h {
                context.CopySubresourceRegion(&lease.texture, 0, 0, 0, 0, src_texture, 0, None);
            } else {
                if let Err(e) = self.render_scaling_blit(src_texture, src_width, src_height, &rtv, out_w, out_h) {
                    self.stats.composition_failures += 1;
                    if measure_gpu_timing {
                        context.End(&self.ts_disjoint_query);
                    }
                    return Err(e);
                }
            }

            if measure_gpu_timing {
                context.End(&self.ts_desktop_end_query);
            }

            // 4. Picture-in-Picture Overlay Pass
            if should_render_overlay && self.webcam_srv.is_some() {
                if let Err(e) = self.render_overlay_pass(&rtv, out_w, out_h, webcam_config) {
                    self.stats.composition_failures += 1;
                    if measure_gpu_timing {
                        context.End(&self.ts_disjoint_query);
                    }
                    return Err(e);
                }
            }

            if measure_gpu_timing {
                context.End(&self.ts_overlay_end_query);
                context.End(&self.ts_disjoint_query);
            }

            // 5. Signal pool slot fence query and mark slot as having pending GPU commands
            context.End(&query);
            self.output_pool.mark_gpu_work_submitted(lease.pool_index);

            if measure_gpu_timing {
                self.collect_gpu_timings();
            }
        }

        self.stats.frames_composited += 1;
        self.stats.peak_pool_occupancy = self.output_pool.peak_occupancy();
        self.stats.max_slot_retention_ms = self.output_pool.max_lease_retention_ms();
        Ok(lease)
    }

    /// Collect GPU execution timings from timestamp queries when profiling is enabled.
    unsafe fn collect_gpu_timings(&mut self) {
        let context = &self.d3d11.context;
        context.Flush();

        let mut disjoint = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let mut disjoint_ready = false;

        // Wait for S_OK (HRESULT(0)), because S_FALSE (1) means GPU hasn't finished yet
        for _ in 0..2000 {
            if raw_get_query_data(context, &self.ts_disjoint_query, &mut disjoint, 0) == HRESULT(0) {
                disjoint_ready = true;
                break;
            }
            std::thread::yield_now();
        }

        if !disjoint_ready || disjoint.Disjoint.as_bool() || disjoint.Frequency == 0 {
            return;
        }

        let mut t_start = 0u64;
        let mut t_desk = 0u64;
        let mut t_over = 0u64;

        for _ in 0..2000 {
            let r1 = raw_get_query_data(context, &self.ts_start_query, &mut t_start, 0) == HRESULT(0);
            let r2 = raw_get_query_data(context, &self.ts_desktop_end_query, &mut t_desk, 0) == HRESULT(0);
            let r3 = raw_get_query_data(context, &self.ts_overlay_end_query, &mut t_over, 0) == HRESULT(0);
            if r1 && r2 && r3 {
                let freq = disjoint.Frequency as f64;
                self.stats.last_desktop_gpu_ms = (t_desk.saturating_sub(t_start) as f64 / freq) * 1000.0;
                self.stats.last_overlay_gpu_ms = (t_over.saturating_sub(t_desk) as f64 / freq) * 1000.0;
                return;
            }
            std::thread::yield_now();
        }
    }

    /// Render aspect-ratio preserving bilinear scaling blit from source texture to destination render target.
    /// Guarantees desktop content is never stretched even when source and output aspect ratios differ.
    unsafe fn render_scaling_blit(
        &self,
        src_texture: &ID3D11Texture2D,
        src_w: u32,
        src_h: u32,
        dst_rtv: &ID3D11RenderTargetView,
        out_w: u32,
        out_h: u32,
    ) -> AppResult<()> {
        let context = &self.d3d11.context;

        // Create SRV for source texture
        let mut src_srv = None;
        self.d3d11.device
            .CreateShaderResourceView(src_texture, None, Some(&mut src_srv))
            .map_err(|e| AppError::Display(format!("Failed to create SRV for desktop scaling: {:?}", e)))?;
        let src_srv = src_srv.unwrap();

        // Compute aspect-preserving NDC quad bounds (letterbox/pillarbox with black fill if aspects differ)
        let src_aspect = if src_h > 0 { src_w as f32 / src_h as f32 } else { 1.0 };
        let out_aspect = if out_h > 0 { out_w as f32 / out_h as f32 } else { 1.0 };

        let (scale_x, scale_y) = if (src_aspect - out_aspect).abs() < 0.001 {
            (1.0f32, 1.0f32)
        } else {
            context.ClearRenderTargetView(dst_rtv, &[0.0, 0.0, 0.0, 1.0]);
            if src_aspect > out_aspect {
                (1.0, out_aspect / src_aspect)
            } else {
                (src_aspect / out_aspect, 1.0)
            }
        };

        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: out_w as f32,
            Height: out_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };

        let quad_vertices = [
            Vertex { pos: [-scale_x,  scale_y], uv: [0.0, 0.0] },
            Vertex { pos: [ scale_x,  scale_y], uv: [1.0, 0.0] },
            Vertex { pos: [-scale_x, -scale_y], uv: [0.0, 1.0] },
            Vertex { pos: [-scale_x, -scale_y], uv: [0.0, 1.0] },
            Vertex { pos: [ scale_x,  scale_y], uv: [1.0, 0.0] },
            Vertex { pos: [ scale_x, -scale_y], uv: [1.0, 1.0] },
        ];

        // Update vertex buffer
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&self.quad_vertex_buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .map_err(|e| AppError::Display(format!("Map vertex buffer failed: {:?}", e)))?;
        std::ptr::copy_nonoverlapping(
            quad_vertices.as_ptr(),
            mapped.pData as *mut Vertex,
            quad_vertices.len(),
        );
        context.Unmap(&self.quad_vertex_buffer, 0);

        // Bind pipeline
        let rtvs = [Some(dst_rtv.clone())];
        context.OMSetRenderTargets(Some(&rtvs), None);
        context.RSSetViewports(Some(&[viewport]));
        context.RSSetState(Some(&self.rasterizer_state));

        context.IASetInputLayout(&self.input_layout);
        context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let stride = std::mem::size_of::<Vertex>() as u32;
        let offset = 0u32;
        context.IASetVertexBuffers(0, 1, Some(&Some(self.quad_vertex_buffer.clone())), Some(&stride), Some(&offset));

        context.VSSetShader(&self.vs_blit, None);
        context.PSSetShader(&self.ps_blit, None);
        context.PSSetShaderResources(0, Some(&[Some(src_srv)]));
        context.PSSetSamplers(0, Some(&[Some(self.sampler_linear.clone())]));

        context.Draw(6, 0);

        // Clean up pipeline state to prevent dangling references
        context.PSSetShaderResources(0, Some(&[None]));
        context.PSSetSamplers(0, Some(&[None]));
        context.OMSetRenderTargets(Some(&[None]), None);
        Ok(())
    }

    /// Render Picture-in-Picture overlay quad over destination render target
    unsafe fn render_overlay_pass(
        &self,
        dst_rtv: &ID3D11RenderTargetView,
        out_w: u32,
        out_h: u32,
        config: &WebcamConfig,
    ) -> AppResult<()> {
        let context = &self.d3d11.context;
        let srv = match self.webcam_srv {
            Some(ref s) => s,
            None => return Ok(()),
        };

        let min_dim = out_w.min(out_h) as f32;
        let scale_fraction = config.size.scale_fraction();
        let base_size = (min_dim * scale_fraction).round();
        let margin = (min_dim * 0.025).round().max(16.0);

        let cam_aspect = if self.webcam_height > 0 {
            self.webcam_width as f32 / self.webcam_height as f32
        } else {
            1.3333
        };

        // Determine overlay viewport dimensions and crop policy
        let (overlay_w, overlay_h, uv_min, uv_max, shape_mode, corner_radius) = match config.shape {
            WebcamShape::Circle => {
                // Circle: square viewport, center-square crop of camera image
                let size = base_size;
                let (u_min, u_max, v_min, v_max) = if cam_aspect > 1.0 {
                    let crop_u = (1.0 - 1.0 / cam_aspect) * 0.5;
                    (crop_u, 1.0 - crop_u, 0.0, 1.0)
                } else {
                    let crop_v = (1.0 - cam_aspect) * 0.5;
                    (0.0, 1.0, crop_v, 1.0 - crop_v)
                };
                (size, size, [u_min, v_min], [u_max, v_max], 0.0f32, 0.0f32)
            }
            WebcamShape::RoundedRect => {
                // Rounded rect: preserves camera aspect ratio
                let h = base_size;
                let w = (h * cam_aspect).round();
                let r = (h * 0.10).round().max(4.0); // 10% corner radius
                (w, h, [0.0, 0.0], [1.0, 1.0], 1.0f32, r)
            }
        };

        // Compute top-left pixel anchor based on corner position
        let (pos_x, pos_y) = match config.position {
            WebcamPosition::TopLeft => (margin, margin),
            WebcamPosition::TopRight => (out_w as f32 - overlay_w - margin, margin),
            WebcamPosition::BottomLeft => (margin, out_h as f32 - overlay_h - margin),
            WebcamPosition::BottomRight => (out_w as f32 - overlay_w - margin, out_h as f32 - overlay_h - margin),
        };

        // Convert pixel rect [pos_x, pos_y, pos_x + overlay_w, pos_y + overlay_h] to NDC coordinates [-1, 1]
        let ndc_left = (pos_x / out_w as f32) * 2.0 - 1.0;
        let ndc_right = ((pos_x + overlay_w) / out_w as f32) * 2.0 - 1.0;
        let ndc_top = 1.0 - (pos_y / out_h as f32) * 2.0;
        let ndc_bottom = 1.0 - ((pos_y + overlay_h) / out_h as f32) * 2.0;

        let quad_vertices = [
            Vertex { pos: [ndc_left,  ndc_top],    uv: [0.0, 0.0] },
            Vertex { pos: [ndc_right, ndc_top],    uv: [1.0, 0.0] },
            Vertex { pos: [ndc_left,  ndc_bottom], uv: [0.0, 1.0] },
            Vertex { pos: [ndc_left,  ndc_bottom], uv: [0.0, 1.0] },
            Vertex { pos: [ndc_right, ndc_top],    uv: [1.0, 0.0] },
            Vertex { pos: [ndc_right, ndc_bottom], uv: [1.0, 1.0] },
        ];

        // Update vertex buffer
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&self.quad_vertex_buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .map_err(|e| AppError::Display(format!("Map overlay vertices failed: {:?}", e)))?;
        std::ptr::copy_nonoverlapping(
            quad_vertices.as_ptr(),
            mapped.pData as *mut Vertex,
            quad_vertices.len(),
        );
        context.Unmap(&self.quad_vertex_buffer, 0);

        // Update constant buffer
        let cb_data = OverlayConstants {
            resolution: [overlay_w, overlay_h],
            shape_mode,
            corner_radius,
            mirror: if config.mirror { 1.0 } else { 0.0 },
            _pad0: 0.0,
            uv_min,
            uv_max,
            border_width: 1.5,
            _pad1: 0.0,
            border_color: [1.0, 1.0, 1.0, 0.85], // Semi-transparent white
        };

        context
            .Map(&self.constant_buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .map_err(|e| AppError::Display(format!("Map overlay constant buffer failed: {:?}", e)))?;
        std::ptr::copy_nonoverlapping(
            &cb_data as *const _ as *const u8,
            mapped.pData as *mut u8,
            std::mem::size_of::<OverlayConstants>(),
        );
        context.Unmap(&self.constant_buffer, 0);

        // Viewport covering the full output target
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: out_w as f32,
            Height: out_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };

        // Bind pipeline with alpha blending enabled
        let rtvs = [Some(dst_rtv.clone())];
        context.OMSetRenderTargets(Some(&rtvs), None);
        context.RSSetViewports(Some(&[viewport]));
        context.RSSetState(Some(&self.rasterizer_state));
        context.OMSetBlendState(&self.blend_state, None, 0xffffffff);

        context.IASetInputLayout(&self.input_layout);
        context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let stride = std::mem::size_of::<Vertex>() as u32;
        let offset = 0u32;
        context.IASetVertexBuffers(0, 1, Some(&Some(self.quad_vertex_buffer.clone())), Some(&stride), Some(&offset));

        context.VSSetShader(&self.vs_overlay, None);
        context.VSSetConstantBuffers(0, Some(&[Some(self.constant_buffer.clone())]));
        context.PSSetShader(&self.ps_overlay, None);
        context.PSSetConstantBuffers(0, Some(&[Some(self.constant_buffer.clone())]));
        context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
        context.PSSetSamplers(0, Some(&[Some(self.sampler_linear.clone())]));

        context.Draw(6, 0);

        // Clean up pipeline state to prevent dangling references
        context.PSSetShaderResources(0, Some(&[None]));
        context.PSSetConstantBuffers(0, Some(&[None]));
        context.VSSetConstantBuffers(0, Some(&[None]));
        context.PSSetSamplers(0, Some(&[None]));
        context.OMSetBlendState(None, None, 0xffffffff);
        context.OMSetRenderTargets(Some(&[None]), None);
        Ok(())
    }
}

/// Helper to compile an HLSL shader entry point at runtime
unsafe fn compile_shader(source: &str, entry: &str, target: &str) -> AppResult<ID3DBlob> {
    let mut code_blob = None;
    let mut error_blob = None;

    let source_cstr = std::ffi::CString::new(source).map_err(|e| AppError::Display(e.to_string()))?;
    let entry_cstr = std::ffi::CString::new(entry).map_err(|e| AppError::Display(e.to_string()))?;
    let target_cstr = std::ffi::CString::new(target).map_err(|e| AppError::Display(e.to_string()))?;

    // D3DCOMPILE_OPTIMIZATION_LEVEL3 = 1 << 15 = 0x8000
    let compile_flags = 0x8000;

    let hr = D3DCompile(
        source_cstr.as_ptr() as *const _,
        source.len(),
        PCSTR(std::ptr::null()),
        None,
        None,
        PCSTR(entry_cstr.as_ptr() as *const _),
        PCSTR(target_cstr.as_ptr() as *const _),
        compile_flags,
        0,
        &mut code_blob,
        Some(&mut error_blob),
    );

    if hr.is_err() {
        let msg = if let Some(err) = error_blob {
            let slice = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
            String::from_utf8_lossy(slice).to_string()
        } else {
            format!("D3DCompile failed with HRESULT {:?}", hr)
        };
        return Err(AppError::Display(format!("Shader compilation error ({}:{}): {}", entry, target, msg)));
    }

    code_blob.ok_or_else(|| AppError::Display("D3DCompile returned None blob".to_string()))
}
