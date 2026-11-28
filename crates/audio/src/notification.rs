#![allow(non_snake_case)]

use crate::types::*;
use crossbeam_channel::{Receiver, Sender};
use windows::core::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;

#[derive(Debug, Clone)]
pub enum DeviceNotification {
    StateChanged {
        device_id: String,
        new_state: AudioDeviceState,
    },
    DeviceAdded {
        device_id: String,
    },
    DeviceRemoved {
        device_id: String,
    },
    DefaultDeviceChanged {
        device_type: AudioDeviceType,
        device_id: String,
    },
    PropertyChanged {
        device_id: String,
    },
}

#[windows::core::interface("7991eec9-7e89-4d85-8390-6c703cec60c0")]
pub unsafe trait INotificationClient: IUnknown {
    fn OnDeviceStateChanged(&self, pwstrdeviceid: PCWSTR, dwnewstate: u32) -> HRESULT;
    fn OnDeviceAdded(&self, pwstrdeviceid: PCWSTR) -> HRESULT;
    fn OnDeviceRemoved(&self, pwstrdeviceid: PCWSTR) -> HRESULT;
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        pwstrdefaultdeviceid: PCWSTR,
    ) -> HRESULT;
    fn OnPropertyValueChanged(&self, pwstrdeviceid: PCWSTR, key: *const PROPERTYKEY) -> HRESULT;
}

#[windows::core::implement(INotificationClient)]
struct NotificationCallback {
    sender: Sender<DeviceNotification>,
}

#[allow(non_snake_case)]
impl INotificationClient_Impl for NotificationCallback_Impl {
    unsafe fn OnDeviceStateChanged(&self, pwstrdeviceid: PCWSTR, dwnewstate: u32) -> HRESULT {
        let device_id = pwstrdeviceid.to_string().unwrap_or_default();
        let new_state = if dwnewstate == DEVICE_STATE_ACTIVE.0 {
            AudioDeviceState::Active
        } else if dwnewstate == DEVICE_STATE_DISABLED.0 {
            AudioDeviceState::Disabled
        } else if dwnewstate == DEVICE_STATE_NOTPRESENT.0 {
            AudioDeviceState::NotPresent
        } else if dwnewstate == DEVICE_STATE_UNPLUGGED.0 {
            AudioDeviceState::Unplugged
        } else {
            AudioDeviceState::Active
        };

        let _ = self.sender.send(DeviceNotification::StateChanged {
            device_id,
            new_state,
        });
        HRESULT(0)
    }

    unsafe fn OnDeviceAdded(&self, pwstrdeviceid: PCWSTR) -> HRESULT {
        let device_id = pwstrdeviceid.to_string().unwrap_or_default();
        let _ = self.sender.send(DeviceNotification::DeviceAdded { device_id });
        HRESULT(0)
    }

    unsafe fn OnDeviceRemoved(&self, pwstrdeviceid: PCWSTR) -> HRESULT {
        let device_id = pwstrdeviceid.to_string().unwrap_or_default();
        let _ = self.sender.send(DeviceNotification::DeviceRemoved { device_id });
        HRESULT(0)
    }

    unsafe fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        pwstrdefaultdeviceid: PCWSTR,
    ) -> HRESULT {
        let device_id = pwstrdefaultdeviceid.to_string().unwrap_or_default();
        let device_type = if flow == eCapture {
            AudioDeviceType::Microphone
        } else {
            AudioDeviceType::SystemAudio
        };

        let _ = self.sender.send(DeviceNotification::DefaultDeviceChanged {
            device_type,
            device_id,
        });
        HRESULT(0)
    }

    unsafe fn OnPropertyValueChanged(&self, pwstrdeviceid: PCWSTR, _key: *const PROPERTYKEY) -> HRESULT {
        let device_id = pwstrdeviceid.to_string().unwrap_or_default();
        let _ = self.sender.send(DeviceNotification::PropertyChanged { device_id });
        HRESULT(0)
    }
}

pub struct AudioNotificationSubscription {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    receiver: Receiver<DeviceNotification>,
}

impl AudioNotificationSubscription {
    pub fn new(enumerator: &IMMDeviceEnumerator) -> AudioResult<Self> {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let callback = NotificationCallback { sender };
        let client_interface: INotificationClient = callback.into();
        let client: IMMNotificationClient = client_interface.cast().map_err(|e| {
            AudioCaptureError::DeviceEnumeration(format!("Failed to cast notification callback to IMMNotificationClient: {}", e))
        })?;

        unsafe {
            enumerator
                .RegisterEndpointNotificationCallback(&client)
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("RegisterEndpointNotificationCallback failed: {}", e)))?;
        }

        Ok(Self {
            enumerator: enumerator.clone(),
            client,
            receiver,
        })
    }

    pub fn receiver(&self) -> &Receiver<DeviceNotification> {
        &self.receiver
    }
}

impl Drop for AudioNotificationSubscription {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}
