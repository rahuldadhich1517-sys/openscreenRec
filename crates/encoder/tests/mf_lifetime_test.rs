use screenrec_encoder::{Mp4VideoEncoder, VideoEncoderConfig};
use windows::core::Interface;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

unsafe fn get_com_refcount(tex: &ID3D11Texture2D) -> u32 {
    let raw = tex.as_raw();
    let vtbl = *(raw as *const *const usize);
    let add_ref: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        std::mem::transmute(*vtbl.add(1));
    let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
        std::mem::transmute(*vtbl.add(2));
    let _ = add_ref(raw);
    release(raw)
}

unsafe fn create_d3d11_and_textures(count: usize) -> (ID3D11Device, ID3D11DeviceContext, Vec<ID3D11Texture2D>) {
    let mut device = None;
    let mut context = None;
    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        None,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&feature_levels),
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut context),
    )
    .unwrap();
    let device = device.unwrap();
    let context = context.unwrap();

    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        let _ = mt.SetMultithreadProtected(true);
    }

    let tex_desc = D3D11_TEXTURE2D_DESC {
        Width: 1280,
        Height: 720,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };

    let mut textures = Vec::with_capacity(count);
    for _ in 0..count {
        let mut tex_opt = None;
        device.CreateTexture2D(&tex_desc, None, Some(&mut tex_opt)).unwrap();
        textures.push(tex_opt.unwrap());
    }
    (device, context, textures)
}

#[test]
fn test_empirical_mf_dxgi_surface_buffer_refcount_audit() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let (device, context, textures) = create_d3d11_and_textures(1);
        let tex = &textures[0];
        assert_eq!(get_com_refcount(tex), 1);

        let mut rtv_opt = None;
        device.CreateRenderTargetView(tex, None, Some(&mut rtv_opt)).unwrap();
        let rtv = rtv_opt.unwrap();
        assert_eq!(get_com_refcount(tex), 1);

        context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        context.ClearRenderTargetView(&rtv, &[0.1, 0.2, 0.3, 1.0]);
        context.OMSetRenderTargets(Some(&[None]), None);
        context.Flush();
        assert_eq!(get_com_refcount(tex), 1);

        // Scenario A: Retaining IMFSample keeps texture refcount elevated
        let buf: IMFMediaBuffer =
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, BOOL(0)).unwrap();
        let sample: IMFSample = MFCreateSample().unwrap();
        sample.AddBuffer(&buf).unwrap();
        assert!(get_com_refcount(tex) >= 2);

        // Scenario B: Dropping outer IMFSample while retaining IMFMediaBuffer MUST STILL elevate refcount
        drop(sample);
        assert!(
            get_com_refcount(tex) >= 2,
            "IMFMediaBuffer must continue holding COM reference after IMFSample drops"
        );

        // Scenario C: Multiple references via IMFDXGIBuffer::GetResource(&ID3D11Texture2D::IID)
        let dxgi_buf: IMFDXGIBuffer = buf.cast().unwrap();
        let mut extracted_tex_opt: Option<ID3D11Texture2D> = None;
        dxgi_buf
            .GetResource(
                &ID3D11Texture2D::IID,
                &mut extracted_tex_opt as *mut _ as *mut *mut std::ffi::c_void,
            )
            .unwrap();
        let extracted_tex = extracted_tex_opt.unwrap();
        assert!(get_com_refcount(tex) >= 3);

        drop(dxgi_buf);
        drop(buf);
        // Extracted ID3D11Texture2D alone still prevents premature reuse
        assert_eq!(get_com_refcount(tex), 2);

        // Delayed consumer release restores exact baseline
        drop(extracted_tex);
        assert_eq!(get_com_refcount(tex), 1);
    }
}

#[test]
fn test_sink_writer_async_mft_pool_retention_error_and_finalize() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let (device, _context, textures) = create_d3d11_and_textures(4);

        let temp_mp4 = std::env::temp_dir().join(format!("mf_pool_audit_{}.mp4", std::process::id()));
        let v_cfg = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 4_000_000,
            hardware_transforms: true,
        };
        let mut enc = Mp4VideoEncoder::create(&temp_mp4, v_cfg, Some(&device)).unwrap();

        // Rapidly submit 16 frames across 4 textures (0ms sleep) to test real async MFT pipeline behavior
        for frame_idx in 0..16 {
            let slot = frame_idx % 4;
            enc.write_texture_frame(&textures[slot], (frame_idx as i64) * 333_333, false)
                .unwrap();
        }

        // Immediately after rapid submission, check if any pool slots are still retained by async MFT
        let retained_immediately = textures.iter().filter(|t| get_com_refcount(t) > 1).count();
        println!(
            "[LifetimeAudit] Async MFT textures still retained immediately after burst write: {}/4",
            retained_immediately
        );

        // Finalize encoder: must flush all queued samples and release every COM texture reference
        let written = enc.finalize().unwrap();
        assert_eq!(written, 16);

        for (i, tex) in textures.iter().enumerate() {
            assert_eq!(
                get_com_refcount(tex),
                1,
                "Texture slot {} leaked COM reference after finalize()",
                i
            );
        }

        // Scenario D: Calling write_texture_frame after finalize() fails cleanly with zero refcount leak
        let err_res = enc.write_texture_frame(&textures[0], 16 * 333_333, false);
        assert!(err_res.is_err());
        assert_eq!(get_com_refcount(&textures[0]), 1);

        drop(enc);
        let _ = std::fs::remove_file(&temp_mp4);
    }
}

#[repr(C)]
struct ComLeaseTracker {
    vtbl: *const windows::core::IUnknown_Vtbl,
    ref_count: std::sync::atomic::AtomicU32,
    dropped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    dropped_at_us: std::sync::Arc<std::sync::atomic::AtomicU64>,
    epoch: std::time::Instant,
}

unsafe extern "system" fn lease_qi(
    this: *mut std::ffi::c_void,
    iid: *const windows::core::GUID,
    ppv: *mut *mut std::ffi::c_void,
) -> windows::core::HRESULT {
    if ppv.is_null() || iid.is_null() {
        return windows::core::HRESULT(-2147467261); // E_POINTER
    }
    if *iid == windows::core::IUnknown::IID {
        *ppv = this;
        lease_addref(this);
        windows::core::HRESULT(0)
    } else {
        *ppv = std::ptr::null_mut();
        windows::core::HRESULT(-2147467262) // E_NOINTERFACE
    }
}

unsafe extern "system" fn lease_addref(this: *mut std::ffi::c_void) -> u32 {
    let obj = &*(this as *const ComLeaseTracker);
    obj.ref_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

unsafe extern "system" fn lease_release(this: *mut std::ffi::c_void) -> u32 {
    let obj = &*(this as *const ComLeaseTracker);
    let prev = obj.ref_count.fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let boxed = Box::from_raw(this as *mut ComLeaseTracker);
        boxed.dropped_at_us.store(
            boxed.epoch.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Release,
        );
        boxed.dropped.store(true, std::sync::atomic::Ordering::Release);
    }
    prev - 1
}

static LEASE_VTBL: windows::core::IUnknown_Vtbl = windows::core::IUnknown_Vtbl {
    QueryInterface: lease_qi,
    AddRef: lease_addref,
    Release: lease_release,
};

unsafe fn make_lease_tracker(
    dropped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    dropped_at_us: std::sync::Arc<std::sync::atomic::AtomicU64>,
    epoch: std::time::Instant,
) -> windows::core::IUnknown {
    let boxed = Box::new(ComLeaseTracker {
        vtbl: &LEASE_VTBL,
        ref_count: std::sync::atomic::AtomicU32::new(1),
        dropped,
        dropped_at_us,
        epoch,
    });
    windows::core::IUnknown::from_raw(Box::into_raw(boxed) as *mut std::ffi::c_void)
}

#[repr(C)]
struct RawTrackedCallback {
    vtbl: *const IMFAsyncCallback_Vtbl,
    ref_count: std::sync::atomic::AtomicU32,
    invoked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

unsafe extern "system" fn cb_qi(
    this: *mut std::ffi::c_void,
    iid: *const windows::core::GUID,
    ppv: *mut *mut std::ffi::c_void,
) -> windows::core::HRESULT {
    if ppv.is_null() || iid.is_null() {
        return windows::core::HRESULT(-2147467261); // E_POINTER
    }
    let id = &*iid;
    if *id == windows::core::IUnknown::IID || *id == IMFAsyncCallback::IID {
        *ppv = this;
        cb_addref(this);
        windows::core::HRESULT(0)
    } else {
        *ppv = std::ptr::null_mut();
        windows::core::HRESULT(-2147467262) // E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_addref(this: *mut std::ffi::c_void) -> u32 {
    let obj = &*(this as *const RawTrackedCallback);
    obj.ref_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

unsafe extern "system" fn cb_release(this: *mut std::ffi::c_void) -> u32 {
    let obj = &*(this as *const RawTrackedCallback);
    let prev = obj.ref_count.fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        drop(Box::from_raw(this as *mut RawTrackedCallback));
    }
    prev - 1
}

unsafe extern "system" fn cb_get_params(
    _this: *mut std::ffi::c_void,
    pdwflags: *mut u32,
    pdwqueue: *mut u32,
) -> windows::core::HRESULT {
    if !pdwflags.is_null() {
        *pdwflags = 0;
    }
    if !pdwqueue.is_null() {
        *pdwqueue = MFASYNC_CALLBACK_QUEUE_MULTITHREADED;
    }
    windows::core::HRESULT(0)
}

unsafe extern "system" fn cb_invoke(
    this: *mut std::ffi::c_void,
    _pasyncresult: *mut std::ffi::c_void,
) -> windows::core::HRESULT {
    let obj = &*(this as *const RawTrackedCallback);
    obj.invoked.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    windows::core::HRESULT(0)
}

static TRACKED_CB_VTBL: IMFAsyncCallback_Vtbl = IMFAsyncCallback_Vtbl {
    base__: windows::core::IUnknown_Vtbl {
        QueryInterface: cb_qi,
        AddRef: cb_addref,
        Release: cb_release,
    },
    GetParameters: cb_get_params,
    Invoke: cb_invoke,
};

unsafe fn make_tracked_callback(invoked: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> IMFAsyncCallback {
    let boxed = Box::new(RawTrackedCallback {
        vtbl: &TRACKED_CB_VTBL,
        ref_count: std::sync::atomic::AtomicU32::new(1),
        invoked,
    });
    IMFAsyncCallback::from_raw(Box::into_raw(boxed) as *mut std::ffi::c_void)
}

#[test]
fn test_empirical_dxgi_buffer_setunknown_vs_com_refcount_on_async_hw_mft() {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let (device, _context, textures) = create_d3d11_and_textures(4);

        // 1. Verify SetUnknown / GetUnknown round-trip on IMFDXGIBuffer directly
        let custom_guid = windows::core::GUID::from_u128(0x11223344_5566_7788_99aa_bbccddeeff00);
        let epoch = Instant::now();
        let tracker_dropped = Arc::new(AtomicBool::new(false));
        let tracker_dropped_us = Arc::new(AtomicU64::new(0));
        let tracker_unk = make_lease_tracker(
            tracker_dropped.clone(),
            tracker_dropped_us.clone(),
            epoch,
        );

        let buf: IMFMediaBuffer =
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &textures[0], 0, BOOL(0)).unwrap();
        let dxgi_buf: IMFDXGIBuffer = buf.cast().unwrap();
        dxgi_buf.SetUnknown(&custom_guid, &tracker_unk).unwrap();

        let mut fetched_unk: Option<windows::core::IUnknown> = None;
        dxgi_buf
            .GetUnknown(
                &custom_guid,
                &windows::core::IUnknown::IID,
                &mut fetched_unk as *mut _ as *mut *mut std::ffi::c_void,
            )
            .unwrap();
        assert!(fetched_unk.is_some());
        drop(fetched_unk);
        drop(tracker_unk);
        assert!(!tracker_dropped.load(Ordering::Acquire), "SetUnknown attachment must keep IUnknown alive while IMFMediaBuffer lives");

        drop(dxgi_buf);
        drop(buf);
        assert!(tracker_dropped.load(Ordering::Acquire), "Destroying IMFMediaBuffer must drop SetUnknown attachment");

        // 2. Test on LIVE async Intel QSV H.264 HW MFT via Mp4VideoEncoder
        let temp_mp4 = std::env::temp_dir().join(format!("mf_setunknown_audit_{}.mp4", std::process::id()));
        let v_cfg = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: None,
            in_height: None,
            fps: 60,
            bitrate: 4_000_000,
            hardware_transforms: true,
        };
        let mut enc = Mp4VideoEncoder::create(&temp_mp4, v_cfg, Some(&device)).unwrap();

        let mut frame_records = Vec::new();
        for frame_idx in 0..16 {
            let slot = frame_idx % 4;
            let d_flag = Arc::new(AtomicBool::new(false));
            let d_us = Arc::new(AtomicU64::new(0));
            let lease_unk = make_lease_tracker(d_flag.clone(), d_us.clone(), epoch);

            enc.write_texture_frame_with_lease(
                &textures[slot],
                (frame_idx as i64) * 166_667,
                false,
                Some(&lease_unk),
            )
            .unwrap();
            drop(lease_unk);

            frame_records.push((frame_idx, slot, d_flag, d_us));
        }

        // Poll at 0ms, 5ms, 20ms, 50ms, 100ms BEFORE finalize() to detect ANY divergence between
        // SetUnknown tracker drop vs raw ID3D11Texture2D refcount!
        let mut mismatch_detected = false;
        for wait_ms in [0u64, 5, 15, 30, 50] {
            if wait_ms > 0 {
                std::thread::sleep(Duration::from_millis(wait_ms));
            }
            for slot in 0..4 {
                let any_active_tracker_on_slot = frame_records
                    .iter()
                    .any(|(_, s, flag, _)| *s == slot && !flag.load(Ordering::Acquire));
                let tex_ref = get_com_refcount(&textures[slot]);
                println!(
                    "[EmpiricalPoll t=+{}ms] slot={} any_tracker_alive={} diagnostic_tex_refcount={}",
                    epoch.elapsed().as_millis(),
                    slot,
                    any_active_tracker_on_slot,
                    tex_ref
                );
                if !any_active_tracker_on_slot && tex_ref > 1 {
                    mismatch_detected = true;
                    println!(
                        "!!! CRITICAL FINDING: SetUnknown tracker ALREADY dropped for slot {}, YET diagnostic_tex_refcount={} > 1 !!!",
                        slot, tex_ref
                    );
                }
            }
        }

        let written = enc.finalize().unwrap();
        assert_eq!(written, 16);

        for (frame_idx, slot, flag, us) in &frame_records {
            assert!(
                flag.load(Ordering::Acquire),
                "Frame {} (slot {}) SetUnknown tracker leaked after finalize!",
                frame_idx,
                slot
            );
            println!(
                "[TrackerTiming] frame={} slot={} dropped_at={}us",
                frame_idx,
                slot,
                us.load(Ordering::Acquire)
            );
        }
        println!("[EmpiricalResult] buffer_dropped_before_texture_released={}", mismatch_detected);

        // 3. Also test MFCreateTrackedSample notification count through SinkWriter
        let tracked_cb_count = Arc::new(AtomicUsize::new(0));
        let cb: IMFAsyncCallback = make_tracked_callback(tracked_cb_count.clone());
        let tracked_sample: IMFTrackedSample = MFCreateTrackedSample().unwrap();
        tracked_sample.SetAllocator(&cb, None).unwrap();
        let buf2: IMFMediaBuffer =
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &textures[0], 0, BOOL(0)).unwrap();
        let max_len = buf2.GetMaxLength().unwrap();
        buf2.SetCurrentLength(max_len).unwrap();
        let mf_sample2: IMFSample = tracked_sample.cast().unwrap();
        mf_sample2.AddBuffer(&buf2).unwrap();
        drop(mf_sample2);
        drop(buf2);
        std::thread::sleep(Duration::from_millis(20));
        println!(
            "[TrackedSampleBaseline] callback_invoked_on_drop={}",
            tracked_cb_count.load(Ordering::Acquire)
        );

        drop(enc);
        let _ = std::fs::remove_file(&temp_mp4);
    }
}

#[test]
fn test_single_frame_per_slot_1to1_buffer_vs_texture_release() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let (device, _context, textures) = create_d3d11_and_textures(4);
        let temp_mp4 = std::env::temp_dir().join(format!("mf_1to1_audit_{}.mp4", std::process::id()));
        let v_cfg = VideoEncoderConfig {
            width: 1280,
            height: 720,
            in_width: None,
            in_height: None,
            fps: 60,
            bitrate: 4_000_000,
            hardware_transforms: true,
        };
        let mut enc = Mp4VideoEncoder::create(&temp_mp4, v_cfg, Some(&device)).unwrap();

        let epoch = Instant::now();
        let mut records = Vec::new();
        for slot in 0..4 {
            let d_flag = Arc::new(AtomicBool::new(false));
            let d_us = Arc::new(AtomicU64::new(0));
            let lease_unk = make_lease_tracker(d_flag.clone(), d_us.clone(), epoch);
            enc.write_texture_frame_with_lease(
                &textures[slot],
                (slot as i64) * 166_667,
                false,
                Some(&lease_unk),
            )
            .unwrap();
            drop(lease_unk);
            records.push((slot, d_flag, d_us));
        }

        // Busy-poll for up to 120ms to catch ANY instant where SetUnknown dropped while texture refcount > 1
        let mut early_buffer_drop_observed = false;
        let deadline = Instant::now() + Duration::from_millis(120);
        while Instant::now() < deadline {
            let mut all_dropped = true;
            for (slot, d_flag, _) in &records {
                let dropped = d_flag.load(Ordering::Acquire);
                let tex_ref = get_com_refcount(&textures[*slot]);
                if !dropped {
                    all_dropped = false;
                } else if tex_ref > 1 {
                    // Yield briefly in case ~microseconds inside IMFMediaBuffer::~DXGIBuffer destructor order
                    std::thread::yield_now();
                    let tex_ref_after = get_com_refcount(&textures[*slot]);
                    if tex_ref_after > 1 {
                        early_buffer_drop_observed = true;
                        println!(
                            "[1to1Audit] WARNING slot={} SetUnknown dropped BEFORE texture ref returned to 1 (ref={})",
                            slot, tex_ref_after
                        );
                    }
                }
            }
            if all_dropped {
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }

        for (slot, d_flag, d_us) in &records {
            println!(
                "[1to1Audit] before_finalize slot={} tracker_dropped={} dropped_at={}us diagnostic_tex_ref={}",
                slot,
                d_flag.load(Ordering::Acquire),
                d_us.load(Ordering::Acquire),
                get_com_refcount(&textures[*slot])
            );
        }

        let written = enc.finalize().unwrap();
        assert_eq!(written, 4);

        for (slot, d_flag, d_us) in &records {
            assert!(d_flag.load(Ordering::Acquire));
            assert_eq!(get_com_refcount(&textures[*slot]), 1);
            println!(
                "[1to1Audit] after_finalize slot={} tracker_dropped=true dropped_at={}us diagnostic_tex_ref=1",
                slot,
                d_us.load(Ordering::Acquire),
            );
        }
        println!(
            "[1to1Audit] early_buffer_drop_observed={}",
            early_buffer_drop_observed
        );

        drop(enc);
        let _ = std::fs::remove_file(&temp_mp4);
    }
}

#[test]
fn test_setunknown_delayed_consumption_failure_and_repeated_cycles() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let (device, _context, textures) = create_d3d11_and_textures(4);
        let custom_guid = windows::core::GUID::from_u128(0x7c8e2f10_5a31_4c92_9b4d_8e1a2b3c4d5e);
        let epoch = Instant::now();

        // 1. Delayed consumption simulation: retain DXGI buffer for 60ms after IMFSample drops
        let delayed_flag = Arc::new(AtomicBool::new(false));
        let delayed_us = Arc::new(AtomicU64::new(0));
        let delayed_unk = make_lease_tracker(delayed_flag.clone(), delayed_us.clone(), epoch);
        let delayed_buf: IMFMediaBuffer =
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &textures[0], 0, BOOL(0)).unwrap();
        let delayed_dxgi: IMFDXGIBuffer = delayed_buf.cast().unwrap();
        delayed_dxgi.SetUnknown(&custom_guid, &delayed_unk).unwrap();
        let delayed_sample: IMFSample = MFCreateSample().unwrap();
        delayed_sample.AddBuffer(&delayed_buf).unwrap();

        drop(delayed_unk);
        drop(delayed_dxgi);
        drop(delayed_sample);
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            !delayed_flag.load(Ordering::Acquire),
            "SetUnknown lease must remain active during 60ms delayed consumption"
        );
        drop(delayed_buf);
        assert!(
            delayed_flag.load(Ordering::Acquire),
            "SetUnknown lease must drop immediately once delayed consumer releases IMFMediaBuffer"
        );

        // 2. Repeated start/stop encoder cycles (5 cycles, 12 frames each across 4 textures)
        for cycle in 0..5 {
            let temp_mp4 = std::env::temp_dir().join(format!(
                "mf_cycle_{}_{}.mp4",
                std::process::id(),
                cycle
            ));
            let v_cfg = VideoEncoderConfig {
                width: 1280,
                height: 720,
                in_width: None,
                in_height: None,
                fps: 60,
                bitrate: 4_000_000,
                hardware_transforms: true,
            };
            let mut enc = Mp4VideoEncoder::create(&temp_mp4, v_cfg, Some(&device)).unwrap();

            let mut cycle_trackers = Vec::new();
            for frame_idx in 0..12 {
                let slot = frame_idx % 4;
                let flag = Arc::new(AtomicBool::new(false));
                let us = Arc::new(AtomicU64::new(0));
                let unk = make_lease_tracker(flag.clone(), us, epoch);
                enc.write_texture_frame_with_lease(
                    &textures[slot],
                    (frame_idx as i64) * 166_667,
                    false,
                    Some(&unk),
                )
                .unwrap();
                drop(unk);
                cycle_trackers.push(flag);
            }

            let written = enc.finalize().unwrap();
            assert_eq!(written, 12);

            for (idx, flag) in cycle_trackers.iter().enumerate() {
                assert!(
                    flag.load(Ordering::Acquire),
                    "Cycle {} frame {} leaked SetUnknown lease after finalize",
                    cycle,
                    idx
                );
            }

            // 3. WriteSample / encoder failure after finalize with a fresh SetUnknown attachment
            let err_flag = Arc::new(AtomicBool::new(false));
            let err_us = Arc::new(AtomicU64::new(0));
            let err_unk = make_lease_tracker(err_flag.clone(), err_us, epoch);
            let err_res = enc.write_texture_frame_with_lease(
                &textures[0],
                12 * 166_667,
                false,
                Some(&err_unk),
            );
            assert!(err_res.is_err());
            drop(err_unk);
            assert!(
                err_flag.load(Ordering::Acquire),
                "Failed WriteSample path must immediately release SetUnknown lease"
            );

            for (slot, tex) in textures.iter().enumerate() {
                assert_eq!(
                    get_com_refcount(tex),
                    1,
                    "Cycle {} slot {} leaked COM texture reference",
                    cycle,
                    slot
                );
            }

            drop(enc);
            let _ = std::fs::remove_file(&temp_mp4);
        }
    }
}
