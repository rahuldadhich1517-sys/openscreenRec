use crate::types::*;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;

pub const WAVE_FORMAT_PCM: u16 = 1;
pub const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
pub const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

pub const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
pub const KSDATAFORMAT_SUBTYPE_PCM: GUID =
    GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

pub const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// Disambiguate duplicate friendly device names by appending index numbers.
pub fn disambiguate_device_names(devices: &mut [AudioDevice]) {
    use std::collections::HashMap;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for d in devices.iter() {
        *counts.entry(d.name.clone()).or_insert(0) += 1;
    }

    let mut current_indices: HashMap<String, usize> = HashMap::new();
    for d in devices.iter_mut() {
        if let Some(&total) = counts.get(&d.name) {
            if total > 1 {
                let idx = current_indices.entry(d.name.clone()).or_insert(0);
                *idx += 1;
                d.name = format!("{} ({})", d.name, idx);
            }
        }
    }
}

/// Ensure COM is initialized for the calling thread in multithreaded mode.
pub fn ensure_com_initialized() -> AudioResult<()> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        // S_OK (0), S_FALSE (1, already initialized on this thread), or RPC_E_CHANGED_MODE
        if hr.is_ok() || hr == S_FALSE || hr == RPC_E_CHANGED_MODE {
            Ok(())
        } else {
            Err(AudioCaptureError::Com(format!(
                "CoInitializeEx failed with HRESULT {:#x}",
                hr.0
            )))
        }
    }
}

pub unsafe fn parse_waveformatex(pwfx: *const WAVEFORMATEX) -> Option<AudioFormat> {
    if pwfx.is_null() {
        return None;
    }
    let wfx = &*pwfx;
    let channels = wfx.nChannels;
    let sample_rate = wfx.nSamplesPerSec;
    let bits_per_sample = wfx.wBitsPerSample;

    let is_float = if wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
        true
    } else if wfx.wFormatTag == WAVE_FORMAT_PCM {
        false
    } else if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
        if wfx.cbSize >= 22 {
            let ext = &*(pwfx as *const WAVEFORMATEXTENSIBLE);
            let subformat = ext.SubFormat;
            subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            false
        }
    } else {
        false
    };

    Some(AudioFormat::new(
        channels,
        sample_rate,
        bits_per_sample,
        is_float,
    ))
}

pub struct AudioDeviceEnumerator {
    enumerator: IMMDeviceEnumerator,
}

impl AudioDeviceEnumerator {
    pub fn new() -> AudioResult<Self> {
        ensure_com_initialized()?;
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("Failed to create MMDeviceEnumerator: {}", e)))?;
            Ok(Self { enumerator })
        }
    }

    pub fn inner(&self) -> &IMMDeviceEnumerator {
        &self.enumerator
    }

    /// Enumerate active devices for given device type (Microphone / SystemAudio).
    pub fn enumerate_devices(&self, device_type: AudioDeviceType) -> AudioResult<Vec<AudioDevice>> {
        let flow = match device_type {
            AudioDeviceType::Microphone => eCapture,
            AudioDeviceType::SystemAudio => eRender,
        };

        let default_id = self.get_default_device_id(device_type).ok();

        unsafe {
            let collection = self
                .enumerator
                .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("EnumAudioEndpoints failed: {}", e)))?;

            let count = collection
                .GetCount()
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("GetCount failed: {}", e)))?;

            let mut devices = Vec::with_capacity(count as usize);

            for i in 0..count {
                if let Ok(endpoint) = collection.Item(i) {
                    let is_default = if let Some(ref def_id) = default_id {
                        if let Ok(id) = self.get_device_id(&endpoint) {
                            &id == def_id
                        } else {
                            false
                        }
                    } else {
                        false
                    };

                    match self.extract_device_info(&endpoint, device_type, is_default) {
                        Ok(dev) => devices.push(dev),
                        Err(e) => {
                            eprintln!("[AudioDeviceEnumerator] Warning: failed to extract device info for index {}: {}", i, e);
                        }
                    }
                }
            }

            disambiguate_device_names(&mut devices);
            Ok(devices)
        }
    }

    /// Check if a specific device ID exists and is currently in the ACTIVE state.
    pub fn is_device_active(&self, device_id: &str) -> bool {
        unsafe {
            let hstring_id = HSTRING::from(device_id);
            if let Ok(endpoint) = self.enumerator.GetDevice(&hstring_id) {
                if let Ok(state) = endpoint.GetState() {
                    return state.0 == DEVICE_STATE_ACTIVE.0;
                }
            }
            false
        }
    }

    /// Query the default audio endpoint for the given device type.
    pub fn get_default_device(&self, device_type: AudioDeviceType) -> AudioResult<AudioDevice> {
        let flow = match device_type {
            AudioDeviceType::Microphone => eCapture,
            AudioDeviceType::SystemAudio => eRender,
        };

        unsafe {
            let endpoint = self
                .enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| AudioCaptureError::DeviceNotFound(format!("No default audio endpoint found for {}: {}", device_type, e)))?;

            self.extract_device_info(&endpoint, device_type, true)
        }
    }

    /// Query default device ID.
    pub fn get_default_device_id(&self, device_type: AudioDeviceType) -> AudioResult<String> {
        let flow = match device_type {
            AudioDeviceType::Microphone => eCapture,
            AudioDeviceType::SystemAudio => eRender,
        };

        unsafe {
            let endpoint = self
                .enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| AudioCaptureError::DeviceNotFound(format!("No default audio endpoint found for {}: {}", device_type, e)))?;
            self.get_device_id(&endpoint)
        }
    }

    /// Get an `IMMDevice` by its endpoint ID string.
    pub fn get_device_by_id(&self, device_id: &str) -> AudioResult<IMMDevice> {
        let hstring_id = HSTRING::from(device_id);
        unsafe {
            self.enumerator
                .GetDevice(&hstring_id)
                .map_err(|e| AudioCaptureError::DeviceNotFound(format!("Device '{}' not found: {}", device_id, e)))
        }
    }

    /// Extract device ID from IMMDevice.
    pub fn get_device_id(&self, device: &IMMDevice) -> AudioResult<String> {
        unsafe {
            let pwstr = device
                .GetId()
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("IMMDevice::GetId failed: {}", e)))?;
            let s = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
            Ok(s)
        }
    }

    /// Extract device friendly name from property store.
    pub fn get_device_friendly_name(&self, device: &IMMDevice) -> AudioResult<String> {
        unsafe {
            let props = device
                .OpenPropertyStore(STGM_READ)
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("OpenPropertyStore failed: {}", e)))?;
            let val = props
                .GetValue(&PKEY_DEVICE_FRIENDLY_NAME)
                .map_err(|e| AudioCaptureError::DeviceEnumeration(format!("GetValue(PKEY_DEVICE_FRIENDLY_NAME) failed: {}", e)))?;
            let name = val.to_string();
            if name.is_empty() {
                Ok("Generic Audio Device".to_string())
            } else {
                Ok(name)
            }
        }
    }

    /// Query mix format supported by the device.
    pub fn get_device_mix_format(&self, device: &IMMDevice) -> Option<AudioFormat> {
        unsafe {
            let client: windows::core::Result<IAudioClient> = device.Activate(CLSCTX_ALL, None);
            if let Ok(client) = client {
                if let Ok(pwfx) = client.GetMixFormat() {
                    let fmt = parse_waveformatex(pwfx);
                    CoTaskMemFree(Some(pwfx as *const _));
                    return fmt;
                }
            }
            None
        }
    }

    /// Extract complete `AudioDevice` metadata.
    fn extract_device_info(
        &self,
        endpoint: &IMMDevice,
        device_type: AudioDeviceType,
        is_default: bool,
    ) -> AudioResult<AudioDevice> {
        let id = self.get_device_id(endpoint)?;
        let name = self.get_device_friendly_name(endpoint)?;
        let state = unsafe {
            match endpoint.GetState() {
                Ok(st) => {
                    if st.0 == DEVICE_STATE_ACTIVE.0 {
                        AudioDeviceState::Active
                    } else if st.0 == DEVICE_STATE_DISABLED.0 {
                        AudioDeviceState::Disabled
                    } else if st.0 == DEVICE_STATE_NOTPRESENT.0 {
                        AudioDeviceState::NotPresent
                    } else if st.0 == DEVICE_STATE_UNPLUGGED.0 {
                        AudioDeviceState::Unplugged
                    } else {
                        AudioDeviceState::Active
                    }
                }
                Err(_) => AudioDeviceState::Active,
            }
        };

        let mix_format = self.get_device_mix_format(endpoint);

        Ok(AudioDevice {
            id,
            name,
            device_type,
            is_default,
            state,
            mix_format,
        })
    }
}
