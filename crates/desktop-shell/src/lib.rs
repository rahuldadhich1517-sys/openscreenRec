use crossbeam_channel::{Receiver, Sender};
use screenrec_core::error::AppResult;
use screenrec_core::geometry::Point;
use screenrec_core::state::RecordingState;
use screenrec_display::DisplayManager;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod export_coordinator;
pub mod settings_window;
pub mod single_instance;
pub mod stream;
pub mod thumbnail;
pub mod toolbar_renderer;
pub mod webcam_overlay;

pub use export_coordinator::{
    AdmissionConflict, DestinationReservation, ExportJobCoordinator, ExportJobState,
    ExportJobStatus, OperationAdmission, RecordingAdmissionGuard, MAX_EXPORT_JOB_HISTORY,
};
pub use settings_window::{SettingsPayload, SettingsWindow};
pub use single_instance::{
    notify_existing_instance, SingleInstanceGuard, SingleInstanceOutcome,
    SINGLE_INSTANCE_MUTEX_NAME, WM_OSR_ACTIVATE_EXISTING,
};
pub use thumbnail::copy_image_file_to_clipboard;

use toolbar_renderer::{
    clamp_toolbar_position, compute_layout, hit_test, render_toolbar, render_tooltip,
    ToolbarButtonId, ToolbarRenderState, COLLAPSED_WIN_HEIGHT, COLLAPSED_WIN_WIDTH, SHADOW_PAD,
    WIN_WIDTH,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIIF_INFO, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, InsertMenuW, KillTimer,
    LoadCursorW, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu,
    TranslateMessage, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON,
    IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_BYPOSITION, MF_SEPARATOR,
    MF_STRING, MSG, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, ULW_ALPHA, WM_CAPTURECHANGED, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

pub const WM_TRAY_ICON_NOTIFY: u32 = WM_USER + 201;
pub const WM_SYNC_TOOLBAR: u32 = WM_USER + 202;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const TME_LEAVE: u32 = 0x00000002;
const TIMER_ID_RECORDING: usize = 1;

pub const MENU_CMD_RECORD: usize = 3001;
pub const MENU_CMD_PAUSE: usize = 3002;
pub const MENU_CMD_SCREENSHOT: usize = 3003;
pub const MENU_CMD_SETTINGS: usize = 3004;
pub const MENU_CMD_EXIT: usize = 3005;
pub const MENU_CMD_TOGGLE_MIC: usize = 3006;
pub const MENU_CMD_TOGGLE_SYS: usize = 3007;
pub const MENU_CMD_LIBRARY: usize = 3008;
pub const MENU_CMD_TOGGLE_WEBCAM: usize = 3009;
pub const MENU_CMD_WEBCAM_SETTINGS: usize = 3010;
pub const MENU_CMD_TOGGLE_SHOW_WEBCAM: usize = 3011;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    RecordToggle,
    PauseResume,
    Screenshot,
    OpenSettings,
    OpenWebcamSettings,
    OpenLibrary,
    ToggleMicMute,
    ToggleSysMute,
    ToggleWebcam,
    ToggleShowWebcam,
    Exit,
}

pub struct DesktopShell {
    action_receiver: Receiver<ShellAction>,
    is_running: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<Mutex<ShellState>>,
    hwnd: Arc<std::sync::atomic::AtomicIsize>,
}

impl DesktopShell {
    pub fn new() -> AppResult<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let is_running = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let virtual_bounds = DisplayManager::virtual_screen_bounds();
        let initial_pos = Point::new(
            (virtual_bounds.x + virtual_bounds.width as i32 - WIN_WIDTH - 10).max(10),
            virtual_bounds.y + (virtual_bounds.height as i32 / 2 - 180).max(40),
        );

        let state = Arc::new(Mutex::new(ShellState {
            tx,
            is_collapsed: false,
            docked_left: false,
            position: initial_pos,
            expanded_position: initial_pos,
            recording_state: RecordingState::Idle,
            is_recording: false,
            recording_started_at: None,
            paused_accumulated: Duration::ZERO,
            pause_started_at: None,
            last_rendered_secs: 0,
            timer_active: false,
            mic_muted: false,
            sys_muted: false,
            device_fault: false,
            webcam_enabled: false,
            show_webcam: true,
            webcam_ready: false,
            webcam_fault: false,
            hovered_button: None,
            is_dragging: false,
            drag_moved: false,
            drag_start_cursor: POINT { x: 0, y: 0 },
            drag_start_win: initial_pos,
            tooltip_hwnd: 0,
            overlay_hwnd: 0,
            overlay_state: Arc::new(Mutex::new(webcam_overlay::OverlayState::default())),
        }));

        let hwnd_atomic = Arc::new(std::sync::atomic::AtomicIsize::new(0));

        let is_running_clone = Arc::clone(&is_running);
        let state_clone = Arc::clone(&state);
        let hwnd_clone = Arc::clone(&hwnd_atomic);

        std::thread::spawn(move || {
            run_shell_thread(is_running_clone, state_clone, hwnd_clone);
        });

        Ok(Self {
            action_receiver: rx,
            is_running,
            state,
            hwnd: hwnd_atomic,
        })
    }

    pub fn actions(&self) -> &Receiver<ShellAction> {
        &self.action_receiver
    }

    pub fn update_status(&self, is_recording: bool, mic_muted: bool, sys_muted: bool, device_fault: bool) {
        if let Ok(mut s) = self.state.lock() {
            let next_state = if is_recording {
                if s.recording_state == RecordingState::Paused {
                    RecordingState::Paused
                } else {
                    RecordingState::Recording
                }
            } else {
                RecordingState::Idle
            };
            s.apply_recording_state(next_state);
            s.mic_muted = mic_muted;
            s.sys_muted = sys_muted;
            s.device_fault = device_fault;
        }
        self.sync_overlay_visibility();
        self.sync_window();
    }

    pub fn update_recording_state(&self, recording_state: RecordingState) {
        if let Ok(mut s) = self.state.lock() {
            s.apply_recording_state(recording_state);
        }
        self.sync_overlay_visibility();
        self.sync_window();
    }

    pub fn status_snapshot(&self) -> (RecordingState, bool, bool) {
        let s = self.state.lock().unwrap();
        (s.recording_state, s.mic_muted, s.sys_muted)
    }

    pub fn update_webcam_status(&self, enabled: bool, ready: bool, fault: bool) {
        if let Ok(mut s) = self.state.lock() {
            s.webcam_enabled = enabled;
            s.webcam_ready = ready;
            s.webcam_fault = fault;
        }
        self.sync_overlay_visibility();
        self.sync_window();
    }

    pub fn update_show_webcam(&self, show_overlay: bool) {
        if let Ok(mut s) = self.state.lock() {
            s.show_webcam = show_overlay;
        }
        self.sync_overlay_visibility();
        self.sync_window();
    }

    pub fn set_camera_coordinator(&self, coordinator: Arc<screenrec_capture::CameraSessionCoordinator>) {
        if let Ok(s) = self.state.lock() {
            if let Ok(mut os) = s.overlay_state.lock() {
                os.coordinator = Some(coordinator);
            }
        }
    }

    pub fn update_webcam_config(&self, config: screenrec_core::config::WebcamConfig) {
        if let Ok(mut s) = self.state.lock() {
            s.webcam_enabled = config.enabled;
            s.show_webcam = config.show_overlay;
            if let Ok(mut os) = s.overlay_state.lock() {
                os.config = config;
            }
        }
        self.sync_overlay_visibility();
        self.sync_window();
    }

    fn sync_overlay_visibility(&self) {
        if let Ok(s) = self.state.lock() {
            let show = s.is_recording && s.webcam_enabled && s.show_webcam;
            if let Ok(mut os) = s.overlay_state.lock() {
                os.visible = show;
            }
        }
    }

    fn sync_window(&self) {
        let hwnd = self.hwnd.load(std::sync::atomic::Ordering::Relaxed) as HWND;
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_SYNC_TOOLBAR, 0, 0);
            }
        }
    }

    pub fn stop(&self) {
        self.is_running
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let hwnd = self.hwnd.load(std::sync::atomic::Ordering::Relaxed) as HWND;
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

struct ShellState {
    tx: Sender<ShellAction>,
    is_collapsed: bool,
    docked_left: bool,
    position: Point,
    expanded_position: Point,
    recording_state: RecordingState,
    is_recording: bool,
    recording_started_at: Option<Instant>,
    paused_accumulated: Duration,
    pause_started_at: Option<Instant>,
    last_rendered_secs: u64,
    timer_active: bool,
    mic_muted: bool,
    sys_muted: bool,
    device_fault: bool,
    webcam_enabled: bool,
    show_webcam: bool,
    webcam_ready: bool,
    webcam_fault: bool,
    hovered_button: Option<ToolbarButtonId>,
    is_dragging: bool,
    drag_moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: Point,
    tooltip_hwnd: HWND,
    overlay_hwnd: HWND,
    overlay_state: Arc<Mutex<webcam_overlay::OverlayState>>,
}

impl ShellState {
    fn apply_recording_state(&mut self, next_state: RecordingState) {
        let prev_state = self.recording_state;
        self.recording_state = next_state;
        self.is_recording = matches!(
            next_state,
            RecordingState::Recording | RecordingState::Paused | RecordingState::Finalizing
        );

        match next_state {
            RecordingState::Idle | RecordingState::SelectingRegion => {
                self.recording_started_at = None;
                self.paused_accumulated = Duration::ZERO;
                self.pause_started_at = None;
                self.last_rendered_secs = 0;
            }
            RecordingState::Recording => {
                if self.recording_started_at.is_none() {
                    self.recording_started_at = Some(Instant::now());
                    self.paused_accumulated = Duration::ZERO;
                    self.pause_started_at = None;
                    self.last_rendered_secs = 0;
                } else if prev_state == RecordingState::Paused {
                    if let Some(p_start) = self.pause_started_at.take() {
                        self.paused_accumulated += p_start.elapsed();
                    }
                }
            }
            RecordingState::Paused => {
                if self.recording_started_at.is_none() {
                    self.recording_started_at = Some(Instant::now());
                }
                if self.pause_started_at.is_none() {
                    self.pause_started_at = Some(Instant::now());
                }
            }
            RecordingState::Finalizing => {
                if let Some(p_start) = self.pause_started_at.take() {
                    self.paused_accumulated += p_start.elapsed();
                }
            }
        }
    }

    fn current_elapsed_secs(&self) -> u64 {
        let Some(started) = self.recording_started_at else {
            return 0;
        };
        let total = match self.pause_started_at {
            Some(p_start) => p_start.saturating_duration_since(started),
            None => started.elapsed(),
        };
        total.saturating_sub(self.paused_accumulated).as_secs()
    }

    fn to_render_state(&self) -> ToolbarRenderState {
        ToolbarRenderState {
            is_collapsed: self.is_collapsed,
            docked_left: self.docked_left,
            recording_state: self.recording_state,
            elapsed_secs: self.current_elapsed_secs(),
            mic_muted: self.mic_muted,
            sys_muted: self.sys_muted,
            device_fault: self.device_fault,
            webcam_enabled: self.webcam_enabled,
            show_webcam: self.show_webcam,
            webcam_ready: self.webcam_ready,
            webcam_fault: self.webcam_fault,
            hovered_button: self.hovered_button,
        }
    }
}

unsafe fn upload_bgra_to_layered_window(hwnd: HWND, win_x: i32, win_y: i32, w: i32, h: i32, bgra: &[u8]) {
    let screen_dc = GetDC(0);
    let mem_dc = CreateCompatibleDC(screen_dc);

    let mut bmi = std::mem::zeroed::<BITMAPINFO>();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down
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
        let mut pt_dst = POINT { x: win_x, y: win_y };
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

unsafe fn repaint_toolbar(hwnd: HWND, state: &Mutex<ShellState>) {
    let (render_state, pos) = {
        let s = state.lock().unwrap();
        (s.to_render_state(), s.position)
    };
    let (layout, pixels) = render_toolbar(&render_state);
    upload_bgra_to_layered_window(
        hwnd,
        pos.x,
        pos.y,
        layout.win_width,
        layout.win_height,
        &pixels,
    );
}

unsafe fn update_tooltip_window(state: &Mutex<ShellState>) {
    let (tooltip_hwnd, hovered, pos, render_state) = {
        let s = state.lock().unwrap();
        (s.tooltip_hwnd, s.hovered_button, s.position, s.to_render_state())
    };
    if tooltip_hwnd == 0 {
        return;
    }

    let Some(hovered_id) = hovered else {
        ShowWindow(tooltip_hwnd, SW_HIDE);
        return;
    };

    if render_state.is_collapsed {
        ShowWindow(tooltip_hwnd, SW_HIDE);
        return;
    }

    let layout = compute_layout(&render_state);
    let Some(btn) = layout.buttons.iter().find(|b| b.id == hovered_id) else {
        ShowWindow(tooltip_hwnd, SW_HIDE);
        return;
    };

    let (tw, th, tpix) = render_tooltip(btn.label, btn.hotkey);
    let bounds = DisplayManager::virtual_screen_bounds();
    let btn_cy = pos.y + btn.rect.y + (btn.rect.height as i32) / 2;
    let ty = (btn_cy - th / 2).clamp(bounds.y, bounds.y + bounds.height as i32 - th);

    let left_x = pos.x + SHADOW_PAD - tw + SHADOW_PAD - 6;
    let right_x = pos.x + SHADOW_PAD + toolbar_renderer::PILL_WIDTH + 6 - SHADOW_PAD;
    let tx = if left_x >= bounds.x { left_x } else { right_x };

    upload_bgra_to_layered_window(tooltip_hwnd, tx, ty, tw, th, &tpix);
    ShowWindow(tooltip_hwnd, SW_SHOWNOACTIVATE);
}

fn run_shell_thread(
    is_running: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<Mutex<ShellState>>,
    hwnd_holder: Arc<std::sync::atomic::AtomicIsize>,
) {
    let class_name = wide_str("OpenScreenRec_FloatingToolbar");
    let tooltip_class = wide_str("OpenScreenRec_ToolbarTooltip");
    let title = wide_str("OpenScreenRec Toolbar");

    let initial_pos = state.lock().unwrap().position;
    let state_ptr = Arc::into_raw(Arc::clone(&state)) as isize;

    unsafe {
        let hinstance =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let cursor = LoadCursorW(0, IDC_ARROW);
        let (icon_lg, owns_icon_lg) = load_embedded_icon(
            hinstance,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
        );
        let (icon_sm, owns_icon_sm) = load_embedded_icon(
            hinstance,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
        );

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(shell_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_lg,
            hCursor: cursor,
            hbrBackground: 0,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon_sm,
        };
        RegisterClassExW(&wc);

        let twc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tooltip_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: 0,
            hCursor: cursor,
            hbrBackground: 0,
            lpszMenuName: std::ptr::null(),
            lpszClassName: tooltip_class.as_ptr(),
            hIconSm: 0,
        };
        RegisterClassExW(&twc);

        let initial_layout = compute_layout(&state.lock().unwrap().to_render_state());

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            initial_pos.x,
            initial_pos.y,
            initial_layout.win_width,
            initial_layout.win_height,
            0 as HWND,
            0,
            hinstance,
            std::ptr::null(),
        );

        if hwnd == 0 {
            if owns_icon_lg {
                DestroyIcon(icon_lg);
            }
            if owns_icon_sm {
                DestroyIcon(icon_sm);
            }
            let _ = Arc::from_raw(state_ptr as *const Mutex<ShellState>);
            return;
        }

        let tooltip_hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            tooltip_class.as_ptr(),
            wide_str("").as_ptr(),
            WS_POPUP,
            0,
            0,
            100,
            36,
            hwnd,
            0,
            hinstance,
            std::ptr::null(),
        );
        let overlay_state_clone = {
            let s = state.lock().unwrap();
            Arc::clone(&s.overlay_state)
        };
        let overlay_hwnd = webcam_overlay::create_overlay_window(hinstance, hwnd, overlay_state_clone);
        if let Ok(mut s) = state.lock() {
            s.tooltip_hwnd = tooltip_hwnd;
            s.overlay_hwnd = overlay_hwnd;
        }

        hwnd_holder.store(hwnd as isize, std::sync::atomic::Ordering::Relaxed);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);

        // Setup Tray Icon
        let mut nid = std::mem::zeroed::<NOTIFYICONDATAW>();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 101;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON_NOTIFY;
        nid.hIcon = icon_sm;

        let tip_text = wide_str("OpenScreenRec (Alt+S to record)");
        for (i, &ch) in tip_text.iter().enumerate().take(127) {
            nid.szTip[i] = ch;
        }

        Shell_NotifyIconW(NIM_ADD, &nid);
        repaint_toolbar(hwnd, &state);
        ShowWindow(hwnd, SW_SHOW);

        let mut msg = std::mem::zeroed::<MSG>();
        while is_running.load(std::sync::atomic::Ordering::SeqCst)
            && GetMessageW(&mut msg, 0 as HWND, 0, 0) > 0
        {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &nid);
        if overlay_hwnd != 0 {
            DestroyWindow(overlay_hwnd);
        }
        if tooltip_hwnd != 0 {
            DestroyWindow(tooltip_hwnd);
        }
        DestroyWindow(hwnd);
        if owns_icon_lg {
            DestroyIcon(icon_lg);
        }
        if owns_icon_sm {
            DestroyIcon(icon_sm);
        }
    }

    let _ = unsafe { Arc::from_raw(state_ptr as *const Mutex<ShellState>) };
}

unsafe extern "system" fn tooltip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn show_context_menu(hwnd: HWND, state: &Mutex<ShellState>, x: i32, y: i32) {
    SetForegroundWindow(hwnd);

    let (
        recording_state,
        is_recording,
        mic_muted,
        sys_muted,
        webcam_enabled,
        show_webcam,
        webcam_ready,
        webcam_fault,
    ) = {
        let s = state.lock().unwrap();
        (
            s.recording_state,
            s.is_recording,
            s.mic_muted,
            s.sys_muted,
            s.webcam_enabled,
            s.show_webcam,
            s.webcam_ready,
            s.webcam_fault,
        )
    };

    let hmenu = CreatePopupMenu();
    let m_rec = if is_recording {
        wide_str("Stop Recording (Alt+S)")
    } else {
        wide_str("Start Recording (Alt+S)")
    };
    let m_pause = match recording_state {
        RecordingState::Paused => wide_str("Resume Recording (Alt+Q)"),
        RecordingState::Recording => wide_str("Pause Recording (Alt+Q)"),
        _ => wide_str("Pause / Resume (Alt+Q)"),
    };
    let m_mic = if mic_muted {
        wide_str("Unmute Microphone")
    } else {
        wide_str("Mute Microphone")
    };
    let m_sys = if sys_muted {
        wide_str("Unmute System Audio")
    } else {
        wide_str("Mute System Audio")
    };
    let m_cam = if !is_recording {
        wide_str("Webcam Capture (Recording only)")
    } else if !webcam_enabled {
        wide_str("Webcam: Turn On + PiP")
    } else if webcam_fault {
        wide_str("Webcam Warning: Unavailable (Click to Turn Off)")
    } else if webcam_ready {
        wide_str("Webcam: Turn Off + Hide PiP")
    } else {
        wide_str("Webcam: Turn Off")
    };
    let m_show_cam = if show_webcam {
        wide_str("Show Webcam Overlay: On (Click to Hide)")
    } else {
        wide_str("Show Webcam Overlay: Off (Click to Show)")
    };
    let m_snap = wide_str("Capture Screenshot");
    let m_lib = wide_str("Recordings Library");
    let m_cam_set = wide_str("Webcam Settings...");
    let m_set = wide_str("Settings");
    let m_exit = wide_str("Exit");

    InsertMenuW(hmenu, 0, MF_BYPOSITION | MF_STRING, MENU_CMD_RECORD, m_rec.as_ptr());
    InsertMenuW(hmenu, 1, MF_BYPOSITION | MF_STRING, MENU_CMD_PAUSE, m_pause.as_ptr());
    InsertMenuW(hmenu, 2, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
    InsertMenuW(hmenu, 3, MF_BYPOSITION | MF_STRING, MENU_CMD_TOGGLE_MIC, m_mic.as_ptr());
    InsertMenuW(hmenu, 4, MF_BYPOSITION | MF_STRING, MENU_CMD_TOGGLE_SYS, m_sys.as_ptr());
    InsertMenuW(hmenu, 5, MF_BYPOSITION | MF_STRING, MENU_CMD_TOGGLE_WEBCAM, m_cam.as_ptr());
    InsertMenuW(hmenu, 6, MF_BYPOSITION | MF_STRING, MENU_CMD_TOGGLE_SHOW_WEBCAM, m_show_cam.as_ptr());
    InsertMenuW(hmenu, 7, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
    InsertMenuW(hmenu, 8, MF_BYPOSITION | MF_STRING, MENU_CMD_SCREENSHOT, m_snap.as_ptr());
    InsertMenuW(hmenu, 9, MF_BYPOSITION | MF_STRING, MENU_CMD_LIBRARY, m_lib.as_ptr());
    InsertMenuW(hmenu, 10, MF_BYPOSITION | MF_STRING, MENU_CMD_WEBCAM_SETTINGS, m_cam_set.as_ptr());
    InsertMenuW(hmenu, 11, MF_BYPOSITION | MF_STRING, MENU_CMD_SETTINGS, m_set.as_ptr());
    InsertMenuW(hmenu, 12, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
    InsertMenuW(hmenu, 13, MF_BYPOSITION | MF_STRING, MENU_CMD_EXIT, m_exit.as_ptr());

    TrackPopupMenu(
        hmenu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        x,
        y,
        0,
        hwnd,
        std::ptr::null(),
    );

    DestroyMenu(hmenu);
}

unsafe extern "system" fn shell_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if ptr == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let state = &*(ptr as *const Mutex<ShellState>);

    match msg {
        WM_SYNC_TOOLBAR => {
            let (want_timer, timer_active, overlay_hwnd, overlay_state) = {
                let mut s = state.lock().unwrap();
                let want = s.recording_state == RecordingState::Recording;
                let was_active = s.timer_active;
                s.timer_active = want;
                (
                    want,
                    was_active,
                    s.overlay_hwnd,
                    Arc::clone(&s.overlay_state),
                )
            };
            if want_timer && !timer_active {
                SetTimer(hwnd, TIMER_ID_RECORDING, 250, None);
            } else if !want_timer && timer_active {
                KillTimer(hwnd, TIMER_ID_RECORDING);
            }
            repaint_toolbar(hwnd, state);
            update_tooltip_window(state);
            webcam_overlay::sync_overlay_window(overlay_hwnd, &overlay_state);
            return 0;
        }
        WM_TIMER => {
            if wparam == TIMER_ID_RECORDING {
                let should_repaint = {
                    let mut s = state.lock().unwrap();
                    if s.recording_state == RecordingState::Recording {
                        let secs = s.current_elapsed_secs();
                        if secs != s.last_rendered_secs {
                            s.last_rendered_secs = secs;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if should_repaint {
                    repaint_toolbar(hwnd, state);
                }
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            {
                let mut s = state.lock().unwrap();
                s.is_dragging = true;
                s.drag_moved = false;
                s.drag_start_cursor = cur;
                s.drag_start_win = s.position;
            }
            SetCapture(hwnd);
            return 0;
        }
        WM_MOUSEMOVE => {
            let (is_dragging, drag_start_cursor, drag_start_win, drag_moved, tooltip_hwnd) = {
                let s = state.lock().unwrap();
                (
                    s.is_dragging,
                    s.drag_start_cursor,
                    s.drag_start_win,
                    s.drag_moved,
                    s.tooltip_hwnd,
                )
            };

            if is_dragging {
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                let dx = cur.x - drag_start_cursor.x;
                let dy = cur.y - drag_start_cursor.y;

                if drag_moved || dx.abs() > 4 || dy.abs() > 4 {
                    if !drag_moved && tooltip_hwnd != 0 {
                        ShowWindow(tooltip_hwnd, SW_HIDE);
                    }
                    let bounds = DisplayManager::virtual_screen_bounds();
                    let render_state = {
                        let s = state.lock().unwrap();
                        s.to_render_state()
                    };
                    let layout = compute_layout(&render_state);
                    let clamped = clamp_toolbar_position(
                        drag_start_win.x + dx,
                        drag_start_win.y + dy,
                        layout.win_width,
                        layout.win_height,
                        bounds,
                    );
                    {
                        let mut s = state.lock().unwrap();
                        s.drag_moved = true;
                        s.position = clamped;
                        if !s.is_collapsed {
                            s.expanded_position = clamped;
                        }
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

            let lx = (lparam & 0xFFFF) as i16 as i32;
            let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;

            let (changed, render_state) = {
                let mut s = state.lock().unwrap();
                let rs = s.to_render_state();
                let layout = compute_layout(&rs);
                let new_hover = hit_test(&layout, lx, ly).map(|b| b.id);
                let changed = s.hovered_button != new_hover;
                s.hovered_button = new_hover;
                (changed, s.to_render_state())
            };

            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);

            if changed {
                let _ = render_state;
                repaint_toolbar(hwnd, state);
                update_tooltip_window(state);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            let changed = {
                let mut s = state.lock().unwrap();
                let c = s.hovered_button.is_some();
                s.hovered_button = None;
                c
            };
            if changed {
                repaint_toolbar(hwnd, state);
                update_tooltip_window(state);
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            let mut s = state.lock().unwrap();
            s.is_dragging = false;
            return 0;
        }
        WM_LBUTTONUP => {
            let (was_dragging, was_moved) = {
                let mut s = state.lock().unwrap();
                let wd = s.is_dragging;
                let wm = s.drag_moved;
                s.is_dragging = false;
                s.drag_moved = false;
                (wd, wm)
            };
            if was_dragging {
                ReleaseCapture();
            }
            if was_moved {
                return 0;
            }

            let lx = (lparam & 0xFFFF) as i16 as i32;
            let ly = ((lparam >> 16) & 0xFFFF) as i16 as i32;

            let (clicked_id, tx, is_rec) = {
                let s = state.lock().unwrap();
                let layout = compute_layout(&s.to_render_state());
                (
                    hit_test(&layout, lx, ly).map(|b| b.id),
                    s.tx.clone(),
                    s.is_recording,
                )
            };

            if let Some(id) = clicked_id {
                match id {
                    ToolbarButtonId::Grip => {
                        // Tuck into nearest horizontal edge
                        let bounds = DisplayManager::virtual_screen_bounds();
                        {
                            let mut s = state.lock().unwrap();
                            s.expanded_position = s.position;
                            let center_x = s.position.x + WIN_WIDTH / 2;
                            let screen_mid_x = bounds.x + bounds.width as i32 / 2;
                            s.docked_left = center_x < screen_mid_x;
                            s.is_collapsed = true;
                            s.hovered_button = None;
                            let new_x = if s.docked_left {
                                bounds.x
                            } else {
                                bounds.x + bounds.width as i32 - COLLAPSED_WIN_WIDTH
                            };
                            let new_y = s.position.y.clamp(
                                bounds.y,
                                (bounds.y + bounds.height as i32 - COLLAPSED_WIN_HEIGHT).max(bounds.y),
                            );
                            s.position = Point::new(new_x, new_y);
                        }
                        repaint_toolbar(hwnd, state);
                        update_tooltip_window(state);
                    }
                    ToolbarButtonId::ExpandTab => {
                        let bounds = DisplayManager::virtual_screen_bounds();
                        {
                            let mut s = state.lock().unwrap();
                            s.is_collapsed = false;
                            s.hovered_button = None;
                            let rs = s.to_render_state();
                            let layout = compute_layout(&rs);
                            s.position = clamp_toolbar_position(
                                s.expanded_position.x,
                                s.expanded_position.y,
                                layout.win_width,
                                layout.win_height,
                                bounds,
                            );
                        }
                        repaint_toolbar(hwnd, state);
                        update_tooltip_window(state);
                    }
                    ToolbarButtonId::RecordOrStop => {
                        let _ = tx.send(ShellAction::RecordToggle);
                    }
                    ToolbarButtonId::PauseResume => {
                        let _ = tx.send(ShellAction::PauseResume);
                    }
                    ToolbarButtonId::Screenshot => {
                        let _ = tx.send(ShellAction::Screenshot);
                    }
                    ToolbarButtonId::Library => {
                        let _ = tx.send(ShellAction::OpenLibrary);
                    }
                    ToolbarButtonId::WebcamCapture => {
                        if is_rec {
                            let _ = tx.send(ShellAction::ToggleWebcam);
                        }
                    }
                    ToolbarButtonId::ShowWebcam => {
                        let _ = tx.send(ShellAction::ToggleShowWebcam);
                    }
                    ToolbarButtonId::MicMute => {
                        let _ = tx.send(ShellAction::ToggleMicMute);
                    }
                    ToolbarButtonId::SysMute => {
                        let _ = tx.send(ShellAction::ToggleSysMute);
                    }
                    ToolbarButtonId::Settings => {
                        let _ = tx.send(ShellAction::OpenSettings);
                    }
                }
            }
            return 0;
        }
        WM_RBUTTONUP => {
            let mut pt = std::mem::zeroed::<POINT>();
            GetCursorPos(&mut pt);
            show_context_menu(hwnd, state, pt.x, pt.y);
            return 0;
        }
        WM_TRAY_ICON_NOTIFY => {
            if lparam as u32 == WM_RBUTTONUP {
                let mut pt = std::mem::zeroed::<POINT>();
                GetCursorPos(&mut pt);
                show_context_menu(hwnd, state, pt.x, pt.y);
            }
            return 0;
        }
        WM_COMMAND => {
            let cmd = wparam & 0xFFFF;
            let tx = state.lock().unwrap().tx.clone();
            match cmd {
                MENU_CMD_RECORD => {
                    let _ = tx.send(ShellAction::RecordToggle);
                }
                MENU_CMD_PAUSE => {
                    let _ = tx.send(ShellAction::PauseResume);
                }
                MENU_CMD_TOGGLE_MIC => {
                    let _ = tx.send(ShellAction::ToggleMicMute);
                }
                MENU_CMD_TOGGLE_SYS => {
                    let _ = tx.send(ShellAction::ToggleSysMute);
                }
                MENU_CMD_TOGGLE_WEBCAM => {
                    let _ = tx.send(ShellAction::ToggleWebcam);
                }
                MENU_CMD_TOGGLE_SHOW_WEBCAM => {
                    let _ = tx.send(ShellAction::ToggleShowWebcam);
                }
                MENU_CMD_SCREENSHOT => {
                    let _ = tx.send(ShellAction::Screenshot);
                }
                MENU_CMD_LIBRARY => {
                    let _ = tx.send(ShellAction::OpenLibrary);
                }
                MENU_CMD_WEBCAM_SETTINGS => {
                    let _ = tx.send(ShellAction::OpenWebcamSettings);
                }
                MENU_CMD_SETTINGS => {
                    let _ = tx.send(ShellAction::OpenSettings);
                }
                MENU_CMD_EXIT => {
                    let _ = tx.send(ShellAction::Exit);
                    PostQuitMessage(0);
                }
                _ => {}
            }
            return 0;
        }
        WM_OSR_ACTIVATE_EXISTING => {
            let mut nid = std::mem::zeroed::<NOTIFYICONDATAW>();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 101;
            nid.uFlags = NIF_INFO;
            nid.dwInfoFlags = NIIF_INFO;
            let title = wide_str("OpenScreenRec is already running");
            for (i, &ch) in title.iter().enumerate().take(63) {
                nid.szInfoTitle[i] = ch;
            }
            let info = wide_str("Press Alt+S to record or right-click the OpenScreenRec tray icon.");
            for (i, &ch) in info.iter().enumerate().take(255) {
                nid.szInfo[i] = ch;
            }
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            return 0;
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ID_RECORDING);
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn load_embedded_icon(hinstance: isize, cx: i32, cy: i32) -> (HICON, bool) {
    let icon = LoadImageW(
        hinstance,
        1usize as *const u16,
        IMAGE_ICON,
        cx,
        cy,
        LR_DEFAULTCOLOR,
    ) as HICON;
    if icon != 0 {
        (icon, true)
    } else {
        (LoadIconW(0, IDI_APPLICATION), false)
    }
}

fn wide_str(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
