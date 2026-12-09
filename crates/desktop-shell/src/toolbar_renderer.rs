use screenrec_core::geometry::{Point, Rect};
use screenrec_core::state::RecordingState;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, TextOutW, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, FF_DONTCARE, FW_MEDIUM, FW_SEMIBOLD, OUT_DEFAULT_PRECIS,
    ANTIALIASED_QUALITY, TRANSPARENT,
};

pub const PILL_WIDTH: i32 = 56;
pub const SHADOW_PAD: i32 = 5;
pub const WIN_WIDTH: i32 = PILL_WIDTH + SHADOW_PAD * 2;
pub const COLLAPSED_WIDTH: i32 = 24;
pub const COLLAPSED_HEIGHT: i32 = 68;
pub const COLLAPSED_WIN_WIDTH: i32 = COLLAPSED_WIDTH + SHADOW_PAD;
pub const COLLAPSED_WIN_HEIGHT: i32 = COLLAPSED_HEIGHT + SHADOW_PAD * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarButtonId {
    Grip,
    RecordOrStop,
    PauseResume,
    Screenshot,
    Library,
    WebcamCapture,
    ShowWebcam,
    MicMute,
    SysMute,
    Settings,
    ExpandTab,
}

#[derive(Debug, Clone)]
pub struct ToolbarButton {
    pub id: ToolbarButtonId,
    pub rect: Rect, // In window-local coordinates
    pub label: &'static str,
    pub hotkey: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    pub win_width: i32,
    pub win_height: i32,
    pub pill_rect: Rect,
    pub timer_rect: Option<Rect>,
    pub dividers: Vec<(i32, i32, i32)>, // (x1, x2, y)
    pub buttons: Vec<ToolbarButton>,
}

#[derive(Debug, Clone)]
pub struct ToolbarRenderState {
    pub is_collapsed: bool,
    pub docked_left: bool,
    pub recording_state: RecordingState,
    pub elapsed_secs: u64,
    pub mic_muted: bool,
    pub sys_muted: bool,
    pub device_fault: bool,
    pub webcam_enabled: bool,
    pub show_webcam: bool,
    pub webcam_ready: bool,
    pub webcam_fault: bool,
    pub hovered_button: Option<ToolbarButtonId>,
}

pub fn clamp_toolbar_position(x: i32, y: i32, win_w: i32, win_h: i32, bounds: Rect) -> Point {
    let min_x = bounds.x;
    let max_x = (bounds.x + bounds.width as i32 - win_w).max(min_x);
    let min_y = bounds.y;
    let max_y = (bounds.y + bounds.height as i32 - win_h).max(min_y);
    Point::new(x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

pub fn compute_layout(state: &ToolbarRenderState) -> ToolbarLayout {
    if state.is_collapsed {
        let pill_x = if state.docked_left { 0 } else { SHADOW_PAD };
        let pill_rect = Rect::new(pill_x, SHADOW_PAD, COLLAPSED_WIDTH as u32, COLLAPSED_HEIGHT as u32);
        return ToolbarLayout {
            win_width: COLLAPSED_WIN_WIDTH,
            win_height: COLLAPSED_WIN_HEIGHT,
            pill_rect,
            timer_rect: None,
            dividers: Vec::new(),
            buttons: vec![ToolbarButton {
                id: ToolbarButtonId::ExpandTab,
                rect: pill_rect,
                label: "Expand Toolbar",
                hotkey: None,
            }],
        };
    }

    let is_recording = matches!(
        state.recording_state,
        RecordingState::Recording | RecordingState::Paused | RecordingState::Finalizing
    );

    let pill_x = SHADOW_PAD;
    let pill_y = SHADOW_PAD;
    let btn_size = 38;
    let btn_x = pill_x + (PILL_WIDTH - btn_size) / 2;

    let mut y = pill_y + 10;
    let mut buttons = Vec::new();
    let mut dividers = Vec::new();

    // Top drag/collapse grip (•••)
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::Grip,
        rect: Rect::new(pill_x + 6, y, (PILL_WIDTH - 12) as u32, 16),
        label: "Drag to move · Click to tuck",
        hotkey: None,
    });
    y += 20;

    let timer_rect = if is_recording {
        // Dot + 00:42 timer
        let tr = Rect::new(pill_x + 4, y, (PILL_WIDTH - 8) as u32, 30);
        y += 34;

        // Pause / Resume
        buttons.push(ToolbarButton {
            id: ToolbarButtonId::PauseResume,
            rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
            label: if state.recording_state == RecordingState::Paused {
                "Resume"
            } else {
                "Pause"
            },
            hotkey: Some("Alt+Q"),
        });
        y += btn_size + 4;

        // Stop
        buttons.push(ToolbarButton {
            id: ToolbarButtonId::RecordOrStop,
            rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
            label: "Stop",
            hotkey: Some("Alt+S"),
        });
        y += btn_size + 8;

        dividers.push((pill_x + 15, pill_x + PILL_WIDTH - 15, y));
        y += 8;

        Some(tr)
    } else {
        // Record CTA circle
        buttons.push(ToolbarButton {
            id: ToolbarButtonId::RecordOrStop,
            rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
            label: "Record",
            hotkey: Some("Alt+S"),
        });
        y += btn_size + 8;

        dividers.push((pill_x + 15, pill_x + PILL_WIDTH - 15, y));
        y += 8;

        None
    };

    // Screenshot
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::Screenshot,
        rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
        label: "Screenshot",
        hotkey: None,
    });
    y += btn_size + 3;

    // Library (Idle only — "Only what you need" during recording)
    if !is_recording {
        buttons.push(ToolbarButton {
            id: ToolbarButtonId::Library,
            rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
            label: "Library",
            hotkey: None,
        });
        y += btn_size + 3;
    }

    // Webcam ON/OFF (recording-only capture + PiP toggle)
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::WebcamCapture,
        rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
        label: if !is_recording {
            "Webcam (Recording only)"
        } else if state.webcam_fault {
            "Webcam Issue"
        } else if state.webcam_enabled {
            "Webcam On"
        } else {
            "Webcam Off"
        },
        hotkey: None,
    });
    y += btn_size + 3;

    // Show Webcam ON/OFF (overlay visibility without disabling capture)
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::ShowWebcam,
        rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
        label: if state.show_webcam {
            "Hide Overlay"
        } else {
            "Show Overlay"
        },
        hotkey: None,
    });
    y += btn_size + 3;

    // Mic mute toggle
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::MicMute,
        rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
        label: if state.mic_muted { "Unmute Mic" } else { "Mute Mic" },
        hotkey: None,
    });
    y += btn_size + 3;

    // System Audio mute toggle
    buttons.push(ToolbarButton {
        id: ToolbarButtonId::SysMute,
        rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
        label: if state.sys_muted {
            "Unmute Audio"
        } else {
            "Mute Audio"
        },
        hotkey: None,
    });
    y += btn_size + 3;

    // Settings (Idle only)
    if !is_recording {
        y += 4;
        dividers.push((pill_x + 15, pill_x + PILL_WIDTH - 15, y));
        y += 8;

        buttons.push(ToolbarButton {
            id: ToolbarButtonId::Settings,
            rect: Rect::new(btn_x, y, btn_size as u32, btn_size as u32),
            label: "Settings",
            hotkey: None,
        });
        y += btn_size;
    }

    let pill_height = (y - pill_y) + 10;
    let pill_rect = Rect::new(pill_x, pill_y, PILL_WIDTH as u32, pill_height as u32);

    ToolbarLayout {
        win_width: WIN_WIDTH,
        win_height: pill_height + SHADOW_PAD * 2,
        pill_rect,
        timer_rect,
        dividers,
        buttons,
    }
}

pub fn hit_test(layout: &ToolbarLayout, x: i32, y: i32) -> Option<&ToolbarButton> {
    layout.buttons.iter().find(|b| {
        x >= b.rect.x
            && x < b.rect.x + b.rect.width as i32
            && y >= b.rect.y
            && y < b.rect.y + b.rect.height as i32
    })
}

pub fn format_elapsed(secs: u64) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{:02}:{:02}", h, m)
    } else {
        let m = secs / 60;
        let s = secs % 60;
        format!("{:02}:{:02}", m, s)
    }
}

#[derive(Clone, Copy)]
struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Rgba {
    const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

struct Canvas {
    w: i32,
    h: i32,
    pixels: Vec<u8>, // BGRA premultiplied
}

impl Canvas {
    fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            pixels: vec![0u8; (w * h * 4) as usize],
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, c: Rgba, cov: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || cov <= 0.001 {
            return;
        }
        let a = (c.a as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if a <= 0.001 {
            return;
        }
        let idx = ((y * self.w + x) * 4) as usize;
        let inv = 1.0 - a;
        let db = self.pixels[idx] as f32;
        let dg = self.pixels[idx + 1] as f32;
        let dr = self.pixels[idx + 2] as f32;
        let da = self.pixels[idx + 3] as f32;

        self.pixels[idx] = (c.b as f32 * a + db * inv).min(255.0) as u8;
        self.pixels[idx + 1] = (c.g as f32 * a + dg * inv).min(255.0) as u8;
        self.pixels[idx + 2] = (c.r as f32 * a + dr * inv).min(255.0) as u8;
        self.pixels[idx + 3] = (255.0 * a + da * inv).min(255.0) as u8;
    }

    fn fill_round_rect_custom(
        &mut self,
        rx: f32,
        ry: f32,
        rw: f32,
        rh: f32,
        r_tl: f32,
        r_tr: f32,
        r_br: f32,
        r_bl: f32,
        fill: Rgba,
        border: Option<(f32, Rgba)>,
        shadow: bool,
    ) {
        let pad = if shadow { 5.0 } else { 1.5 };
        let x0 = (rx - pad).floor().max(0.0) as i32;
        let y0 = (ry - pad).floor().max(0.0) as i32;
        let x1 = (rx + rw + pad).ceil().min(self.w as f32) as i32;
        let y1 = (ry + rh + pad).ceil().min(self.h as f32) as i32;

        let cx = rx + rw * 0.5;
        let cy = ry + rh * 0.5;
        let hw = rw * 0.5;
        let hh = rh * 0.5;

        for py in y0..y1 {
            for px in x0..x1 {
                let pxf = px as f32 + 0.5;
                let pyf = py as f32 + 0.5;
                let dx = pxf - cx;
                let dy = pyf - cy;
                let rad = if dx < 0.0 && dy < 0.0 {
                    r_tl
                } else if dx >= 0.0 && dy < 0.0 {
                    r_tr
                } else if dx >= 0.0 && dy >= 0.0 {
                    r_br
                } else {
                    r_bl
                };
                let qx = dx.abs() - (hw - rad);
                let qy = dy.abs() - (hh - rad);
                let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;

                if shadow && dist > 0.0 && dist < 4.5 {
                    let s_cov = (1.0 - dist / 4.5).powi(2) * 0.38;
                    self.blend_pixel(px, py, Rgba::new(0, 0, 0, 255), s_cov);
                }

                let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                if fill_cov > 0.0 {
                    self.blend_pixel(px, py, fill, fill_cov);
                }

                if let Some((bw, bc)) = border {
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                    let b_cov = (outer - inner).clamp(0.0, 1.0);
                    if b_cov > 0.0 {
                        self.blend_pixel(px, py, bc, b_cov);
                    }
                }
            }
        }
    }

    fn fill_round_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: Rgba,
        border: Option<(f32, Rgba)>,
        shadow: bool,
    ) {
        self.fill_round_rect_custom(x, y, w, h, r, r, r, r, fill, border, shadow);
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        let x0 = (cx - r - 1.5).floor().max(0.0) as i32;
        let y0 = (cy - r - 1.5).floor().max(0.0) as i32;
        let x1 = (cx + r + 1.5).ceil().min(self.w as f32) as i32;
        let y1 = (cy + r + 1.5).ceil().min(self.h as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                let d = ((px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy)) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, thickness: f32, c: Rgba) {
        let half = thickness * 0.5;
        let x0 = (cx - r - half - 1.5).floor().max(0.0) as i32;
        let y0 = (cy - r - half - 1.5).floor().max(0.0) as i32;
        let x1 = (cx + r + half + 1.5).ceil().min(self.w as f32) as i32;
        let y1 = (cy + r + half + 1.5).ceil().min(self.h as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                let d = ((px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) - r).abs() - half;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, thickness: f32, c: Rgba) {
        let half = thickness * 0.5;
        let min_x = x1.min(x2) - half - 1.5;
        let max_x = x1.max(x2) + half + 1.5;
        let min_y = y1.min(y2) - half - 1.5;
        let max_y = y1.max(y2) + half + 1.5;
        let vx = x2 - x1;
        let vy = y2 - y1;
        let len_sq = vx * vx + vy * vy;

        for py in (min_y.floor().max(0.0) as i32)..(max_y.ceil().min(self.h as f32) as i32) {
            for px in (min_x.floor().max(0.0) as i32)..(max_x.ceil().min(self.w as f32) as i32) {
                let wx = px as f32 + 0.5 - x1;
                let wy = py as f32 + 0.5 - y1;
                let t = if len_sq > 1e-6 {
                    ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dist = (wx - t * vx).hypot(wy - t * vy) - half;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn stroke_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, thickness: f32, c: Rgba) {
        self.fill_round_rect(
            x,
            y,
            w,
            h,
            r,
            Rgba::new(0, 0, 0, 0),
            Some((thickness, c)),
            false,
        );
    }

    fn fill_triangle(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), c: Rgba) {
        let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as i32;
        let max_x = p0.0.max(p1.0).max(p2.0).ceil().min(self.w as f32) as i32;
        let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as i32;
        let max_y = p0.1.max(p1.1).max(p2.1).ceil().min(self.h as f32) as i32;

        let edge = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| -> f32 {
            (p.0 - a.0) * (b.1 - a.1) - (p.1 - a.1) * (b.0 - a.0)
        };
        let area = edge(p0, p1, p2);
        let sign = if area >= 0.0 { 1.0 } else { -1.0 };

        for py in min_y..max_y {
            for px in min_x..max_x {
                // 4x supersampling for clean anti-aliased edges
                let mut inside = 0;
                for sy in [0.25, 0.75] {
                    for sx in [0.25, 0.75] {
                        let p = (px as f32 + sx, py as f32 + sy);
                        if edge(p0, p1, p) * sign >= 0.0
                            && edge(p1, p2, p) * sign >= 0.0
                            && edge(p2, p0, p) * sign >= 0.0
                        {
                            inside += 1;
                        }
                    }
                }
                if inside > 0 {
                    self.blend_pixel(px, py, c, inside as f32 / 4.0);
                }
            }
        }
    }

    fn draw_text_centered(&mut self, text: &str, cx: i32, top_y: i32, font_name: &str, height: i32, bold: bool, c: Rgba) {
        let (tw, th, mask) = rasterize_text(text, font_name, height, bold);
        if tw == 0 || th == 0 {
            return;
        }
        let start_x = cx - tw / 2;
        for row in 0..th {
            for col in 0..tw {
                let cov = mask[(row * tw + col) as usize] as f32 / 255.0;
                if cov > 0.01 {
                    self.blend_pixel(start_x + col, top_y + row, c, cov);
                }
            }
        }
    }

    fn draw_text_at(&mut self, text: &str, x: i32, y: i32, font_name: &str, height: i32, bold: bool, c: Rgba) {
        let (tw, th, mask) = rasterize_text(text, font_name, height, bold);
        for row in 0..th {
            for col in 0..tw {
                let cov = mask[(row * tw + col) as usize] as f32 / 255.0;
                if cov > 0.01 {
                    self.blend_pixel(x + col, y + row, c, cov);
                }
            }
        }
    }
}

pub fn measure_text(text: &str, font_name: &str, height: i32, bold: bool) -> (i32, i32) {
    let wide_text: Vec<u16> = text.encode_utf16().collect();
    if wide_text.is_empty() {
        return (0, 0);
    }
    let wide_font: Vec<u16> = font_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hdc = CreateCompatibleDC(0);
        let hfont = CreateFontW(
            -height,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD as i32 } else { FW_MEDIUM as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wide_font.as_ptr(),
        );
        let old_font = SelectObject(hdc, hfont);
        let mut sz = std::mem::zeroed();
        GetTextExtentPoint32W(hdc, wide_text.as_ptr(), wide_text.len() as i32, &mut sz);
        SelectObject(hdc, old_font);
        DeleteObject(hfont);
        DeleteDC(hdc);
        (sz.cx, sz.cy)
    }
}

fn rasterize_text(text: &str, font_name: &str, height: i32, bold: bool) -> (i32, i32, Vec<u8>) {
    let wide_text: Vec<u16> = text.encode_utf16().collect();
    if wide_text.is_empty() {
        return (0, 0, Vec::new());
    }
    let wide_font: Vec<u16> = font_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hdc = CreateCompatibleDC(0);
        let hfont = CreateFontW(
            -height,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD as i32 } else { FW_MEDIUM as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wide_font.as_ptr(),
        );
        let old_font = SelectObject(hdc, hfont);
        let mut sz = std::mem::zeroed();
        GetTextExtentPoint32W(hdc, wide_text.as_ptr(), wide_text.len() as i32, &mut sz);
        let w = sz.cx.max(1);
        let h = sz.cy.max(1);

        let mut bmi = std::mem::zeroed::<BITMAPINFO>();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
        if hbmp == 0 || bits.is_null() {
            SelectObject(hdc, old_font);
            DeleteObject(hfont);
            DeleteDC(hdc);
            return (0, 0, Vec::new());
        }

        let old_bmp = SelectObject(hdc, hbmp);
        let raw = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        raw.fill(0);

        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x00FFFFFF);
        TextOutW(hdc, 0, 0, wide_text.as_ptr(), wide_text.len() as i32);

        let mut mask = Vec::with_capacity((w * h) as usize);
        for px in raw.chunks_exact(4) {
            let lum = ((px[2] as u32 * 77 + px[1] as u32 * 150 + px[0] as u32 * 29) >> 8) as u8;
            mask.push(lum);
        }

        SelectObject(hdc, old_bmp);
        DeleteObject(hbmp);
        SelectObject(hdc, old_font);
        DeleteObject(hfont);
        DeleteDC(hdc);
        (w, h, mask)
    }
}

pub fn render_toolbar(state: &ToolbarRenderState) -> (ToolbarLayout, Vec<u8>) {
    let layout = compute_layout(state);
    let mut c = Canvas::new(layout.win_width, layout.win_height);

    let bg = Rgba::new(26, 29, 36, 248); // #1A1D24
    let border = Rgba::new(45, 50, 62, 255); // #2D323E
    let divider_col = Rgba::new(45, 50, 62, 230);
    let hover_bg = Rgba::new(39, 44, 54, 255); // #272C36
    let icon_fg = Rgba::new(229, 231, 235, 255); // #E5E7EB
    let muted_fg = Rgba::new(113, 118, 128, 255); // #717680
    let coral = Rgba::new(229, 72, 77, 255); // #E5484D
    let coral_hover = Rgba::new(239, 85, 90, 255);

    if state.is_collapsed {
        let p = layout.pill_rect;
        if state.docked_left {
            c.fill_round_rect_custom(
                p.x as f32,
                p.y as f32,
                p.width as f32,
                p.height as f32,
                0.0,
                12.0,
                12.0,
                0.0,
                bg,
                Some((1.0, border)),
                true,
            );
        } else {
            c.fill_round_rect_custom(
                p.x as f32,
                p.y as f32,
                p.width as f32,
                p.height as f32,
                12.0,
                0.0,
                0.0,
                12.0,
                bg,
                Some((1.0, border)),
                true,
            );
        }

        let cx = p.x as f32 + p.width as f32 * 0.5;
        let cy = p.y as f32 + p.height as f32 * 0.5;
        let chev_col = if state.hovered_button == Some(ToolbarButtonId::ExpandTab) {
            Rgba::new(255, 255, 255, 255)
        } else {
            Rgba::new(156, 163, 175, 255)
        };
        if state.docked_left {
            c.draw_line(cx - 2.5, cy - 4.5, cx + 2.5, cy, 1.8, chev_col);
            c.draw_line(cx + 2.5, cy, cx - 2.5, cy + 4.5, 1.8, chev_col);
        } else {
            c.draw_line(cx + 2.5, cy - 4.5, cx - 2.5, cy, 1.8, chev_col);
            c.draw_line(cx - 2.5, cy, cx + 2.5, cy + 4.5, 1.8, chev_col);
        }

        // Recording indicator dot if collapsed while recording
        if matches!(
            state.recording_state,
            RecordingState::Recording | RecordingState::Paused
        ) {
            let dot_col = if state.recording_state == RecordingState::Paused {
                Rgba::new(245, 158, 11, 255)
            } else {
                coral
            };
            c.fill_circle(cx, p.y as f32 + 14.0, 3.0, dot_col);
        }

        return (layout, c.pixels);
    }

    // Expanded Pill
    let p = layout.pill_rect;
    c.fill_round_rect(
        p.x as f32,
        p.y as f32,
        p.width as f32,
        p.height as f32,
        28.0,
        bg,
        Some((1.0, border)),
        true,
    );

    // Dividers
    for &(x1, x2, dy) in &layout.dividers {
        c.draw_line(x1 as f32, dy as f32, x2 as f32, dy as f32, 1.0, divider_col);
    }

    // Recording Timer + Status Dot
    if let Some(tr) = layout.timer_rect {
        let cx = tr.x as f32 + tr.width as f32 * 0.5;
        let is_paused = state.recording_state == RecordingState::Paused;
        let dot_col = if is_paused {
            Rgba::new(245, 158, 11, 255)
        } else {
            coral
        };
        c.fill_circle(cx, tr.y as f32 + 5.0, 3.5, dot_col);
        let timer_str = format_elapsed(state.elapsed_secs);
        let timer_col = if is_paused {
            Rgba::new(251, 191, 36, 255)
        } else {
            Rgba::new(248, 113, 113, 255)
        };
        c.draw_text_centered(&timer_str, cx as i32, tr.y + 13, "Consolas", 12, true, timer_col);
    }

    let is_recording = matches!(
        state.recording_state,
        RecordingState::Recording | RecordingState::Paused | RecordingState::Finalizing
    );

    for btn in &layout.buttons {
        let hovered = state.hovered_button == Some(btn.id);
        let bx = btn.rect.x as f32;
        let by = btn.rect.y as f32;
        let bw = btn.rect.width as f32;
        let bh = btn.rect.height as f32;
        let cx = bx + bw * 0.5;
        let cy = by + bh * 0.5;

        match btn.id {
            ToolbarButtonId::Grip => {
                let dot_col = if hovered { icon_fg } else { muted_fg };
                c.fill_circle(cx - 6.0, cy, 1.6, dot_col);
                c.fill_circle(cx, cy, 1.6, dot_col);
                c.fill_circle(cx + 6.0, cy, 1.6, dot_col);
            }
            ToolbarButtonId::RecordOrStop => {
                let fill = if hovered { coral_hover } else { coral };
                if is_recording {
                    c.fill_round_rect(bx, by, bw, bh, 12.0, fill, None, false);
                    c.fill_round_rect(cx - 5.5, cy - 5.5, 11.0, 11.0, 2.0, Rgba::new(255, 255, 255, 255), None, false);
                } else {
                    c.fill_circle(cx, cy, bw * 0.5, fill);
                    c.stroke_circle(cx, cy, 8.5, 1.8, Rgba::new(255, 255, 255, 255));
                    c.fill_circle(cx, cy, 3.3, Rgba::new(255, 255, 255, 255));
                }
            }
            ToolbarButtonId::PauseResume => {
                if hovered {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, hover_bg, None, false);
                }
                if state.recording_state == RecordingState::Paused {
                    c.fill_triangle(
                        (cx - 4.5, cy - 6.5),
                        (cx + 6.0, cy),
                        (cx - 4.5, cy + 6.5),
                        Rgba::new(52, 211, 153, 255),
                    );
                } else {
                    c.fill_round_rect(cx - 5.5, cy - 6.5, 3.5, 13.0, 1.2, icon_fg, None, false);
                    c.fill_round_rect(cx + 2.0, cy - 6.5, 3.5, 13.0, 1.2, icon_fg, None, false);
                }
            }
            ToolbarButtonId::Screenshot => {
                if hovered {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, hover_bg, None, false);
                }
                draw_screenshot_icon(&mut c, cx, cy, icon_fg);
            }
            ToolbarButtonId::Library => {
                if hovered {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, hover_bg, None, false);
                }
                draw_folder_icon(&mut c, cx, cy, icon_fg);
            }
            ToolbarButtonId::WebcamCapture => {
                let (bg_col, fg_col) = if !is_recording {
                    (None, Rgba::new(72, 77, 88, 255))
                } else if state.webcam_fault {
                    (Some(Rgba::new(245, 158, 11, 42)), Rgba::new(251, 191, 36, 255))
                } else if state.webcam_enabled {
                    (Some(Rgba::new(59, 130, 246, 46)), Rgba::new(96, 165, 250, 255))
                } else {
                    (if hovered { Some(hover_bg) } else { None }, muted_fg)
                };
                if let Some(bgc) = bg_col {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, bgc, None, false);
                }
                draw_camera_icon(&mut c, cx, cy, fg_col, !is_recording || !state.webcam_enabled);
            }
            ToolbarButtonId::ShowWebcam => {
                let (bg_col, fg_col) = if !state.webcam_enabled {
                    (if hovered { Some(hover_bg) } else { None }, Rgba::new(82, 88, 100, 255))
                } else if state.show_webcam {
                    (Some(Rgba::new(56, 189, 248, 42)), Rgba::new(56, 189, 248, 255))
                } else {
                    (if hovered { Some(hover_bg) } else { None }, Rgba::new(156, 163, 175, 255))
                };
                if let Some(bgc) = bg_col {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, bgc, None, false);
                }
                draw_eye_icon(&mut c, cx, cy, fg_col, !state.show_webcam);
            }
            ToolbarButtonId::MicMute => {
                let (bg_col, fg_col) = if state.mic_muted {
                    (Some(Rgba::new(239, 68, 68, 40)), Rgba::new(248, 113, 113, 255))
                } else {
                    (if hovered { Some(hover_bg) } else { None }, icon_fg)
                };
                if let Some(bgc) = bg_col {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, bgc, None, false);
                }
                draw_mic_icon(&mut c, cx, cy, fg_col, state.mic_muted);
            }
            ToolbarButtonId::SysMute => {
                let (bg_col, fg_col) = if state.sys_muted {
                    (Some(Rgba::new(245, 158, 11, 40)), Rgba::new(251, 191, 36, 255))
                } else {
                    (if hovered { Some(hover_bg) } else { None }, icon_fg)
                };
                if let Some(bgc) = bg_col {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, bgc, None, false);
                }
                draw_speaker_icon(&mut c, cx, cy, fg_col, state.sys_muted);
            }
            ToolbarButtonId::Settings => {
                if hovered {
                    c.fill_round_rect(bx, by, bw, bh, 11.0, hover_bg, None, false);
                }
                draw_sliders_icon(&mut c, cx, cy, icon_fg);
            }
            ToolbarButtonId::ExpandTab => {}
        }
    }

    (layout, c.pixels)
}

pub fn render_tooltip(label: &str, hotkey: Option<&str>) -> (i32, i32, Vec<u8>) {
    let (lw, lh) = measure_text(label, "Segoe UI", 13, false);
    let (hw, hh) = if let Some(hk) = hotkey {
        measure_text(hk, "Segoe UI", 11, true)
    } else {
        (0, 0)
    };

    let pad_x = 10;
    let pad_y = 6;
    let badge_pad_x = 6;
    let gap = if hotkey.is_some() { 8 } else { 0 };
    let badge_w = if hotkey.is_some() { hw + badge_pad_x * 2 } else { 0 };
    let box_w = pad_x * 2 + lw + gap + badge_w;
    let box_h = (lh.max(hh) + pad_y * 2).max(28);

    let win_w = box_w + SHADOW_PAD * 2;
    let win_h = box_h + SHADOW_PAD * 2;
    let mut c = Canvas::new(win_w, win_h);

    c.fill_round_rect(
        SHADOW_PAD as f32,
        SHADOW_PAD as f32,
        box_w as f32,
        box_h as f32,
        8.0,
        Rgba::new(244, 245, 247, 252),
        Some((1.0, Rgba::new(220, 223, 228, 255))),
        true,
    );

    let text_y = SHADOW_PAD + (box_h - lh) / 2;
    c.draw_text_at(label, SHADOW_PAD + pad_x, text_y, "Segoe UI", 13, false, Rgba::new(24, 24, 27, 255));

    if let Some(hk) = hotkey {
        let bx = SHADOW_PAD + pad_x + lw + gap;
        let bh = hh + 6;
        let by = SHADOW_PAD + (box_h - bh) / 2;
        c.fill_round_rect(
            bx as f32,
            by as f32,
            badge_w as f32,
            bh as f32,
            4.0,
            Rgba::new(226, 228, 233, 255),
            None,
            false,
        );
        let hy = SHADOW_PAD + (box_h - hh) / 2;
        c.draw_text_at(hk, bx + badge_pad_x, hy, "Segoe UI", 11, true, Rgba::new(63, 63, 70, 255));
    }

    (win_w, win_h, c.pixels)
}

fn draw_screenshot_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba) {
    let s = 7.0;
    let arm = 3.5;
    let t = 1.6;
    // Top-left
    c.draw_line(cx - s, cy - s + arm, cx - s, cy - s, t, col);
    c.draw_line(cx - s, cy - s, cx - s + arm, cy - s, t, col);
    // Top-right
    c.draw_line(cx + s - arm, cy - s, cx + s, cy - s, t, col);
    c.draw_line(cx + s, cy - s, cx + s, cy - s + arm, t, col);
    // Bottom-left
    c.draw_line(cx - s, cy + s - arm, cx - s, cy + s, t, col);
    c.draw_line(cx - s, cy + s, cx - s + arm, cy + s, t, col);
    // Bottom-right
    c.draw_line(cx + s - arm, cy + s, cx + s, cy + s, t, col);
    c.draw_line(cx + s, cy + s - arm, cx + s, cy + s, t, col);
    // Center lens circle
    c.stroke_circle(cx, cy, 2.7, 1.5, col);
}

fn draw_folder_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba) {
    let t = 1.5;
    c.stroke_round_rect(cx - 7.5, cy - 4.5, 15.0, 10.5, 2.0, t, col);
    c.draw_line(cx - 7.0, cy - 4.5, cx - 5.5, cy - 6.5, t, col);
    c.draw_line(cx - 5.5, cy - 6.5, cx - 1.5, cy - 6.5, t, col);
    c.draw_line(cx - 1.5, cy - 6.5, cx + 0.5, cy - 4.5, t, col);
}

fn draw_camera_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba, slashed: bool) {
    let t = 1.5;
    c.stroke_round_rect(cx - 7.5, cy - 4.5, 10.5, 9.0, 2.0, t, col);
    // Lens triangle on right
    c.draw_line(cx + 3.5, cy - 2.0, cx + 7.5, cy - 4.0, t, col);
    c.draw_line(cx + 7.5, cy - 4.0, cx + 7.5, cy + 4.0, t, col);
    c.draw_line(cx + 7.5, cy + 4.0, cx + 3.5, cy + 2.0, t, col);
    if slashed {
        c.draw_line(cx - 7.5, cy - 7.0, cx + 7.5, cy + 7.0, 1.6, col);
    }
}

fn draw_eye_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba, slashed: bool) {
    let t = 1.5;
    // Upper and lower eye arcs approximated with 2-segment curves
    c.draw_line(cx - 8.0, cy, cx - 3.5, cy - 4.5, t, col);
    c.draw_line(cx - 3.5, cy - 4.5, cx + 3.5, cy - 4.5, t, col);
    c.draw_line(cx + 3.5, cy - 4.5, cx + 8.0, cy, t, col);

    c.draw_line(cx - 8.0, cy, cx - 3.5, cy + 4.5, t, col);
    c.draw_line(cx - 3.5, cy + 4.5, cx + 3.5, cy + 4.5, t, col);
    c.draw_line(cx + 3.5, cy + 4.5, cx + 8.0, cy, t, col);

    c.stroke_circle(cx, cy, 2.4, 1.5, col);
    if slashed {
        c.draw_line(cx - 7.5, cy - 6.5, cx + 7.5, cy + 6.5, 1.6, col);
    }
}

fn draw_mic_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba, slashed: bool) {
    let t = 1.5;
    c.stroke_round_rect(cx - 2.8, cy - 7.0, 5.6, 8.5, 2.8, t, col);
    // U-cradle
    c.draw_line(cx - 5.5, cy - 1.0, cx - 5.5, cy + 2.0, t, col);
    c.draw_line(cx - 5.5, cy + 2.0, cx - 2.5, cy + 4.5, t, col);
    c.draw_line(cx - 2.5, cy + 4.5, cx + 2.5, cy + 4.5, t, col);
    c.draw_line(cx + 2.5, cy + 4.5, cx + 5.5, cy + 2.0, t, col);
    c.draw_line(cx + 5.5, cy + 2.0, cx + 5.5, cy - 1.0, t, col);
    // Stand
    c.draw_line(cx, cy + 4.5, cx, cy + 7.5, t, col);
    c.draw_line(cx - 3.0, cy + 7.5, cx + 3.0, cy + 7.5, t, col);
    if slashed {
        c.draw_line(cx - 7.0, cy - 6.5, cx + 7.0, cy + 6.5, 1.6, col);
    }
}

fn draw_speaker_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba, slashed: bool) {
    let t = 1.5;
    c.draw_line(cx - 7.0, cy - 2.5, cx - 3.5, cy - 2.5, t, col);
    c.draw_line(cx - 3.5, cy - 2.5, cx + 0.5, cy - 6.0, t, col);
    c.draw_line(cx + 0.5, cy - 6.0, cx + 0.5, cy + 6.0, t, col);
    c.draw_line(cx + 0.5, cy + 6.0, cx - 3.5, cy + 2.5, t, col);
    c.draw_line(cx - 3.5, cy + 2.5, cx - 7.0, cy + 2.5, t, col);
    c.draw_line(cx - 7.0, cy + 2.5, cx - 7.0, cy - 2.5, t, col);
    if slashed {
        c.draw_line(cx + 3.0, cy - 3.0, cx + 7.5, cy + 3.0, t, col);
        c.draw_line(cx + 7.5, cy - 3.0, cx + 3.0, cy + 3.0, t, col);
    } else {
        c.draw_line(cx + 3.5, cy - 3.0, cx + 5.0, cy, t, col);
        c.draw_line(cx + 5.0, cy, cx + 3.5, cy + 3.0, t, col);
        c.draw_line(cx + 6.0, cy - 5.0, cx + 8.0, cy, t, col);
        c.draw_line(cx + 8.0, cy, cx + 6.0, cy + 5.0, t, col);
    }
}

fn draw_sliders_icon(c: &mut Canvas, cx: f32, cy: f32, col: Rgba) {
    let t = 1.5;
    c.draw_line(cx - 7.5, cy - 3.5, cx + 7.5, cy - 3.5, t, col);
    c.fill_circle(cx - 2.5, cy - 3.5, 2.3, col);
    c.draw_line(cx - 7.5, cy + 3.5, cx + 7.5, cy + 3.5, t, col);
    c.fill_circle(cx + 2.5, cy + 3.5, 2.3, col);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state() -> ToolbarRenderState {
        ToolbarRenderState {
            is_collapsed: false,
            docked_left: false,
            recording_state: RecordingState::Idle,
            elapsed_secs: 0,
            mic_muted: false,
            sys_muted: false,
            device_fault: false,
            webcam_enabled: false,
            show_webcam: true,
            webcam_ready: false,
            webcam_fault: false,
            hovered_button: None,
        }
    }

    #[test]
    fn test_idle_layout_contains_all_required_controls_and_hit_tests() {
        let state = sample_state();
        let layout = compute_layout(&state);
        assert!(layout.timer_rect.is_none());
        let ids: Vec<_> = layout.buttons.iter().map(|b| b.id).collect();
        assert!(ids.contains(&ToolbarButtonId::Grip));
        assert!(ids.contains(&ToolbarButtonId::RecordOrStop));
        assert!(ids.contains(&ToolbarButtonId::Screenshot));
        assert!(ids.contains(&ToolbarButtonId::Library));
        assert!(ids.contains(&ToolbarButtonId::WebcamCapture));
        assert!(ids.contains(&ToolbarButtonId::ShowWebcam));
        assert!(ids.contains(&ToolbarButtonId::MicMute));
        assert!(ids.contains(&ToolbarButtonId::SysMute));
        assert!(ids.contains(&ToolbarButtonId::Settings));

        for btn in &layout.buttons {
            let cx = btn.rect.x + btn.rect.width as i32 / 2;
            let cy = btn.rect.y + btn.rect.height as i32 / 2;
            let hit = hit_test(&layout, cx, cy).expect("center should hit button");
            assert_eq!(hit.id, btn.id);
        }
    }

    #[test]
    fn test_recording_layout_hides_library_and_settings_and_shows_pause_stop() {
        let mut state = sample_state();
        state.recording_state = RecordingState::Recording;
        state.elapsed_secs = 42;
        let layout = compute_layout(&state);
        assert!(layout.timer_rect.is_some());
        let ids: Vec<_> = layout.buttons.iter().map(|b| b.id).collect();
        assert!(ids.contains(&ToolbarButtonId::PauseResume));
        assert!(ids.contains(&ToolbarButtonId::RecordOrStop));
        assert!(ids.contains(&ToolbarButtonId::Screenshot));
        assert!(ids.contains(&ToolbarButtonId::WebcamCapture));
        assert!(ids.contains(&ToolbarButtonId::ShowWebcam));
        assert!(ids.contains(&ToolbarButtonId::MicMute));
        assert!(ids.contains(&ToolbarButtonId::SysMute));
        assert!(!ids.contains(&ToolbarButtonId::Library));
        assert!(!ids.contains(&ToolbarButtonId::Settings));
    }

    #[test]
    fn test_collapsed_layout_and_position_clamping() {
        let mut state = sample_state();
        state.is_collapsed = true;
        let layout = compute_layout(&state);
        assert_eq!(layout.buttons.len(), 1);
        assert_eq!(layout.buttons[0].id, ToolbarButtonId::ExpandTab);

        let bounds = Rect::new(0, 0, 1920, 1080);
        let p = clamp_toolbar_position(-50, 2000, 66, 300, bounds);
        assert_eq!(p.x, 0);
        assert_eq!(p.y, 780);
    }

    #[test]
    fn test_render_toolbar_and_tooltip_produce_non_empty_bgra() {
        let mut state = sample_state();
        state.recording_state = RecordingState::Recording;
        state.elapsed_secs = 42;
        let (layout, pixels) = render_toolbar(&state);
        assert_eq!(pixels.len(), (layout.win_width * layout.win_height * 4) as usize);
        assert!(pixels.iter().any(|&b| b != 0));

        let (tw, th, tpix) = render_tooltip("Screenshot", Some("Alt+S"));
        assert!(tw > 40 && th >= 28);
        assert_eq!(tpix.len(), (tw * th * 4) as usize);
        assert!(tpix.iter().any(|&b| b != 0));
    }

    #[test]
    fn test_format_elapsed_minutes_seconds_and_hours_minutes() {
        assert_eq!(format_elapsed(0), "00:00");
        assert_eq!(format_elapsed(42), "00:42");
        assert_eq!(format_elapsed(3599), "59:59");
        assert_eq!(format_elapsed(3600), "01:00");
        assert_eq!(format_elapsed(3665), "01:01");
        assert_eq!(format_elapsed(7320), "02:02");
    }
}
