use crate::device::{disambiguate_device_names, AudioDeviceEnumerator};
use crate::notification::{AudioNotificationSubscription, DeviceNotification};
use crate::types::*;
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceValidationResult {
    /// The requested device is active and valid.
    Valid(AudioDevice),
    /// The requested device was unavailable or unplugged; fallen back safely to default.
    FallbackToDefault {
        requested_id: String,
        fallback_device: AudioDevice,
        reason: String,
    },
    /// No device of the requested type is available on the system.
    NoDeviceAvailable {
        requested_id: Option<String>,
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub enum AudioDeviceEvent {
    /// Audio devices were added, removed, or changed state.
    DeviceTopologyChanged,
    /// Default device changed for the specified flow.
    DefaultDeviceChanged {
        device_type: AudioDeviceType,
        new_device_id: String,
    },
    /// A specific device changed its state.
    DeviceStateChanged {
        device_id: String,
        new_state: AudioDeviceState,
    },
    /// An audio device disconnected while recording was active.
    DeviceDisconnectedDuringRecording {
        device_id: String,
        device_type: AudioDeviceType,
    },
}

/// Thread-safe manager for audio device enumeration, default tracking,
/// dynamic hot-plug notifications, and fallback validation.
pub struct AudioDeviceManager {
    enumerator: AudioDeviceEnumerator,
    microphones: Arc<RwLock<Vec<AudioDevice>>>,
    playback_devices: Arc<RwLock<Vec<AudioDevice>>>,
    event_tx: Sender<AudioDeviceEvent>,
    event_rx: Receiver<AudioDeviceEvent>,
    notification_sub: Option<AudioNotificationSubscription>,
    listener_stop: Arc<AtomicBool>,
    listener_handle: Option<JoinHandle<()>>,
}

impl AudioDeviceManager {
    /// Initialize audio device manager and start listening to device notifications.
    pub fn new() -> AudioResult<Self> {
        let enumerator = AudioDeviceEnumerator::new()?;
        let (event_tx, event_rx) = unbounded();

        let mics = enumerator.enumerate_devices(AudioDeviceType::Microphone).unwrap_or_default();
        let playbacks = enumerator.enumerate_devices(AudioDeviceType::SystemAudio).unwrap_or_default();

        let microphones = Arc::new(RwLock::new(mics));
        let playback_devices = Arc::new(RwLock::new(playbacks));

        let notification_sub = AudioNotificationSubscription::new(enumerator.inner()).ok();
        let listener_stop = Arc::new(AtomicBool::new(false));

        let mut manager = Self {
            enumerator,
            microphones,
            playback_devices,
            event_tx,
            event_rx,
            notification_sub,
            listener_stop,
            listener_handle: None,
        };

        manager.start_notification_listener();
        Ok(manager)
    }

    /// Refresh cached device lists from the Windows Audio subsystem.
    pub fn refresh(&self) -> AudioResult<()> {
        let mut mics = self.enumerator.enumerate_devices(AudioDeviceType::Microphone)?;
        let mut playbacks = self.enumerator.enumerate_devices(AudioDeviceType::SystemAudio)?;

        disambiguate_device_names(&mut mics);
        disambiguate_device_names(&mut playbacks);

        if let Ok(mut lock) = self.microphones.write() {
            *lock = mics;
        }
        if let Ok(mut lock) = self.playback_devices.write() {
            *lock = playbacks;
        }

        let _ = self.event_tx.send(AudioDeviceEvent::DeviceTopologyChanged);
        Ok(())
    }

    /// Get a snapshot of currently active microphones.
    pub fn list_microphones(&self) -> Vec<AudioDevice> {
        self.microphones.read().map(|m| m.clone()).unwrap_or_default()
    }

    /// Get a snapshot of currently active playback / loopback devices.
    pub fn list_playback_devices(&self) -> Vec<AudioDevice> {
        self.playback_devices.read().map(|p| p.clone()).unwrap_or_default()
    }

    /// Query the current default microphone.
    pub fn get_default_microphone(&self) -> Option<AudioDevice> {
        self.list_microphones().into_iter().find(|d| d.is_default)
    }

    /// Query the current default playback / loopback device.
    pub fn get_default_playback(&self) -> Option<AudioDevice> {
        self.list_playback_devices().into_iter().find(|d| d.is_default)
    }

    /// Find an active device by ID.
    pub fn find_device(&self, device_id: &str) -> Option<AudioDevice> {
        self.list_microphones()
            .into_iter()
            .chain(self.list_playback_devices())
            .find(|d| d.id == device_id)
    }

    /// Validate saved device preference or safely fallback to the default active device.
    pub fn validate_device(
        &self,
        device_id: Option<&str>,
        device_type: AudioDeviceType,
    ) -> DeviceValidationResult {
        let active_list = match device_type {
            AudioDeviceType::Microphone => self.list_microphones(),
            AudioDeviceType::SystemAudio => self.list_playback_devices(),
        };

        if active_list.is_empty() {
            return DeviceValidationResult::NoDeviceAvailable {
                requested_id: device_id.map(|s| s.to_string()),
                reason: format!("No active {} devices detected on system", device_type),
            };
        }

        if let Some(req_id) = device_id {
            if let Some(dev) = active_list.iter().find(|d| d.id == req_id) {
                return DeviceValidationResult::Valid(dev.clone());
            }

            // Requested device is unavailable; find default
            let default_dev = active_list
                .iter()
                .find(|d| d.is_default)
                .cloned()
                .unwrap_or_else(|| active_list[0].clone());

            return DeviceValidationResult::FallbackToDefault {
                requested_id: req_id.to_string(),
                fallback_device: default_dev.clone(),
                reason: format!(
                    "Saved {} device '{}' is currently unplugged or unavailable. Falling back to '{}'.",
                    device_type, req_id, default_dev.name
                ),
            };
        }

        // None requested -> use default
        let default_dev = active_list
            .iter()
            .find(|d| d.is_default)
            .cloned()
            .unwrap_or_else(|| active_list[0].clone());

        DeviceValidationResult::Valid(default_dev)
    }

    /// Receive thread-safe device events.
    pub fn events(&self) -> &Receiver<AudioDeviceEvent> {
        &self.event_rx
    }

    /// Internal listener thread for processing IMMNotificationClient messages without blocking.
    fn start_notification_listener(&mut self) {
        if self.notification_sub.is_none() {
            return;
        }

        let sub_rx = self.notification_sub.as_ref().unwrap().receiver().clone();
        let event_tx = self.event_tx.clone();
        let stop_flag = Arc::clone(&self.listener_stop);
        let mics_arc = Arc::clone(&self.microphones);
        let playbacks_arc = Arc::clone(&self.playback_devices);

        let handle = thread::Builder::new()
            .name("screenrec-audio-dev-notify".to_string())
            .spawn(move || {
                let _ = crate::device::ensure_com_initialized();
                let enumerator_inner = AudioDeviceEnumerator::new().ok();

                while !stop_flag.load(Ordering::Relaxed) {
                    match sub_rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(notification) => {
                            match notification {
                                DeviceNotification::StateChanged { device_id, new_state } => {
                                    let _ = event_tx.send(AudioDeviceEvent::DeviceStateChanged {
                                        device_id: device_id.clone(),
                                        new_state,
                                    });
                                    // Trigger topology refresh
                                    if let Some(ref enumerator) = enumerator_inner {
                                        if let Ok(mut m) = enumerator.enumerate_devices(AudioDeviceType::Microphone) {
                                            disambiguate_device_names(&mut m);
                                            if let Ok(mut lock) = mics_arc.write() { *lock = m; }
                                        }
                                        if let Ok(mut p) = enumerator.enumerate_devices(AudioDeviceType::SystemAudio) {
                                            disambiguate_device_names(&mut p);
                                            if let Ok(mut lock) = playbacks_arc.write() { *lock = p; }
                                        }
                                        let _ = event_tx.send(AudioDeviceEvent::DeviceTopologyChanged);
                                    }
                                }
                                DeviceNotification::DeviceAdded { .. }
                                | DeviceNotification::DeviceRemoved { .. } => {
                                    if let Some(ref enumerator) = enumerator_inner {
                                        if let Ok(mut m) = enumerator.enumerate_devices(AudioDeviceType::Microphone) {
                                            disambiguate_device_names(&mut m);
                                            if let Ok(mut lock) = mics_arc.write() { *lock = m; }
                                        }
                                        if let Ok(mut p) = enumerator.enumerate_devices(AudioDeviceType::SystemAudio) {
                                            disambiguate_device_names(&mut p);
                                            if let Ok(mut lock) = playbacks_arc.write() { *lock = p; }
                                        }
                                        let _ = event_tx.send(AudioDeviceEvent::DeviceTopologyChanged);
                                    }
                                }
                                DeviceNotification::DefaultDeviceChanged { device_type, device_id } => {
                                    let _ = event_tx.send(AudioDeviceEvent::DefaultDeviceChanged {
                                        device_type,
                                        new_device_id: device_id,
                                    });
                                    if let Some(ref enumerator) = enumerator_inner {
                                        if let Ok(mut m) = enumerator.enumerate_devices(AudioDeviceType::Microphone) {
                                            disambiguate_device_names(&mut m);
                                            if let Ok(mut lock) = mics_arc.write() { *lock = m; }
                                        }
                                        if let Ok(mut p) = enumerator.enumerate_devices(AudioDeviceType::SystemAudio) {
                                            disambiguate_device_names(&mut p);
                                            if let Ok(mut lock) = playbacks_arc.write() { *lock = p; }
                                        }
                                    }
                                }
                                DeviceNotification::PropertyChanged { .. } => {}
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();

        self.listener_handle = handle;
    }
}

impl Drop for AudioDeviceManager {
    fn drop(&mut self) {
        self.listener_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.listener_handle.take() {
            let _ = handle.join();
        }
    }
}
