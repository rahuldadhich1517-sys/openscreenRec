use screenrec_core::error::{AppError, AppResult};
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

#[derive(Debug, Clone)]
pub enum CaptureTarget {
    PrimaryMonitor,
    Monitor(isize),
    Window(isize),
}

impl CaptureTarget {
    pub fn create_capture_item(&self) -> AppResult<GraphicsCaptureItem> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| AppError::Display(format!("Failed to get IGraphicsCaptureItemInterop: {:?}", e)))?;

        let item = match self {
            CaptureTarget::PrimaryMonitor => {
                let hmon = unsafe {
                    MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
                };
                unsafe { interop.CreateForMonitor(hmon) }
                    .map_err(|e| AppError::Display(format!("Failed to create capture item for primary monitor: {:?}", e)))?
            }
            CaptureTarget::Monitor(raw_hmon) => {
                let hmon = HMONITOR(*raw_hmon as *mut _);
                unsafe { interop.CreateForMonitor(hmon) }
                    .map_err(|e| AppError::Display(format!("Failed to create capture item for monitor {}: {:?}", raw_hmon, e)))?
            }
            CaptureTarget::Window(raw_hwnd) => {
                let hwnd = HWND(*raw_hwnd as *mut _);
                unsafe { interop.CreateForWindow(hwnd) }
                    .map_err(|e| AppError::Display(format!("Failed to create capture item for window {}: {:?}", raw_hwnd, e)))?
            }
        };

        screenrec_core::log_diagnostic("Capture item created.", &format!("{:?}", self));
        Ok(item)
    }
}
