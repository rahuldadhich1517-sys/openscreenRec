use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::{Point, Rect};
use screenrec_display::DisplayManager;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, TextOutW, HBRUSH, PAINTSTRUCT,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_CROSS, MSG, SW_HIDE, SW_SHOW,
    WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_TOPMOST, WS_POPUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionOutcome {
    Selected(Rect),
    Cancelled,
}

#[derive(Default)]
struct SelectionState {
    is_dragging: bool,
    start_point: Option<Point>,
    current_point: Option<Point>,
    outcome: Option<SelectionOutcome>,
}

pub struct RegionSelector;

impl RegionSelector {
    /// Launch the interactive fullscreen selection overlay and block until the user selects or cancels.
    pub fn select_region() -> AppResult<Option<Rect>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let virtual_bounds = DisplayManager::virtual_screen_bounds();

        std::thread::spawn(move || {
            let res = run_overlay_window(virtual_bounds);
            let _ = tx.send(res);
        });

        match rx.recv() {
            Ok(outcome) => match outcome {
                SelectionOutcome::Selected(r) => Ok(Some(r)),
                SelectionOutcome::Cancelled => Ok(None),
            },
            Err(_) => Err(AppError::Display("Overlay thread terminated unexpectedly".to_string())),
        }
    }
}

fn run_overlay_window(virtual_bounds: Rect) -> SelectionOutcome {
    let class_name = wide_str("OpenScreenRec_RegionOverlay");
    let window_title = wide_str("Region Selector");

    let state = Arc::new(Mutex::new(SelectionState::default()));
    let state_ptr = Arc::into_raw(Arc::clone(&state)) as isize;

    unsafe {
        let hinstance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let cursor = LoadCursorW(0, IDC_CROSS);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: 0,
            hCursor: cursor,
            hbrBackground: 0 as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: 0,
        };

        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_POPUP,
            virtual_bounds.x,
            virtual_bounds.y,
            virtual_bounds.width as i32,
            virtual_bounds.height as i32,
            0 as HWND,
            0,
            hinstance,
            std::ptr::null(),
        );

        if hwnd == 0 {
            let _ = Arc::from_raw(state_ptr as *const Mutex<SelectionState>);
            return SelectionOutcome::Cancelled;
        }

        // Set semi-transparent layered attributes (dark tint)
        windows_sys::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(
            hwnd,
            0,
            120, // Alpha transparency out of 255
            windows_sys::Win32::UI::WindowsAndMessaging::LWA_ALPHA,
        );

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
        ShowWindow(hwnd, SW_SHOW);

        let mut msg = std::mem::zeroed::<MSG>();
        while GetMessageW(&mut msg, 0 as HWND, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);

            let outcome = state.lock().unwrap().outcome;
            if outcome.is_some() {
                break;
            }
        }

        ShowWindow(hwnd, SW_HIDE);
        DestroyWindow(hwnd);
    }

    let final_state = unsafe { Arc::from_raw(state_ptr as *const Mutex<SelectionState>) };
    let res = final_state.lock().unwrap().outcome.unwrap_or(SelectionOutcome::Cancelled);
    res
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

    let state = &*(ptr as *const Mutex<SelectionState>);

    match msg {
        WM_KEYDOWN => {
            if wparam == VK_ESCAPE as usize {
                state.lock().unwrap().outcome = Some(SelectionOutcome::Cancelled);
                PostQuitMessage(0);
                return 0;
            }
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;

            let mut s = state.lock().unwrap();
            s.is_dragging = true;
            s.start_point = Some(Point::new(x, y));
            s.current_point = Some(Point::new(x, y));
            InvalidateRect(hwnd, std::ptr::null(), 0);
            return 0;
        }
        WM_MOUSEMOVE => {
            let mut s = state.lock().unwrap();
            if s.is_dragging {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                s.current_point = Some(Point::new(x, y));
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let mut s = state.lock().unwrap();
            if s.is_dragging {
                s.is_dragging = false;
                let start = s.start_point.unwrap_or_default();
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let end = Point::new(x, y);

                let rect = Rect::from_points(start, end);

                if rect.width > 15 && rect.height > 15 {
                    s.outcome = Some(SelectionOutcome::Selected(rect));
                } else {
                    // Single click: auto-select entire screen under cursor
                    if let Ok(Some(monitor)) = DisplayManager::monitor_for_point(start) {
                        s.outcome = Some(SelectionOutcome::Selected(monitor.bounds));
                    } else {
                        s.outcome = Some(SelectionOutcome::Selected(DisplayManager::virtual_screen_bounds()));
                    }
                }
                PostQuitMessage(0);
            }
            return 0;
        }
        WM_PAINT => {
            let mut ps = std::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);

            // Paint background dark mask
            let mut client_rc = std::mem::zeroed();
            windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client_rc);
            let bg_brush = CreateSolidBrush(0x00101010);
            FillRect(hdc, &client_rc, bg_brush);
            DeleteObject(bg_brush as _);

            let (start, current) = {
                let s = state.lock().unwrap();
                (s.start_point, s.current_point)
            };

            if let (Some(p1), Some(p2)) = (start, current) {
                let rect = Rect::from_points(p1, p2);
                if rect.width > 0 && rect.height > 0 {
                    // Draw highlight selection border (Vibrant Cyan / Blue 0x00E08000 in BGR)
                    let border_pen = CreatePen(PS_SOLID as i32, 2, 0x00E08000);
                    let old_pen = SelectObject(hdc, border_pen as _);

                    let win_rc = windows_sys::Win32::Foundation::RECT {
                        left: rect.x,
                        top: rect.y,
                        right: rect.x + rect.width as i32,
                        bottom: rect.y + rect.height as i32,
                    };

                    // Draw inner cutout area in pure black
                    let cutout_brush = CreateSolidBrush(0x00000000);
                    FillRect(hdc, &win_rc, cutout_brush);
                    DeleteObject(cutout_brush as _);

                    FrameRect(hdc, &win_rc, border_pen as _);
                    SelectObject(hdc, old_pen);
                    DeleteObject(border_pen as _);

                    // Render dimension text readout (e.g. "1280 x 720")
                    let dim_text = wide_str(&format!("{} \u{00D7} {}", rect.width, rect.height));
                    SetBkMode(hdc, TRANSPARENT as i32);
                    SetTextColor(hdc, 0x00FFFFFF);
                    TextOutW(
                        hdc,
                        rect.x + 8,
                        (rect.y - 22).max(4),
                        dim_text.as_ptr(),
                        dim_text.len() as i32 - 1,
                    );
                }
            }

            EndPaint(hwnd, &ps);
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

fn wide_str(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
