use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use screenrec_core::error::{AppError, AppResult};
use windows::Win32::Media::MediaFoundation::*;

/// Media Foundation's URL resolver (`MFCreateSourceReaderFromURL` / `MFCreateSinkWriterFromURL`)
/// rejects Windows verbatim `\\?\` path prefixes produced by `fs::canonicalize()`. Strip that
/// prefix into a standard Win32 or UNC path while preserving path validity.
pub(crate) fn path_to_mf_url_string(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        Some(format!(r"\\{}", unc))
    } else if let Some(local) = raw.strip_prefix(r"\\?\") {
        Some(local.to_string())
    } else {
        Some(raw.to_string())
    }
}

static MF_INITIALIZED: AtomicBool = AtomicBool::new(false);

pub struct MediaFoundationContext;

impl MediaFoundationContext {
    pub fn init() -> AppResult<Self> {
        if !MF_INITIALIZED.swap(true, Ordering::SeqCst) {
            unsafe {
                MFStartup(MF_VERSION, MFSTARTUP_FULL)
                    .map_err(|e| AppError::Encoder(format!("MFStartup failed: {:?}", e)))?;
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundationContext {
    fn drop(&mut self) {
        // Keeps MF active until shutdown_mf() is called explicitly
    }
}

pub fn shutdown_mf() {
    if MF_INITIALIZED.swap(false, Ordering::SeqCst) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MftEncoderInfo {
    pub name: String,
    pub clsid: String,
    pub is_hardware: bool,
    pub is_async: bool,
}

pub fn enumerate_h264_encoders() -> AppResult<Vec<MftEncoderInfo>> {
    let _ctx = MediaFoundationContext::init()?;

    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }

    let out_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };

    let mut encoders = Vec::new();

    // Query both Hardware and Software categories to find all registered H.264 encoders
    let query_passes = [
        (MFT_ENUM_FLAG_HARDWARE, true),
        (MFT_ENUM_FLAG_SYNCMFT, false),
    ];

    for (flag, is_hw) in query_passes {
        let mut activate_ptrs: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;

        let hr = unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flag,
                None,
                Some(&out_type),
                &mut activate_ptrs,
                &mut count,
            )
        };

        if hr.is_ok() && !activate_ptrs.is_null() && count > 0 {
            let slice = unsafe { std::slice::from_raw_parts(activate_ptrs, count as usize) };
            for item in slice {
                if let Some(activate) = item {
                    let name = unsafe {
                        let mut name_buf = [0u16; 256];
                        let mut len = 0u32;
                        if activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut len)).is_ok() {
                            String::from_utf16_lossy(&name_buf[..len as usize])
                        } else {
                            "Unknown Encoder".to_string()
                        }
                    };

                    let clsid = unsafe {
                        if let Ok(guid) = activate.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) {
                            format!("{:?}", guid)
                        } else {
                            "Unknown CLSID".to_string()
                        }
                    };

                    let is_async = unsafe {
                        activate.GetUINT32(&MF_TRANSFORM_ASYNC).map(|v| v != 0).unwrap_or(false)
                    };

                    // Avoid duplicate entries across queries
                    if !encoders.iter().any(|e: &MftEncoderInfo| e.clsid == clsid) {
                        encoders.push(MftEncoderInfo {
                            name,
                            clsid,
                            is_hardware: is_hw,
                            is_async,
                        });
                    }
                }
            }

            unsafe {
                windows::Win32::System::Com::CoTaskMemFree(Some(activate_ptrs as *const _));
            }
        }
    }

    Ok(encoders)
}

pub fn enumerate_aac_encoders() -> AppResult<Vec<MftEncoderInfo>> {
    let _ctx = MediaFoundationContext::init()?;

    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }

    let out_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Audio,
        guidSubtype: MFAudioFormat_AAC,
    };

    let mut encoders = Vec::new();
    let mut activate_ptrs: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;

    let hr = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_AUDIO_ENCODER,
            MFT_ENUM_FLAG_ALL,
            None,
            Some(&out_type),
            &mut activate_ptrs,
            &mut count,
        )
    };

    if hr.is_ok() && !activate_ptrs.is_null() && count > 0 {
        let slice = unsafe { std::slice::from_raw_parts(activate_ptrs, count as usize) };
        for item in slice {
            if let Some(activate) = item {
                let name = unsafe {
                    let mut name_buf = [0u16; 256];
                    let mut len = 0u32;
                    if activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut len)).is_ok() {
                        String::from_utf16_lossy(&name_buf[..len as usize])
                    } else {
                        "Unknown Audio Encoder".to_string()
                    }
                };

                let clsid = unsafe {
                    if let Ok(guid) = activate.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) {
                        format!("{:?}", guid)
                    } else {
                        "Unknown CLSID".to_string()
                    }
                };

                let is_async = unsafe {
                    activate.GetUINT32(&MF_TRANSFORM_ASYNC).map(|v| v != 0).unwrap_or(false)
                };

                encoders.push(MftEncoderInfo {
                    name,
                    clsid,
                    is_hardware: false, // AAC encoder in Windows is optimized software MFT
                    is_async,
                });
            }
        }
        unsafe {
            windows::Win32::System::Com::CoTaskMemFree(Some(activate_ptrs as *const _));
        }
    }

    Ok(encoders)
}
