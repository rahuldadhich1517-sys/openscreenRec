use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::Rect;
use windows::core::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};

pub struct D3D11Context {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub winrt_device: IDirect3DDevice,
}

unsafe impl Send for D3D11Context {}
unsafe impl Sync for D3D11Context {}

impl D3D11Context {
    pub fn new() -> AppResult<Self> {
        let mut device = None;
        let mut context = None;

        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let feature_levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];

        let hr = unsafe {
            D3D11CreateDevice(
                None, // Default DXGI adapter
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                flags,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };

        if hr.is_err() {
            // Fallback to WARP (software rasterizer) if hardware adapter creation fails
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    flags,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map_err(|e| AppError::Display(format!("Failed to create D3D11 device: {:?}", e)))?;
            }
        }

        let device = device.ok_or_else(|| AppError::Display("No D3D11 device created".to_string()))?;
        let context = context.ok_or_else(|| AppError::Display("No D3D11 context created".to_string()))?;

        // Enable multithread protection on both device and context for thread-safe cross-thread context usage
        if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = multithread.SetMultithreadProtected(true);
            }
        }
        if let Ok(multithread) = context.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = multithread.SetMultithreadProtected(true);
            }
        }

        // Extract DXGIDevice to wrap into WinRT IDirect3DDevice
        let dxgi_device: IDXGIDevice = device.cast()
            .map_err(|e| AppError::Display(format!("Failed to cast D3D11 device to IDXGIDevice: {:?}", e)))?;

        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
            .map_err(|e| AppError::Display(format!("Failed to create WinRT IDirect3DDevice: {:?}", e)))?;

        let winrt_device: IDirect3DDevice = inspectable.cast()
            .map_err(|e| AppError::Display(format!("Failed to cast inspectable to IDirect3DDevice: {:?}", e)))?;

        screenrec_core::log_diagnostic(
            "D3D11 device initialized.",
            "Direct3D 11 hardware adapter with BGRA support and multithread protection",
        );

        Ok(Self {
            device,
            context,
            winrt_device,
        })
    }

    /// Extract an ID3D11Texture2D from a WinRT Direct3D surface
    pub fn surface_to_texture(
        &self,
        surface: &windows::Graphics::DirectX::Direct3D11::IDirect3DSurface,
    ) -> AppResult<ID3D11Texture2D> {
        let access: IDirect3DDxgiInterfaceAccess = surface.cast()
            .map_err(|e| AppError::Display(format!("Failed to get IDirect3DDxgiInterfaceAccess: {:?}", e)))?;

        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }
            .map_err(|e| AppError::Display(format!("Failed to extract ID3D11Texture2D: {:?}", e)))?;

        Ok(texture)
    }

    /// Allocate a GPU VRAM texture (e.g. for render target or cropped subresource)
    pub fn create_texture(
        &self,
        width: u32,
        height: u32,
        bind_flags: D3D11_BIND_FLAG,
    ) -> AppResult<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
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
            BindFlags: bind_flags.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let mut texture = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(|e| AppError::Display(format!("Failed to create D3D11 Texture2D: {:?}", e)))?;
        }

        texture.ok_or_else(|| AppError::Display("Texture creation returned None".to_string()))
    }

    /// Allocate a staging texture for CPU readback fallback
    pub fn create_staging_texture(
        &self,
        width: u32,
        height: u32,
    ) -> AppResult<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };

        let mut texture = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(|e| AppError::Display(format!("Failed to create D3D11 Staging Texture2D: {:?}", e)))?;
        }

        texture.ok_or_else(|| AppError::Display("Staging texture creation returned None".to_string()))
    }

    /// 100% GPU-side crop: Copies a rectangular region from src_texture to dst_texture in VRAM
    pub fn copy_region(
        &self,
        src_texture: &ID3D11Texture2D,
        dst_texture: &ID3D11Texture2D,
        crop: Rect,
    ) {
        let box_region = D3D11_BOX {
            left: crop.x as u32,
            top: crop.y as u32,
            front: 0,
            right: (crop.x as u32 + crop.width),
            bottom: (crop.y as u32 + crop.height),
            back: 1,
        };

        unsafe {
            self.context.CopySubresourceRegion(
                dst_texture,
                0, // DstSubresource
                0, // DstX
                0, // DstY
                0, // DstZ
                src_texture,
                0, // SrcSubresource
                Some(&box_region),
            );
        }
    }
}
