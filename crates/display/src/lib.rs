use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::{DisplayBounds, Point, Rect};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

const MONITORINFOF_PRIMARY: u32 = 0x00000001;

pub struct DisplayManager;

impl DisplayManager {
    /// Enumerate all connected physical and virtual display monitors.
    pub fn enumerate_monitors() -> AppResult<Vec<DisplayBounds>> {
        let mut monitors: Vec<DisplayBounds> = Vec::new();
        let lparam = &mut monitors as *mut Vec<DisplayBounds> as LPARAM;

        let res = unsafe { EnumDisplayMonitors(0 as HDC, std::ptr::null(), Some(monitor_enum_proc), lparam) };
        if res == 0 {
            return Err(AppError::Display("Failed to enumerate display monitors".to_string()));
        }

        Ok(monitors)
    }

    /// Retrieve the bounding box covering all active monitors combined.
    pub fn virtual_screen_bounds() -> Rect {
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) } as u32;
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) } as u32;
        Rect::new(x, y, width, height)
    }

    /// Find the display that encloses or is closest to a given coordinate.
    pub fn monitor_for_point(point: Point) -> AppResult<Option<DisplayBounds>> {
        let monitors = Self::enumerate_monitors()?;
        for m in monitors {
            if m.bounds.contains_point(point) {
                return Ok(Some(m));
            }
        }
        Ok(None)
    }
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &mut *(lparam as *mut Vec<DisplayBounds>);

    let mut info: MONITORINFOEXW = std::mem::zeroed();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut _) != 0 {
        let rc = info.monitorInfo.rcMonitor;
        let rc_work = info.monitorInfo.rcWork;

        let bounds = Rect::new(
            rc.left,
            rc.top,
            (rc.right - rc.left).max(0) as u32,
            (rc.bottom - rc.top).max(0) as u32,
        );

        let work_area = Rect::new(
            rc_work.left,
            rc_work.top,
            (rc_work.right - rc_work.left).max(0) as u32,
            (rc_work.bottom - rc_work.top).max(0) as u32,
        );

        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

        let name_len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        let device_name = OsString::from_wide(&info.szDevice[..name_len])
            .to_string_lossy()
            .to_string();

        let display_bounds = DisplayBounds {
            id: format!("display_{}", monitors.len()),
            name: device_name,
            bounds,
            work_area,
            is_primary,
            scale_factor: 1.0,
        };

        monitors.push(display_bounds);
    }

    1 // Continue enumeration
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_virtual_screen_bounds_validity() {
        let bounds = DisplayManager::virtual_screen_bounds();
        assert!(bounds.width > 0, "Virtual screen width must be positive");
        assert!(bounds.height > 0, "Virtual screen height must be positive");
    }

    #[test]
    fn test_enumerate_monitors_returns_at_least_one() {
        let monitors = DisplayManager::enumerate_monitors().unwrap();
        assert!(!monitors.is_empty(), "Must detect at least one monitor");
        assert!(monitors.iter().any(|m| m.is_primary), "Must identify a primary monitor");
    }
}
