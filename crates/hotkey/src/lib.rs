use crossbeam_channel::{Receiver, Sender};
use screenrec_core::error::{AppError, AppResult};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, VK_D, VK_Q, VK_S,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG,
    PM_NOREMOVE, WM_HOTKEY, WM_USER,
};

const WM_STOP_HOTKEY_THREAD: u32 = WM_USER + 101;

pub const HOTKEY_ID_RECORD_TOGGLE: i32 = 1001;
pub const HOTKEY_ID_PAUSE_RESUME: i32 = 1002;
pub const HOTKEY_ID_ACTION_TRIGGER: i32 = 1003;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    RecordToggle,
    PauseResume,
    ActionTrigger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub id: i32,
    pub modifiers: u32,
    pub key: u32,
}

impl HotkeyBinding {
    pub fn new(id: i32, modifiers: u32, key: u32) -> Self {
        Self { id, modifiers, key }
    }

    /// Parse a human-readable key sequence such as "Alt+S", "Ctrl+Shift+R"
    pub fn parse(id: i32, seq: &str) -> AppResult<Self> {
        let mut modifiers = MOD_NOREPEAT;
        let mut key: Option<u32> = None;

        for part in seq.split('+') {
            let part = part.trim();
            match part.to_uppercase().as_str() {
                "ALT" => modifiers |= MOD_ALT,
                "CTRL" | "CONTROL" => modifiers |= MOD_CONTROL,
                "SHIFT" => modifiers |= MOD_SHIFT,
                "WIN" | "WINDOWS" => modifiers |= MOD_WIN,
                "S" => key = Some(VK_S as u32),
                "Q" => key = Some(VK_Q as u32),
                "D" => key = Some(VK_D as u32),
                single if single.len() == 1 => {
                    let ch = single.chars().next().unwrap();
                    if ch.is_ascii_alphanumeric() {
                        key = Some(ch.to_ascii_uppercase() as u32);
                    } else {
                        return Err(AppError::Hotkey(format!("Unsupported key: {}", part)));
                    }
                }
                _ => return Err(AppError::Hotkey(format!("Unknown key part: {}", part))),
            }
        }

        let key = key.ok_or_else(|| AppError::Hotkey(format!("Missing key in sequence: {}", seq)))?;
        Ok(Self { id, modifiers, key })
    }
}

pub fn validate_bindings(bindings: &[HotkeyBinding]) -> AppResult<()> {
    for i in 0..bindings.len() {
        for j in (i + 1)..bindings.len() {
            if bindings[i].id == bindings[j].id {
                return Err(AppError::Hotkey(format!(
                    "Duplicate hotkey ID {} detected",
                    bindings[i].id
                )));
            }
            if bindings[i].modifiers == bindings[j].modifiers && bindings[i].key == bindings[j].key {
                return Err(AppError::Hotkey(format!(
                    "Hotkey conflict: ID {} and ID {} share the same modifier/key combination",
                    bindings[i].id, bindings[j].id
                )));
            }
        }
    }
    Ok(())
}

pub struct HotkeyManager {
    event_sender: Sender<HotkeyEvent>,
    event_receiver: Receiver<HotkeyEvent>,
    thread_handle: Option<JoinHandle<()>>,
    thread_id: Arc<std::sync::atomic::AtomicU32>,
    is_running: Arc<AtomicBool>,
}

impl HotkeyManager {
    pub fn new(bindings: Vec<HotkeyBinding>) -> AppResult<Self> {
        validate_bindings(&bindings)?;
        let (tx, rx) = crossbeam_channel::unbounded();
        let thread_id = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let is_running = Arc::new(AtomicBool::new(true));

        let thread_id_clone = Arc::clone(&thread_id);
        let is_running_clone = Arc::clone(&is_running);
        let tx_clone = tx.clone();

        let handle = thread::spawn(move || {
            run_hotkey_thread(bindings, tx_clone, thread_id_clone, is_running_clone);
        });

        Ok(Self {
            event_sender: tx,
            event_receiver: rx,
            thread_handle: Some(handle),
            thread_id,
            is_running,
        })
    }

    pub fn rebind(&mut self, bindings: Vec<HotkeyBinding>) -> AppResult<()> {
        validate_bindings(&bindings)?;
        self.stop();

        self.is_running.store(true, Ordering::SeqCst);
        let thread_id_clone = Arc::clone(&self.thread_id);
        let is_running_clone = Arc::clone(&self.is_running);
        let tx_clone = self.event_sender.clone();

        let handle = thread::spawn(move || {
            run_hotkey_thread(bindings, tx_clone, thread_id_clone, is_running_clone);
        });

        self.thread_handle = Some(handle);
        Ok(())
    }

    pub fn receiver(&self) -> &Receiver<HotkeyEvent> {
        &self.event_receiver
    }

    pub fn stop(&mut self) {
        if self.is_running.swap(false, Ordering::SeqCst) {
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_STOP_HOTKEY_THREAD, 0 as WPARAM, 0 as LPARAM);
                }
            }
            if let Some(handle) = self.thread_handle.take() {
                let _ = handle.join();
            }
        }
    }
}

fn run_hotkey_thread(
    bindings: Vec<HotkeyBinding>,
    tx: Sender<HotkeyEvent>,
    thread_id: Arc<std::sync::atomic::AtomicU32>,
    is_running: Arc<AtomicBool>,
) {
    let current_id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    thread_id.store(current_id, Ordering::SeqCst);

    // Force message queue creation for this thread
    unsafe {
        let mut dummy_msg = std::mem::zeroed::<MSG>();
        PeekMessageW(&mut dummy_msg, 0 as HWND, 0, 0, PM_NOREMOVE);
    }

    // Register requested hotkeys
    for binding in &bindings {
        let res = unsafe {
            RegisterHotKey(
                0 as HWND,
                binding.id,
                binding.modifiers as HOT_KEY_MODIFIERS,
                binding.key,
            )
        };
        if res == 0 {
            eprintln!(
                "Warning: Failed to register hotkey id {} (error code: {:#x})",
                binding.id,
                unsafe { windows_sys::Win32::Foundation::GetLastError() }
            );
        }
    }

    let mut msg = unsafe { std::mem::zeroed::<MSG>() };
    while is_running.load(Ordering::SeqCst) {
        let res = unsafe { GetMessageW(&mut msg, 0 as HWND, 0, 0) };
        if res <= 0 {
            break;
        }

        if msg.message == WM_STOP_HOTKEY_THREAD {
            break;
        }

        if msg.message == WM_HOTKEY {
            let hotkey_id = msg.wParam as i32;
            let event = match hotkey_id {
                HOTKEY_ID_RECORD_TOGGLE => Some(HotkeyEvent::RecordToggle),
                HOTKEY_ID_PAUSE_RESUME => Some(HotkeyEvent::PauseResume),
                HOTKEY_ID_ACTION_TRIGGER => Some(HotkeyEvent::ActionTrigger),
                _ => None,
            };

            if let Some(evt) = event {
                let _ = tx.send(evt);
            }
        }

        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Cleanup hotkeys
    for binding in &bindings {
        unsafe {
            UnregisterHotKey(0 as HWND, binding.id);
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hotkey_parsing() {
        let binding = HotkeyBinding::parse(HOTKEY_ID_RECORD_TOGGLE, "Alt+S").unwrap();
        assert_eq!(binding.id, HOTKEY_ID_RECORD_TOGGLE);
        assert_eq!(binding.modifiers, MOD_ALT | MOD_NOREPEAT);
        assert_eq!(binding.key, VK_S as u32);

        let binding_q = HotkeyBinding::parse(HOTKEY_ID_PAUSE_RESUME, "Alt+Q").unwrap();
        assert_eq!(binding_q.key, VK_Q as u32);

        let binding_multi = HotkeyBinding::parse(1005, "Ctrl+Shift+D").unwrap();
        assert_eq!(binding_multi.modifiers, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT);
        assert_eq!(binding_multi.key, VK_D as u32);
    }

    #[test]
    fn test_hotkey_conflict_validation() {
        let b1 = HotkeyBinding::parse(1001, "Alt+S").unwrap();
        let b2 = HotkeyBinding::parse(1002, "Alt+S").unwrap();
        assert!(validate_bindings(&[b1, b2]).is_err());

        let b3 = HotkeyBinding::parse(1003, "Alt+Q").unwrap();
        assert!(validate_bindings(&[b1, b3]).is_ok());
    }
}
