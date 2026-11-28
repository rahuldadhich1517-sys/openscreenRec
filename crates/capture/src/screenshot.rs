use crate::d3d11::D3D11Context;
use crate::target::CaptureTarget;
use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::Rect;
use screenrec_display::DisplayManager;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::Direct3D11CaptureFramePool;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCA, DeleteDC, DeleteObject,
    GdiFlush, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CAPTUREBLT, DIB_RGB_COLORS, RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

pub const CF_DIB: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenshotMode {
    PrimaryDisplay,
    DisplayIndex(usize),
    EntireDesktop,
    Region(Rect),
}

#[derive(Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    /// 32-bit BGRA bytes in top-down row order
    pub bgra_data: Vec<u8>,
}

impl CapturedImage {
    pub fn new(width: u32, height: u32, bgra_data: Vec<u8>) -> Self {
        Self {
            width,
            height,
            bgra_data,
        }
    }

    /// Convert raw BGRA buffer into 100% compliant lossless PNG bytes.
    pub fn to_png_bytes(&self) -> Vec<u8> {
        encode_bgra_to_png(self.width, self.height, &self.bgra_data)
    }

    /// Atomically save the captured image as a PNG file.
    pub fn save_png(&self, path: &Path) -> AppResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let png_bytes = self.to_png_bytes();
        let temp_path = path.with_extension(format!("tmp.{}", std::process::id()));

        {
            let mut file = File::create(&temp_path)?;
            file.write_all(&png_bytes)?;
            file.flush()?;
        }

        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        std::fs::rename(&temp_path, path)?;

        Ok(())
    }

    /// Copy image to system clipboard as CF_DIB with retry on lock contention.
    pub fn copy_to_clipboard(&self) -> AppResult<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        if width == 0 || height == 0 {
            return Err(AppError::Capture("Cannot copy empty image to clipboard".to_string()));
        }

        let stride = width * 4;
        let image_size = stride * height;
        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let total_size = header_size + image_size;

        unsafe {
            let h_mem = GlobalAlloc(GMEM_MOVEABLE, total_size);
            if h_mem.is_null() {
                return Err(AppError::Capture("GlobalAlloc failed for clipboard data".to_string()));
            }

            let mem_ptr = GlobalLock(h_mem) as *mut u8;
            if mem_ptr.is_null() {
                return Err(AppError::Capture("GlobalLock failed for clipboard data".to_string()));
            }

            // Write BITMAPINFOHEADER (Bottom-Up DIB, biHeight is positive)
            let bmi = BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: width as i32,
                biHeight: height as i32, // Positive for bottom-up DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: image_size as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            std::ptr::copy_nonoverlapping(&bmi as *const _ as *const u8, mem_ptr, header_size);

            // Copy rows in bottom-up order
            let dst_pixels = mem_ptr.add(header_size);
            for y in 0..height {
                let src_y = height - 1 - y; // Bottom-up flip
                let src_offset = src_y * stride;
                let dst_offset = y * stride;
                std::ptr::copy_nonoverlapping(
                    self.bgra_data.as_ptr().add(src_offset),
                    dst_pixels.add(dst_offset),
                    stride,
                );
            }

            GlobalUnlock(h_mem);

            // Open clipboard with backoff retry (up to 10 attempts)
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(0 as HWND) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }

            if !opened {
                return Err(AppError::Capture("Failed to open Windows Clipboard (locked by another application)".to_string()));
            }

            EmptyClipboard();
            let res = SetClipboardData(CF_DIB, h_mem as isize);
            CloseClipboard();

            if res == 0 {
                return Err(AppError::Capture("SetClipboardData(CF_DIB) failed".to_string()));
            }
        }

        Ok(())
    }
}

/// Capture a single frame using Windows Graphics Capture (WGC) and Direct3D 11.
/// Runs entirely on the GPU and reads back pixel data via staging texture.
pub fn capture_wgc_single_frame(
    d3d: &D3D11Context,
    target: CaptureTarget,
    crop: Option<Rect>,
) -> AppResult<CapturedImage> {
    let item = target.create_capture_item()?;
    let item_size = item.Size().map_err(|e| AppError::Display(format!("Failed to query size: {:?}", e)))?;
    let src_w = item_size.Width as u32;
    let src_h = item_size.Height as u32;

    let (out_w, out_h, active_crop) = if let Some(r) = crop {
        let x = r.x.max(0) as u32;
        let y = r.y.max(0) as u32;
        let w = r.width.min(src_w.saturating_sub(x));
        let h = r.height.min(src_h.saturating_sub(y));
        if w == 0 || h == 0 {
            return Err(AppError::Capture("Crop region has zero width or height".to_string()));
        }
        (w, h, Some(Rect::new(x as i32, y as i32, w, h)))
    } else {
        (src_w, src_h, None)
    };

    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &d3d.winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        item_size,
    ).map_err(|e| AppError::Display(format!("Failed to create frame pool: {:?}", e)))?;

    let session = frame_pool.CreateCaptureSession(&item)
        .map_err(|e| AppError::Display(format!("Failed to create capture session: {:?}", e)))?;

    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    let token = frame_pool.FrameArrived(&TypedEventHandler::new(move |_sender, _args| {
        let _ = tx.try_send(());
        Ok(())
    })).map_err(|e| AppError::Display(format!("Failed to register FrameArrived: {:?}", e)))?;

    session.StartCapture()
        .map_err(|e| AppError::Display(format!("Failed to start capture: {:?}", e)))?;

    // Wait up to 2 seconds for the first frame
    rx.recv_timeout(Duration::from_millis(2000))
        .map_err(|e| AppError::Capture(format!("Timed out waiting for WGC frame: {:?}", e)))?;

    let frame = frame_pool.TryGetNextFrame()
        .map_err(|e| AppError::Display(format!("Failed to get next frame: {:?}", e)))?;

    let surface = frame.Surface()
        .map_err(|e| AppError::Display(format!("Failed to get surface: {:?}", e)))?;

    let src_texture = d3d.surface_to_texture(&surface)?;

    // Handle cropping or full copy
    let texture_to_read = if let Some(crop_rect) = active_crop {
        let cropped_tex = d3d.create_texture(out_w, out_h, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        d3d.copy_region(&src_texture, &cropped_tex, crop_rect);
        cropped_tex
    } else {
        src_texture
    };

    let staging_tex = d3d.create_staging_texture(out_w, out_h)?;
    unsafe {
        d3d.context.CopyResource(&staging_tex, &texture_to_read);
    }

    // Map staging texture and read raw BGRA pixels
    let mut mapped: D3D11_MAPPED_SUBRESOURCE = unsafe { std::mem::zeroed() };
    let mut bgra_data = vec![0u8; (out_w * out_h * 4) as usize];

    unsafe {
        d3d.context.Map(&staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| AppError::Display(format!("Failed to map staging texture: {:?}", e)))?;

        let src_pitch = mapped.RowPitch as usize;
        let dst_pitch = (out_w * 4) as usize;

        for y in 0..out_h as usize {
            let src_slice = std::slice::from_raw_parts((mapped.pData as *const u8).add(y * src_pitch), dst_pitch);
            let dst_start = y * dst_pitch;
            bgra_data[dst_start..dst_start + dst_pitch].copy_from_slice(src_slice);
        }

        d3d.context.Unmap(&staging_tex, 0);
    }

    // Ensure opaque alpha
    for chunk in bgra_data.chunks_exact_mut(4) {
        chunk[3] = 255;
    }

    // Clean up WGC session
    let _ = frame_pool.RemoveFrameArrived(token);
    let _ = session.Close();
    let _ = frame_pool.Close();

    Ok(CapturedImage::new(out_w, out_h, bgra_data))
}

/// Capture a screenshot according to the specified `ScreenshotMode`.
pub fn capture_screenshot(mode: ScreenshotMode) -> AppResult<CapturedImage> {
    // Attempt high-performance GPU WGC capture first
    if let Ok(d3d) = D3D11Context::new() {
        match &mode {
            ScreenshotMode::PrimaryDisplay => {
                if let Ok(img) = capture_wgc_single_frame(&d3d, CaptureTarget::PrimaryMonitor, None) {
                    return Ok(img);
                }
            }
            ScreenshotMode::EntireDesktop => {
                let displays = DisplayManager::enumerate_monitors().unwrap_or_default();
                if displays.len() <= 1 {
                    if let Ok(img) = capture_wgc_single_frame(&d3d, CaptureTarget::PrimaryMonitor, None) {
                        return Ok(img);
                    }
                }
            }
            ScreenshotMode::Region(rect) => {
                if let Ok(img) = capture_wgc_single_frame(&d3d, CaptureTarget::PrimaryMonitor, Some(*rect)) {
                    return Ok(img);
                }
            }
            _ => {}
        }
    }

    // Fallback to GDI capture
    let target_rect = match mode {
        ScreenshotMode::PrimaryDisplay => {
            let displays = DisplayManager::enumerate_monitors()?;
            let primary = displays
                .iter()
                .find(|d| d.is_primary)
                .cloned()
                .or_else(|| displays.first().cloned())
                .ok_or_else(|| AppError::Display("No active monitors detected".to_string()))?;
            primary.bounds
        }
        ScreenshotMode::DisplayIndex(idx) => {
            let displays = DisplayManager::enumerate_monitors()?;
            let disp = displays
                .get(idx)
                .cloned()
                .ok_or_else(|| AppError::Display(format!("Monitor index {} not found", idx)))?;
            disp.bounds
        }
        ScreenshotMode::EntireDesktop => DisplayManager::virtual_screen_bounds(),
        ScreenshotMode::Region(rect) => {
            if rect.width == 0 || rect.height == 0 {
                return Err(AppError::Capture("Selected region has 0 width or height".to_string()));
            }
            rect
        }
    };

    capture_rect(target_rect)
}

/// Capture raw screen content from arbitrary virtual desktop coordinates.
/// Handles negative coordinate origins across multi-monitor configurations cleanly.
pub fn capture_rect(rect: Rect) -> AppResult<CapturedImage> {
    let width = rect.width;
    let height = rect.height;

    if width == 0 || height == 0 {
        return Err(AppError::Capture("Capture dimensions cannot be zero".to_string()));
    }

    unsafe {
        let dc_display = CreateDCA(
            b"DISPLAY\0".as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        );
        let (hdc_screen, is_created_dc) = if dc_display != 0 {
            (dc_display, true)
        } else {
            let dc_raw = GetDC(0 as HWND);
            (dc_raw, false)
        };

        if hdc_screen == 0 {
            return Err(AppError::Capture("Failed to acquire display DC via CreateDCA or GetDC(0)".to_string()));
        }

        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem == 0 {
            if is_created_dc {
                DeleteDC(hdc_screen);
            } else {
                ReleaseDC(0 as HWND, hdc_screen);
            }
            return Err(AppError::Capture("Failed to create memory DC".to_string()));
        }

        let hbmp = CreateCompatibleBitmap(hdc_screen, width as i32, height as i32);
        if hbmp == 0 {
            DeleteDC(hdc_mem);
            ReleaseDC(0 as HWND, hdc_screen);
            return Err(AppError::Capture("Failed to allocate compatible bitmap".to_string()));
        }

        let old_bmp = SelectObject(hdc_mem, hbmp);

        // Blit from screen to memory DC using CAPTUREBLT, falling back to SRCCOPY if DWM/driver restricts CAPTUREBLT
        let mut ok = BitBlt(
            hdc_mem,
            0,
            0,
            width as i32,
            height as i32,
            hdc_screen,
            rect.x,
            rect.y,
            SRCCOPY | CAPTUREBLT,
        );
        let err1 = windows_sys::Win32::Foundation::GetLastError();
        if ok == 0 {
            ok = BitBlt(
                hdc_mem,
                0,
                0,
                width as i32,
                height as i32,
                hdc_screen,
                rect.x,
                rect.y,
                SRCCOPY,
            );
        }
        let err2 = windows_sys::Win32::Foundation::GetLastError();

        GdiFlush();

        // Extract 32-bit BGRA pixels in top-down order (negative height)
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: (width * height * 4) as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };

        let total_bytes = (width * height * 4) as usize;
        let mut bgra_data = vec![0u8; total_bytes];

        let lines_copied = GetDIBits(
            hdc_screen,
            hbmp,
            0,
            height,
            bgra_data.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        // Cleanup GDI objects
        SelectObject(hdc_mem, old_bmp);
        DeleteObject(hbmp);
        DeleteDC(hdc_mem);
        if is_created_dc {
            DeleteDC(hdc_screen);
        } else {
            ReleaseDC(0 as HWND, hdc_screen);
        }

        if ok == 0 || lines_copied == 0 {
            return Err(AppError::Capture(format!(
                "Screen capture failed: BitBlt={}, GetDIBits={}, err1={}, err2={}",
                ok, lines_copied, err1, err2
            )));
        }

        // Force opaque alpha (255) because GDI BitBlt writes RGB and leaves alpha channel at 0x00
        for chunk in bgra_data.chunks_exact_mut(4) {
            chunk[3] = 255;
        }

        Ok(CapturedImage::new(width, height, bgra_data))
    }
}

// ----------------------------------------------------------------------------
// Deterministic Lossless PNG Encoder (RFC 2083 / RFC 1950 / RFC 1951)
// ----------------------------------------------------------------------------

fn encode_bgra_to_png(width: u32, height: u32, bgra_data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + (width * height * 4) as usize);

    // 1. PNG Signature
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    // 2. IHDR Chunk (13 bytes)
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // Bit depth: 8
    ihdr.push(6); // Color type: 6 (RGBA)
    ihdr.push(0); // Compression method: 0 (deflate)
    ihdr.push(0); // Filter method: 0 (standard adaptive)
    ihdr.push(0); // Interlace method: 0 (no interlace)
    write_png_chunk(&mut out, b"IHDR", &ihdr);

    // 3. Scanline conversion with Filter 0 (None) and BGRA -> RGBA translation
    let row_raw_len = (width as usize) * 4;
    let filtered_len = (height as usize) * (row_raw_len + 1);
    let mut raw_stream = Vec::with_capacity(filtered_len);

    for y in 0..(height as usize) {
        raw_stream.push(0x00); // Filter byte: 0 (None)
        let row_start = y * row_raw_len;
        let row_end = row_start + row_raw_len;
        let row_slice = &bgra_data[row_start..row_end];

        for pixel in row_slice.chunks_exact(4) {
            raw_stream.push(pixel[2]); // R
            raw_stream.push(pixel[1]); // G
            raw_stream.push(pixel[0]); // B
            raw_stream.push(pixel[3]); // A
        }
    }

    // 4. IDAT Chunk: zlib wrapper (RFC 1950) around uncompressed deflate blocks (RFC 1951)
    let mut zlib_data = Vec::with_capacity(raw_stream.len() + 64);
    // zlib header: CMF = 0x78 (deflate, 32k window), FLG = 0x01 (check bits)
    zlib_data.push(0x78);
    zlib_data.push(0x01);

    // Deflate blocks (max 65535 bytes per block)
    const MAX_BLOCK_LEN: usize = 65535;
    let chunks: Vec<&[u8]> = raw_stream.chunks(MAX_BLOCK_LEN).collect();
    let chunk_count = chunks.len();

    if chunk_count == 0 {
        // Empty image fallback block
        zlib_data.push(0x01); // BFINAL=1, BTYPE=00
        zlib_data.extend_from_slice(&0u16.to_le_bytes());
        zlib_data.extend_from_slice(&(!0u16).to_le_bytes());
    } else {
        for (i, chunk) in chunks.iter().enumerate() {
            let is_final = i == chunk_count - 1;
            let bheader = if is_final { 0x01 } else { 0x00 };
            zlib_data.push(bheader);

            let len = chunk.len() as u16;
            let nlen = !len;
            zlib_data.extend_from_slice(&len.to_le_bytes());
            zlib_data.extend_from_slice(&nlen.to_le_bytes());
            zlib_data.extend_from_slice(chunk);
        }
    }

    // Adler-32 checksum of raw uncompressed filtered stream
    let adler = adler32(&raw_stream);
    zlib_data.extend_from_slice(&adler.to_be_bytes());

    write_png_chunk(&mut out, b"IDAT", &zlib_data);

    // 5. IEND Chunk
    write_png_chunk(&mut out, b"IEND", &[]);

    out
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFFFFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB88320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + byte as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    (s2 << 16) | s1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_png_encoding_validity() {
        let width = 16u32;
        let height = 16u32;
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        // Fill half red, half blue
        for i in 0..128 {
            bgra[i * 4] = 0; // B
            bgra[i * 4 + 1] = 0; // G
            bgra[i * 4 + 2] = 255; // R
            bgra[i * 4 + 3] = 255; // A
        }
        for i in 128..256 {
            bgra[i * 4] = 255; // B
            bgra[i * 4 + 1] = 0; // G
            bgra[i * 4 + 2] = 0; // R
            bgra[i * 4 + 3] = 255; // A
        }

        let png = encode_bgra_to_png(width, height, &bgra);
        assert!(png.len() > 64);
        assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }
}
