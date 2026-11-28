use screenrec_core::error::{AppError, AppResult};
use screenrec_core::library::Mp4Metadata;
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    GetDC, ReleaseDC, HBITMAP,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT,
};

fn get_thumbnail_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("openscreenrec_thumbnails");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn get_or_generate_thumbnail(
    video_path: &Path,
    meta: Option<&Mp4Metadata>,
) -> AppResult<(Vec<u8>, &'static str)> {
    let filename = video_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "recording.mp4".to_string());

    let cache_dir = get_thumbnail_cache_dir();
    let bmp_cache = cache_dir.join(format!("{}.bmp", filename));
    let svg_cache = cache_dir.join(format!("{}.svg", filename));

    // 1. Check if BMP cached
    if bmp_cache.exists() {
        if let Ok(bytes) = fs::read(&bmp_cache) {
            if bytes.len() > 54 {
                return Ok((bytes, "image/bmp"));
            }
        }
    }

    // 2. Check if SVG cached
    if svg_cache.exists() {
        if let Ok(bytes) = fs::read(&svg_cache) {
            if !bytes.is_empty() {
                return Ok((bytes, "image/svg+xml"));
            }
        }
    }

    // 3. Attempt native Windows Shell thumbnail extraction
    if let Ok(bmp_data) = extract_native_shell_thumbnail(video_path, 320, 180) {
        let _ = fs::write(&bmp_cache, &bmp_data);
        return Ok((bmp_data, "image/bmp"));
    }

    // 4. Fallback to generated high-fidelity SVG poster
    let svg_data = generate_svg_poster(&filename, meta);
    let _ = fs::write(&svg_cache, &svg_data);
    Ok((svg_data.into_bytes(), "image/svg+xml"))
}

pub fn invalidate_thumbnail(filename: &str) {
    let cache_dir = get_thumbnail_cache_dir();
    let bmp_cache = cache_dir.join(format!("{}.bmp", filename));
    let svg_cache = cache_dir.join(format!("{}.svg", filename));
    let _ = fs::remove_file(bmp_cache);
    let _ = fs::remove_file(svg_cache);
}

fn extract_native_shell_thumbnail(video_path: &Path, width: i32, height: i32) -> AppResult<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;

    let path_str = video_path.to_string_lossy();
    let clean_str = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
    let wide_path: Vec<u16> = std::ffi::OsStr::new(clean_str).encode_wide().chain(Some(0)).collect();

    unsafe {
        // Initialize COM for the calling thread if not already initialized
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );

        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(
            PCWSTR(wide_path.as_ptr()),
            None,
        ).map_err(|e| AppError::Library(format!("SHCreateItemFromParsingName error: {:?}", e)))?;

        let size = SIZE { cx: width, cy: height };
        let hbitmap: HBITMAP = factory.GetImage(size, SIIGBF_RESIZETOFIT)
            .map_err(|e| AppError::Library(format!("IShellItemImageFactory::GetImage error: {:?}", e)))?;

        let hdc = GetDC(None);
        if hdc.is_invalid() {
            let _ = DeleteObject(hbitmap);
            return Err(AppError::Library("Failed to get DC".to_string()));
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down bitmap
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: (width * height * 4) as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [windows::Win32::Graphics::Gdi::RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
        };

        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let lines_copied = GetDIBits(
            hdc,
            hbitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbitmap);

        if lines_copied == 0 {
            return Err(AppError::Library("GetDIBits failed to copy bitmap scanlines".to_string()));
        }

        // Check if bitmap is not completely black/empty
        let non_zero_pixels = pixels.iter().take(1000).any(|&b| b > 0);
        if !non_zero_pixels {
            return Err(AppError::Library("Extracted thumbnail is blank/black".to_string()));
        }

        // Build standard 54-byte BMP file
        let file_header_size = 14usize;
        let info_header_size = 40usize;
        let total_file_size = file_header_size + info_header_size + pixels.len();

        let mut bmp = Vec::with_capacity(total_file_size);
        // 'BM' magic
        bmp.extend_from_slice(b"BM");
        // File size (u32 LE)
        bmp.extend_from_slice(&(total_file_size as u32).to_le_bytes());
        // Reserved (u32 0)
        bmp.extend_from_slice(&0u32.to_le_bytes());
        // Offset to pixel data
        bmp.extend_from_slice(&((file_header_size + info_header_size) as u32).to_le_bytes());

        // BITMAPINFOHEADER
        bmp.extend_from_slice(&(info_header_size as u32).to_le_bytes());
        bmp.extend_from_slice(&(width as i32).to_le_bytes());
        bmp.extend_from_slice(&(-(height as i32)).to_le_bytes()); // top-down
        bmp.extend_from_slice(&1u16.to_le_bytes()); // planes
        bmp.extend_from_slice(&32u16.to_le_bytes()); // bit count
        bmp.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        bmp.extend_from_slice(&(pixels.len() as u32).to_le_bytes()); // image size
        bmp.extend_from_slice(&0u32.to_le_bytes()); // X pels
        bmp.extend_from_slice(&0u32.to_le_bytes()); // Y pels
        bmp.extend_from_slice(&0u32.to_le_bytes()); // clr used
        bmp.extend_from_slice(&0u32.to_le_bytes()); // clr imp

        // Pixel data
        bmp.extend_from_slice(&pixels);

        Ok(bmp)
    }
}

fn generate_svg_poster(filename: &str, meta: Option<&Mp4Metadata>) -> String {
    let (res_str, dur_str) = if let Some(m) = meta {
        let res = format!("{} x {}", m.width, m.height);
        let mins = (m.duration_secs / 60.0).floor() as u64;
        let secs = (m.duration_secs % 60.0).floor() as u64;
        let dur = format!("{:02}:{:02}", mins, secs);
        (res, dur)
    } else {
        ("1920 x 1080".to_string(), "00:00".to_string())
    };

    let title_display = if filename.len() > 24 {
        format!("{}...", &filename[..21])
    } else {
        filename.to_string()
    };

    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 320 180\" width=\"320\" height=\"180\">\n\
  <defs>\n\
    <linearGradient id=\"bg\" x1=\"0%\" y1=\"0%\" x2=\"100%\" y2=\"100%\">\n\
      <stop offset=\"0%\" stop-color=\"#18181b\" />\n\
      <stop offset=\"100%\" stop-color=\"#09090b\" />\n\
    </linearGradient>\n\
    <linearGradient id=\"accent\" x1=\"0%\" y1=\"0%\" x2=\"100%\" y2=\"100%\">\n\
      <stop offset=\"0%\" stop-color=\"#3b82f6\" />\n\
      <stop offset=\"100%\" stop-color=\"#1d4ed8\" />\n\
    </linearGradient>\n\
  </defs>\n\
  <rect width=\"320\" height=\"180\" fill=\"url(#bg)\" />\n\
  <rect x=\"0\" y=\"0\" width=\"320\" height=\"180\" fill=\"none\" stroke=\"#27272a\" stroke-width=\"2\" />\n\
  <circle cx=\"160\" cy=\"76\" r=\"32\" fill=\"url(#accent)\" opacity=\"0.9\" />\n\
  <polygon points=\"152,62 174,76 152,90\" fill=\"#ffffff\" />\n\
  <text x=\"160\" y=\"132\" font-family=\"sans-serif\" font-size=\"12\" font-weight=\"600\" fill=\"#f4f4f5\" text-anchor=\"middle\">{}</text>\n\
  <rect x=\"12\" y=\"12\" width=\"76\" height=\"20\" rx=\"4\" fill=\"#000000\" opacity=\"0.65\" />\n\
  <text x=\"50\" y=\"26\" font-family=\"monospace\" font-size=\"11\" fill=\"#60a5fa\" text-anchor=\"middle\" font-weight=\"bold\">{}</text>\n\
  <rect x=\"248\" y=\"148\" width=\"60\" height=\"20\" rx=\"4\" fill=\"#000000\" opacity=\"0.75\" />\n\
  <text x=\"278\" y=\"162\" font-family=\"monospace\" font-size=\"11\" fill=\"#e4e4e7\" text-anchor=\"middle\">{}</text>\n\
</svg>",
        title_display, res_str, dur_str
    )
}

/// Copies an image file on disk directly to the Windows Clipboard as CF_DIB.
pub fn copy_image_file_to_clipboard(image_path: &Path) -> AppResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    let path_str = image_path.to_string_lossy();
    let clean_str = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
    let (w, h) = screenrec_core::parse_png_dimensions(image_path).unwrap_or((1920, 1080));
    let wide_path: Vec<u16> = std::ffi::OsStr::new(clean_str).encode_wide().chain(Some(0)).collect();

    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );

        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(
            PCWSTR(wide_path.as_ptr()),
            None,
        ).map_err(|e| AppError::Library(format!("SHCreateItemFromParsingName error: {:?}", e)))?;

        let size = SIZE { cx: w as i32, cy: h as i32 };
        let hbitmap: HBITMAP = factory.GetImage(size, SIIGBF_RESIZETOFIT)
            .map_err(|e| AppError::Library(format!("IShellItemImageFactory::GetImage error: {:?}", e)))?;

        let hdc = GetDC(None);
        if hdc.is_invalid() {
            let _ = DeleteObject(hbitmap);
            return Err(AppError::Library("Failed to get DC".to_string()));
        }

        let stride = (w as usize) * 4;
        let image_size = stride * (h as usize);
        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let total_size = header_size + image_size;

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: w as i32,
                biHeight: h as i32, // Positive for bottom-up DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: image_size as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [windows::Win32::Graphics::Gdi::RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
        };

        let h_mem = GlobalAlloc(GMEM_MOVEABLE, total_size);
        if h_mem.is_null() {
            ReleaseDC(None, hdc);
            let _ = DeleteObject(hbitmap);
            return Err(AppError::Library("GlobalAlloc failed for clipboard data".to_string()));
        }

        let mem_ptr = GlobalLock(h_mem) as *mut u8;
        if mem_ptr.is_null() {
            ReleaseDC(None, hdc);
            let _ = DeleteObject(hbitmap);
            return Err(AppError::Library("GlobalLock failed for clipboard data".to_string()));
        }

        // Copy BITMAPINFOHEADER
        std::ptr::copy_nonoverlapping(&bmi.bmiHeader as *const _ as *const u8, mem_ptr, header_size);
        let dst_pixels = mem_ptr.add(header_size);

        let lines_copied = GetDIBits(
            hdc,
            hbitmap,
            0,
            h as u32,
            Some(dst_pixels as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbitmap);
        GlobalUnlock(h_mem);

        if lines_copied == 0 {
            return Err(AppError::Library("GetDIBits failed to extract image data".to_string()));
        }

        // Open clipboard with backoff retry
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(0 as HWND) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        if !opened {
            return Err(AppError::Library("Failed to open Windows Clipboard".to_string()));
        }

        EmptyClipboard();
        SetClipboardData(8, h_mem as isize); // CF_DIB = 8
        CloseClipboard();
    }

    Ok(())
}
