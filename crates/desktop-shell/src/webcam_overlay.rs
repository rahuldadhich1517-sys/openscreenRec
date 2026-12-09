use crate::toolbar_renderer::clamp_toolbar_position;
use screenrec_capture::{CameraSessionCoordinator, WebcamFrame};
use screenrec_core::config::{WebcamConfig, WebcamPosition, WebcamShape, WebcamSize};
use screenrec_core::geometry::{Point, Rect};
use screenrec_display::DisplayManager;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, LoadCursorW, RegisterClassExW,
    SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, GWLP_USERDATA, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_CAPTURECHANGED, WM_DESTROY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;
const TIMER_ID_OVERLAY_FRAME: usize = 2;
const SHADOW_PAD: i32 = 6;

pub struct OverlayState {
    pub visible: bool,
    pub config: WebcamConfig,
    pub position: Option<Point>,
    pub coordinator: Option<Arc<CameraSessionCoordinator>>,
    pub is_dragging: bool,
    pub drag_start_cursor: POINT,
    pub drag_start_win: Point,
    pub last_seq: u64,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            visible: false,
            config: WebcamConfig::default(),
            position: None,
            coordinator: None,
            is_dragging: false,
            drag_start_cursor: POINT { x: 0, y: 0 },
            drag_start_win: Point::new(0, 0),
            last_seq: u64::MAX,
        }
    }
}

pub fn overlay_content_size(size: WebcamSize) -> i32 {
    match size {
        WebcamSize::Small => 144,
        WebcamSize::Medium => 200,
        WebcamSize::Large => 272,
    }
}

pub fn default_overlay_position(config: &WebcamConfig, bounds: Rect) -> Point {
    let win_sz = overlay_content_size(config.size) + SHADOW_PAD * 2;
    let margin = 24;
    let x = match config.position {
        WebcamPosition::TopLeft | WebcamPosition::BottomLeft => bounds.x + margin,
        WebcamPosition::TopRight | WebcamPosition::BottomRight => {
            bounds.x + bounds.width as i32 - win_sz - margin - 68
        }
    };
    let y = match config.position {
        WebcamPosition::TopLeft | WebcamPosition::TopRight => bounds.y + margin,
        WebcamPosition::BottomLeft | WebcamPosition::BottomRight => {
            bounds.y + bounds.height as i32 - win_sz - margin
        }
    };
    clamp_toolbar_position(x, y, win_sz, win_sz, bounds)
}

pub fn render_overlay_bgra(
    frame: Option<&WebcamFrame>,
    config: &WebcamConfig,
) -> (i32, i32, Vec<u8>) {
    let content = overlay_content_size(config.size);
    let win_sz = content + SHADOW_PAD * 2;
    let mut pixels = vec![0u8; (win_sz * win_sz * 4) as usize];

    let radius = match config.shape {
        WebcamShape::Circle => content as f32 * 0.5,
        WebcamShape::RoundedRect => 18.0,
    };

    let cx = win_sz as f32 * 0.5;
    let cy = win_sz as f32 * 0.5;
    let half = content as f32 * 0.5;

    // Precompute aspect-ratio-preserving center-crop mapping from source frame
    let (src_w, src_h, crop_x0, crop_y0, crop_w, crop_h) = if let Some(f) = frame {
        let fw = f.width.max(1) as f32;
        let fh = f.height.max(1) as f32;
        let side = fw.min(fh);
        let cx0 = (fw - side) * 0.5;
        let cy0 = (fh - side) * 0.5;
        (f.width, f.height, cx0, cy0, side, side)
    } else {
        (0, 0, 0.0, 0.0, 1.0, 1.0)
    };

    for py in 0..win_sz {
        for px in 0..win_sz {
            let pxf = px as f32 + 0.5;
            let pyf = py as f32 + 0.5;
            let dx = pxf - cx;
            let dy = pyf - cy;

            let qx = dx.abs() - (half - radius);
            let qy = dy.abs() - (half - radius);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;

            let idx = ((py * win_sz + px) * 4) as usize;

            if dist > 5.0 {
                continue;
            }

            let mut out_r = 0.0f32;
            let mut out_g = 0.0f32;
            let mut out_b = 0.0f32;
            let mut out_a = 0.0f32;

            // Soft drop shadow outside the shape
            if dist > 0.0 {
                let s_cov = (1.0 - dist / 5.0).powi(2) * 0.45;
                out_a = s_cov;
            }

            let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
            if fill_cov > 0.0 {
                let (sr, sg, sb) = if let Some(f) = frame {
                    let u = ((pxf - SHADOW_PAD as f32) / content as f32).clamp(0.0, 0.9999);
                    let v = ((pyf - SHADOW_PAD as f32) / content as f32).clamp(0.0, 0.9999);
                    let u_eff = if config.mirror { 1.0 - u } else { u };
                    let sx = ((crop_x0 + u_eff * crop_w) as u32).min(src_w.saturating_sub(1));
                    let sy = ((crop_y0 + v * crop_h) as u32).min(src_h.saturating_sub(1));
                    let off = (sy as usize) * (f.row_pitch as usize) + (sx as usize) * 4;
                    if off + 3 < f.data.len() {
                        (f.data[off + 2] as f32, f.data[off + 1] as f32, f.data[off] as f32)
                    } else {
                        (26.0, 29.0, 36.0)
                    }
                } else {
                    // Clean dark placeholder while camera initializes
                    let inner_d = (dx.hypot(dy) - 14.0).abs();
                    if inner_d < 1.5 {
                        (96.0, 165.0, 250.0)
                    } else {
                        (26.0, 29.0, 36.0)
                    }
                };

                // Composite fill over any shadow
                let inv = 1.0 - fill_cov;
                out_r = sr * fill_cov + out_r * inv;
                out_g = sg * fill_cov + out_g * inv;
                out_b = sb * fill_cov + out_b * inv;
                out_a = fill_cov + out_a * inv;
            }

            // Crisp 2px border ring along the edge
            let outer = (0.5 - dist).clamp(0.0, 1.0);
            let inner = (0.5 - (dist + 2.0)).clamp(0.0, 1.0);
            let border_cov = (outer - inner).clamp(0.0, 1.0);
            if border_cov > 0.0 {
                let ba = border_cov * 0.92;
                let inv = 1.0 - ba;
                out_r = 255.0 * ba + out_r * inv;
                out_g = 255.0 * ba + out_g * inv;
                out_b = 255.0 * ba + out_b * inv;
                out_a = ba + out_a * inv;
            }

            pixels[idx] = (out_b * out_a).clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = (out_g * out_a).clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = (out_r * out_a).clamp(0.0, 255.0) as u8;
            pixels[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
        }
    }

    (win_sz, win_sz, pixels)
}

unsafe fn upload_overlay(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8]) {
    let screen_dc = GetDC(0);
    let mem_dc = CreateCompatibleDC(screen_dc);

    let mut bmi = std::mem::zeroed::<BITMAPINFO>();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
    if hbmp != 0 && !bits.is_null() {
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        if dst.len() == bgra.len() {
            dst.copy_from_slice(bgra);
        }
        let old_bmp = SelectObject(mem_dc, hbmp);
        let mut pt_dst = POINT { x, y };
        let mut sz = SIZE { cx: w, cy: h };
        let mut pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        UpdateLayeredWindow(
            hwnd,
            screen_dc,
            &mut pt_dst,
            &mut sz,
            mem_dc,
            &mut pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
        SelectObject(mem_dc, old_bmp);
        DeleteObject(hbmp);
    }

    DeleteDC(mem_dc);
    ReleaseDC(0, screen_dc);
}

pub unsafe fn create_overlay_window(
    hinstance: isize,
    owner: HWND,
    state: Arc<Mutex<OverlayState>>,
) -> HWND {
    let class_name: Vec<u16> = "OpenScreenRec_WebcamOverlay"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let cursor = LoadCursorW(0, IDC_ARROW);

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(overlay_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: 0,
        hCursor: cursor,
        hbrBackground: 0,
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: 0,
    };
    RegisterClassExW(&wc);

    let state_ptr = Arc::into_raw(state) as isize;
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        class_name.as_ptr(),
        [0u16].as_ptr(),
        WS_POPUP,
        0,
        0,
        212,
        212,
        owner,
        0,
        hinstance,
        std::ptr::null(),
    );

    if hwnd != 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
        // Exclude desktop preview window from screen capture so PipCompositor doesn't double-capture it
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    } else {
        let _ = Arc::from_raw(state_ptr as *const Mutex<OverlayState>);
    }
    hwnd
}

pub unsafe fn sync_overlay_window(hwnd: HWND, state: &Mutex<OverlayState>) {
    if hwnd == 0 {
        return;
    }
    let (visible, config, pos, coord) = {
        let mut s = state.lock().unwrap();
        let bounds = DisplayManager::virtual_screen_bounds();
        let win_sz = overlay_content_size(s.config.size) + SHADOW_PAD * 2;
        let p = s
            .position
            .unwrap_or_else(|| default_overlay_position(&s.config, bounds));
        let clamped = clamp_toolbar_position(p.x, p.y, win_sz, win_sz, bounds);
        s.position = Some(clamped);
        (s.visible, s.config.clone(), clamped, s.coordinator.clone())
    };

    if !visible {
        KillTimer(hwnd, TIMER_ID_OVERLAY_FRAME);
        ShowWindow(hwnd, SW_HIDE);
        return;
    }

    let frame = coord.and_then(|c| c.latest_active_frame());
    if let Some(ref f) = frame {
        if let Ok(mut s) = state.lock() {
            s.last_seq = f.sequence_number;
        }
    }
    let (w, h, pixels) = render_overlay_bgra(frame.as_deref(), &config);
    upload_overlay(hwnd, pos.x, pos.y, w, h, &pixels);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(hwnd, TIMER_ID_OVERLAY_FRAME, 33, None);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if ptr == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &*(ptr as *const Mutex<OverlayState>);

    match msg {
        WM_TIMER => {
            if wparam == TIMER_ID_OVERLAY_FRAME {
                let (visible, config, pos, coord, last_seq) = {
                    let s = state.lock().unwrap();
                    (
                        s.visible,
                        s.config.clone(),
                        s.position.unwrap_or_else(|| Point::new(0, 0)),
                        s.coordinator.clone(),
                        s.last_seq,
                    )
                };
                if visible {
                    let frame = coord.and_then(|c| c.latest_active_frame());
                    let new_seq = frame.as_ref().map(|f| f.sequence_number).unwrap_or(u64::MAX);
                    if new_seq != last_seq || frame.is_none() {
                        if let Ok(mut s) = state.lock() {
                            s.last_seq = new_seq;
                        }
                        let (w, h, pixels) = render_overlay_bgra(frame.as_deref(), &config);
                        upload_overlay(hwnd, pos.x, pos.y, w, h, &pixels);
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            let mut cur = POINT { x: 0, y: 0 };
            windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cur);
            {
                let mut s = state.lock().unwrap();
                s.is_dragging = true;
                s.drag_start_cursor = cur;
                s.drag_start_win = s.position.unwrap_or_else(|| Point::new(0, 0));
            }
            SetCapture(hwnd);
            return 0;
        }
        WM_MOUSEMOVE => {
            let (is_dragging, start_cur, start_win, size) = {
                let s = state.lock().unwrap();
                (s.is_dragging, s.drag_start_cursor, s.drag_start_win, s.config.size)
            };
            if is_dragging {
                let mut cur = POINT { x: 0, y: 0 };
                windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cur);
                let dx = cur.x - start_cur.x;
                let dy = cur.y - start_cur.y;
                let win_sz = overlay_content_size(size) + SHADOW_PAD * 2;
                let bounds = DisplayManager::virtual_screen_bounds();
                let clamped = clamp_toolbar_position(
                    start_win.x + dx,
                    start_win.y + dy,
                    win_sz,
                    win_sz,
                    bounds,
                );
                {
                    let mut s = state.lock().unwrap();
                    s.position = Some(clamped);
                }
                SetWindowPos(
                    hwnd,
                    0 as HWND,
                    clamped.x,
                    clamped.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let was_dragging = {
                let mut s = state.lock().unwrap();
                let wd = s.is_dragging;
                s.is_dragging = false;
                wd
            };
            if was_dragging {
                ReleaseCapture();
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            let mut s = state.lock().unwrap();
            s.is_dragging = false;
            return 0;
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ID_OVERLAY_FRAME);
            let _ = Arc::from_raw(ptr as *const Mutex<OverlayState>);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_overlay_placeholder_and_frame_with_mirror() {
        let cfg = WebcamConfig {
            enabled: true,
            show_overlay: true,
            shape: WebcamShape::Circle,
            size: WebcamSize::Small,
            mirror: true,
            ..WebcamConfig::default()
        };
        let (w, h, px) = render_overlay_bgra(None, &cfg);
        assert_eq!(w, h);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(px.iter().any(|&b| b != 0));

        // 2x2 synthetic BGRA frame: left pixel red, right pixel blue
        let frame = WebcamFrame {
            width: 2,
            height: 2,
            row_pitch: 8,
            data: Arc::from(vec![
                0, 0, 255, 255, 255, 0, 0, 255, // row 0: red, blue
                0, 0, 255, 255, 255, 0, 0, 255, // row 1: red, blue
            ]),
            imf_pts_100ns: 0,
            qpc_receipt_100ns: 0,
            sequence_number: 1,
        };
        let (fw, fh, fpx) = render_overlay_bgra(Some(&frame), &cfg);
        assert_eq!(fw, w);
        assert_eq!(fh, h);
        assert!(fpx.iter().any(|&b| b != 0));
    }

    #[test]
    fn test_default_overlay_position_is_clamped_within_bounds() {
        let cfg = WebcamConfig::default();
        let bounds = Rect::new(0, 0, 1920, 1080);
        let p = default_overlay_position(&cfg, bounds);
        assert!(p.x >= 0 && p.x < 1920);
        assert!(p.y >= 0 && p.y < 1080);
    }
}
