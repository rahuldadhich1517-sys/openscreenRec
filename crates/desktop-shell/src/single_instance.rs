use screenrec_core::error::{AppError, AppResult};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};

/// Stable Windows session-local mutex name across upgrades.
/// Uses the `Local\` namespace so different Windows users/sessions remain isolated.
pub const SINGLE_INSTANCE_MUTEX_NAME: &str = r"Local\OpenScreenRecSingleInstance";

/// Custom window message posted to the existing shell window when a second instance launches.
pub const WM_OSR_ACTIVATE_EXISTING: u32 = WM_APP + 202;

#[derive(Debug)]
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

#[derive(Debug)]
pub enum SingleInstanceOutcome {
    Acquired(SingleInstanceGuard),
    AlreadyRunning,
}

impl SingleInstanceGuard {
    pub fn acquire() -> AppResult<SingleInstanceOutcome> {
        Self::acquire_named(SINGLE_INSTANCE_MUTEX_NAME)
    }

    pub fn acquire_named(name: &str) -> AppResult<SingleInstanceOutcome> {
        if name.is_empty() || name.contains('\0') {
            return Err(AppError::Win32 {
                code: 87,
                message: "Invalid single-instance mutex name".to_string(),
            });
        }

        let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 1, wide_name.as_ptr());
            if handle == 0 {
                let err = GetLastError();
                return Err(AppError::Win32 {
                    code: err,
                    message: format!("CreateMutexW failed for single-instance lock (err={})", err),
                });
            }

            let err = GetLastError();
            if err == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Ok(SingleInstanceOutcome::AlreadyRunning);
            }

            Ok(SingleInstanceOutcome::Acquired(Self { handle }))
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = 0;
        }
    }
}

/// Notify an already-running OpenScreenRec shell window via local Win32 message (no network IPC).
pub fn notify_existing_instance() -> bool {
    let class_name: Vec<u16> = "OpenScreenRec_FloatingToolbar\0".encode_utf16().collect();
    unsafe {
        let hwnd: HWND = FindWindowW(class_name.as_ptr(), std::ptr::null());
        if hwnd == 0 {
            return false;
        }
        PostMessageW(hwnd, WM_OSR_ACTIVATE_EXISTING, 0, 0) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_mutex_name(tag: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!(r"Local\OpenScreenRecTest_{}_{}_{}", tag, std::process::id(), nanos)
    }

    #[test]
    fn test_single_instance_acquire_and_duplicate_detection() {
        let name = unique_mutex_name("dup");
        let first = SingleInstanceGuard::acquire_named(&name).unwrap();
        let guard = match first {
            SingleInstanceOutcome::Acquired(g) => g,
            SingleInstanceOutcome::AlreadyRunning => panic!("Expected first acquire to succeed"),
        };

        let second = SingleInstanceGuard::acquire_named(&name).unwrap();
        assert!(matches!(second, SingleInstanceOutcome::AlreadyRunning));
        drop(guard);
    }

    #[test]
    fn test_single_instance_release_and_reacquire() {
        let name = unique_mutex_name("reacq");
        let first = match SingleInstanceGuard::acquire_named(&name).unwrap() {
            SingleInstanceOutcome::Acquired(g) => g,
            SingleInstanceOutcome::AlreadyRunning => panic!("Expected first acquire to succeed"),
        };
        drop(first);

        let second = SingleInstanceGuard::acquire_named(&name).unwrap();
        assert!(matches!(second, SingleInstanceOutcome::Acquired(_)));
    }

    #[test]
    fn test_single_instance_distinct_session_names_do_not_conflict() {
        let name_user_a = unique_mutex_name("user_a");
        let name_user_b = unique_mutex_name("user_b");

        let g_a = SingleInstanceGuard::acquire_named(&name_user_a).unwrap();
        let g_b = SingleInstanceGuard::acquire_named(&name_user_b).unwrap();
        assert!(matches!(g_a, SingleInstanceOutcome::Acquired(_)));
        assert!(matches!(g_b, SingleInstanceOutcome::Acquired(_)));
    }

    #[test]
    fn test_single_instance_invalid_name_returns_error() {
        assert!(SingleInstanceGuard::acquire_named("").is_err());
        assert!(SingleInstanceGuard::acquire_named("bad\0name").is_err());
    }
}
