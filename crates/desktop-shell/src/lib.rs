use crossbeam_channel::{Receiver, Sender};
use screenrec_core::error::AppResult;
use screenrec_core::geometry::Point;
use screenrec_core::state::RecordingState;
use screenrec_display::DisplayManager;
use std::sync::{Arc, Mutex};

pub mod export_coordinator;
pub mod settings_window;
pub mod single_instance;
pub mod stream;
pub mod thumbnail;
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
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect, SetBkMode,
    SetTextColor, TextOutW, HBRUSH, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIIF_INFO, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, InsertMenuW, LoadCursorW,
    LoadIconW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
    MF_BYPOSITION, MF_SEPARATOR, MF_STRING, MSG, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SWP_NOACTIVATE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_USER, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_TRAY_ICON_NOTIFY: u32 = WM_USER + 201;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const TME_LEAVE: u32 = 0x00000002;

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
            (virtual_bounds.x + virtual_bounds.width as i32 - 32).max(10),
            virtual_bounds.y + 350,
        );

        let state = Arc::new(Mutex::new(ShellState {
            tx,
            is_expanded: false,
            position: initial_pos,
            recording_state: RecordingState::Idle,
            is_recording: false,
            mic_muted: false,
            sys_muted: false,
            device_fault: false,
            webcam_enabled: false,
            webcam_ready: false,
            webcam_fault: false,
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
            s.is_recording = is_recording;
            s.recording_state = if is_recording {
                if s.recording_state == RecordingState::Paused {
                    RecordingState::Paused
                } else {
                    RecordingState::Recording
                }
            } else {
                RecordingState::Idle
            };
            s.mic_muted = mic_muted;
            s.sys_muted = sys_muted;
            s.device_fault = device_fault;
        }
        self.invalidate();
    }

    pub fn update_recording_state(&self, recording_state: RecordingState) {
        if let Ok(mut s) = self.state.lock() {
            s.recording_state = recording_state;
            s.is_recording = matches!(
                recording_state,
                RecordingState::Recording | RecordingState::Paused | RecordingState::Finalizing
            );
        }
        self.invalidate();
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
        self.invalidate();
    }

    fn invalidate(&self) {
        let hwnd = self.hwnd.load(std::sync::atomic::Ordering::Relaxed) as HWND;
        if hwnd != 0 {
            unsafe {
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, std::ptr::null(), 0);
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
    is_expanded: bool,
    position: Point,
    recording_state: RecordingState,
    is_recording: bool,
    mic_muted: bool,
    sys_muted: bool,
    device_fault: bool,
    webcam_enabled: bool,
    webcam_ready: bool,
    webcam_fault: bool,
}

fn run_shell_thread(
    is_running: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<Mutex<ShellState>>,
    hwnd_holder: Arc<std::sync::atomic::AtomicIsize>,
) {
    let class_name = wide_str("OpenScreenRec_FloatingToolbar");
    let title = wide_str("OpenScreenRec Toolbar");

    let initial_pos = state.lock().unwrap().position;
    let state_ptr = Arc::into_raw(Arc::clone(&state)) as isize;

    unsafe {
        let hinstance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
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
            hbrBackground: 0 as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon_sm,
        };

        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            initial_pos.x,
            initial_pos.y,
            28,  // Collapsed width
            224, // Height (Rec, Snap, Lib, Cam, Set)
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
        ShowWindow(hwnd, SW_SHOW);

        let mut msg = std::mem::zeroed::<MSG>();
        while is_running.load(std::sync::atomic::Ordering::SeqCst)
            && GetMessageW(&mut msg, 0 as HWND, 0, 0) > 0
        {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &nid);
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
        WM_MOUSEMOVE => {
            let mut s = state.lock().unwrap();
            if !s.is_expanded {
                s.is_expanded = true;
                // Expand toolbar to show full actions (Record, Screenshot, Library, Settings)
                SetWindowPos(
                    hwnd,
                    0 as HWND,
                    s.position.x - 84,
                    s.position.y,
                    112,
                    224,
                    SWP_NOACTIVATE,
                );
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, std::ptr::null(), 0);

                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            let mut s = state.lock().unwrap();
            if s.is_expanded {
                s.is_expanded = false;
                // Collapse back to edge pill
                SetWindowPos(
                    hwnd,
                    0 as HWND,
                    s.position.x,
                    s.position.y,
                    28,
                    224,
                    SWP_NOACTIVATE,
                );
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let (is_expanded, tx) = {
                let s = state.lock().unwrap();
                (s.is_expanded, s.tx.clone())
            };

            if is_expanded {
                if y < 44 {
                    let _ = tx.send(ShellAction::RecordToggle);
                } else if y < 88 {
                    let _ = tx.send(ShellAction::Screenshot);
                } else if y < 132 {
                    println!("[Diagnostic:Stage 1] Native floating toolbar click handler: Library icon clicked (y={}) -> dispatching ShellAction::OpenLibrary", y);
                    let _ = tx.send(ShellAction::OpenLibrary);
                } else if y < 176 {
                    let _ = tx.send(ShellAction::ToggleWebcam);
                } else {
                    println!("[Diagnostic:Stage 1] Native floating toolbar click handler: Settings icon clicked (y={}) -> dispatching ShellAction::OpenSettings", y);
                    let _ = tx.send(ShellAction::OpenSettings);
                }
            } else {
                let _ = tx.send(ShellAction::RecordToggle);
            }
            return 0;
        }
        WM_PAINT => {
            let mut ps = std::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);

            let mut client_rc = std::mem::zeroed();
            windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client_rc);

            // Modern dark theme (#18181B zinc-900 in BGR: 0x001B1818)
            let bg_brush = CreateSolidBrush(0x001B1818);
            FillRect(hdc, &client_rc, bg_brush);
            DeleteObject(bg_brush as _);

            // Blue edge accent border (0x00E08000 in BGR)
            let border_brush = CreateSolidBrush(0x00E08000);
            FrameRect(hdc, &client_rc, border_brush);
            DeleteObject(border_brush as _);

            let (is_expanded, recording_state, is_recording, _mic_muted, _sys_muted, device_fault, webcam_enabled, webcam_ready, webcam_fault) = {
                let s = state.lock().unwrap();
                (
                    s.is_expanded,
                    s.recording_state,
                    s.is_recording,
                    s.mic_muted,
                    s.sys_muted,
                    s.device_fault,
                    s.webcam_enabled,
                    s.webcam_ready,
                    s.webcam_fault,
                )
            };
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x00FFFFFF);

            if is_expanded {
                let rec_text = match recording_state {
                    RecordingState::Paused => wide_str("[PAUSE]"),
                    RecordingState::Finalizing => wide_str("[SAVE]"),
                    _ if is_recording => wide_str("[STOP]"),
                    _ => wide_str("[REC]"),
                };
                TextOutW(hdc, 10, 14, rec_text.as_ptr(), rec_text.len() as i32 - 1);

                let snap_text = wide_str("[SNAP]");
                TextOutW(hdc, 10, 58, snap_text.as_ptr(), snap_text.len() as i32 - 1);

                let lib_text = wide_str("[LIB]");
                TextOutW(hdc, 10, 102, lib_text.as_ptr(), lib_text.len() as i32 - 1);

                let (cam_color, cam_text) = if !webcam_enabled {
                    (0x00888888, wide_str("[CAM OFF]"))
                } else if webcam_fault {
                    (0x000080FF, wide_str("[CAM !]"))
                } else if webcam_ready {
                    (0x00EECC22, wide_str("[CAM ON]"))
                } else {
                    (0x000080FF, wide_str("[CAM ?]"))
                };
                SetTextColor(hdc, cam_color);
                TextOutW(hdc, 10, 146, cam_text.as_ptr(), cam_text.len() as i32 - 1);

                SetTextColor(hdc, 0x00FFFFFF);
                let set_text = wide_str("[SET]");
                TextOutW(hdc, 10, 190, set_text.as_ptr(), set_text.len() as i32 - 1);
            } else {
                if device_fault {
                    SetTextColor(hdc, 0x000080FF); // Orange warning in BGR
                    let fault_text = wide_str("!A");
                    TextOutW(hdc, 6, 80, fault_text.as_ptr(), fault_text.len() as i32 - 1);
                } else if recording_state == RecordingState::Paused {
                    SetTextColor(hdc, 0x0000CCFF); // Amber/yellow in BGR
                    let pause_mark = wide_str("||");
                    TextOutW(hdc, 8, 80, pause_mark.as_ptr(), pause_mark.len() as i32 - 1);
                } else if recording_state == RecordingState::Finalizing {
                    SetTextColor(hdc, 0x00EECC22); // Cyan in BGR
                    let fin_mark = wide_str("..");
                    TextOutW(hdc, 8, 80, fin_mark.as_ptr(), fin_mark.len() as i32 - 1);
                } else if is_recording {
                    SetTextColor(hdc, 0x000000FF); // Red
                    let rec_dot = wide_str("●");
                    TextOutW(hdc, 8, 80, rec_dot.as_ptr(), rec_dot.len() as i32 - 1);
                } else {
                    let pip_text = wide_str("::");
                    TextOutW(hdc, 8, 80, pip_text.as_ptr(), pip_text.len() as i32 - 1);
                }

                // Webcam edge status indicator below main status
                if webcam_enabled {
                    if webcam_fault {
                        SetTextColor(hdc, 0x000080FF); // Orange warning
                        let w_txt = wide_str("!C");
                        TextOutW(hdc, 6, 118, w_txt.as_ptr(), w_txt.len() as i32 - 1);
                    } else if webcam_ready {
                        SetTextColor(hdc, 0x00EECC22); // Cyan/emerald
                        let w_txt = wide_str("oC");
                        TextOutW(hdc, 6, 118, w_txt.as_ptr(), w_txt.len() as i32 - 1);
                    }
                }
            }

            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_TRAY_ICON_NOTIFY => {
            if lparam as u32 == WM_RBUTTONUP {
                let mut pt = std::mem::zeroed::<POINT>();
                GetCursorPos(&mut pt);
                SetForegroundWindow(hwnd);

                let (recording_state, is_recording, mic_muted, sys_muted, webcam_enabled, webcam_ready, webcam_fault) = {
                    let s = state.lock().unwrap();
                    (
                        s.recording_state,
                        s.is_recording,
                        s.mic_muted,
                        s.sys_muted,
                        s.webcam_enabled,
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
                let m_cam = if is_recording {
                    if !webcam_enabled {
                        wide_str("Webcam Overlay: Disabled (Recording)")
                    } else if webcam_fault {
                        wide_str("Webcam Overlay: Unavailable (Recording)")
                    } else {
                        wide_str("Webcam Overlay: Active (Recording)")
                    }
                } else if !webcam_enabled {
                    wide_str("Enable Webcam Overlay (Disabled)")
                } else if webcam_fault {
                    wide_str("Webcam Warning: Unavailable (Click to Toggle)")
                } else if webcam_ready {
                    wide_str("Disable Webcam Overlay (Ready)")
                } else {
                    wide_str("Toggle Webcam Overlay")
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
                InsertMenuW(hmenu, 6, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
                InsertMenuW(hmenu, 7, MF_BYPOSITION | MF_STRING, MENU_CMD_SCREENSHOT, m_snap.as_ptr());
                InsertMenuW(hmenu, 8, MF_BYPOSITION | MF_STRING, MENU_CMD_LIBRARY, m_lib.as_ptr());
                InsertMenuW(hmenu, 9, MF_BYPOSITION | MF_STRING, MENU_CMD_WEBCAM_SETTINGS, m_cam_set.as_ptr());
                InsertMenuW(hmenu, 10, MF_BYPOSITION | MF_STRING, MENU_CMD_SETTINGS, m_set.as_ptr());
                InsertMenuW(hmenu, 11, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
                InsertMenuW(hmenu, 12, MF_BYPOSITION | MF_STRING, MENU_CMD_EXIT, m_exit.as_ptr());

                TrackPopupMenu(
                    hmenu,
                    TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    std::ptr::null(),
                );

                DestroyMenu(hmenu);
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
                MENU_CMD_SCREENSHOT => {
                    let _ = tx.send(ShellAction::Screenshot);
                }
                MENU_CMD_LIBRARY => {
                    println!("[Diagnostic:Stage 1] Native tray menu click handler: Library selected -> dispatching ShellAction::OpenLibrary");
                    let _ = tx.send(ShellAction::OpenLibrary);
                }
                MENU_CMD_WEBCAM_SETTINGS => {
                    let _ = tx.send(ShellAction::OpenWebcamSettings);
                }
                MENU_CMD_SETTINGS => {
                    println!("[Diagnostic:Stage 1] Native tray menu click handler: Settings selected -> dispatching ShellAction::OpenSettings");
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
