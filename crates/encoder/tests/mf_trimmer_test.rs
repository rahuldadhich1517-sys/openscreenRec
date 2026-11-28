use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use screenrec_core::{parse_mp4_metadata, TrimRange};
use screenrec_encoder::{
    classify_transform_telemetry, inspect_mp4_via_media_foundation, run_trim_pipeline,
    ActiveTransformRecord, AudioEncoderConfig, DxvaActivationStatus, DxvaConfigMode,
    HardwareMftStatus, HardwarePreference, MediaFoundationContext, Mp4VideoEncoder,
    SoftwareModeAuditStatus, TrimPipelineConfig, TrimmerError, VideoEncoderConfig,
};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openscreenrec_trimmer_{}_{}",
        label,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn create_test_d3d11_texture(width: u32, height: u32) -> (ID3D11Device, ID3D11Texture2D) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .unwrap();
        let device = device.unwrap();
        let context = context.unwrap();

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
        let tex = tex.unwrap();

        let mut rtv = None;
        device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap();
        let rtv = rtv.unwrap();
        context.ClearRenderTargetView(&rtv, &[0.15, 0.45, 0.75, 1.0]);
        context.Flush();

        (device, tex)
    }
}

fn create_test_mp4_fixture(path: &Path, with_audio: bool, num_frames: usize) {
    let (device, tex) = create_test_d3d11_texture(640, 360);
    let v_cfg = VideoEncoderConfig {
        width: 640,
        height: 360,
        in_width: None,
        in_height: None,
        fps: 30,
        bitrate: 2_000_000,
        hardware_transforms: false,
    };
    let a_cfg = if with_audio {
        Some(AudioEncoderConfig::default())
    } else {
        None
    };

    let mut enc = Mp4VideoEncoder::create_with_audio(path, v_cfg, a_cfg, Some(&device)).unwrap();
    let frame_dur = 333_333i64;
    let samples_per_frame = (48_000 / 30) * 2;
    let audio_chunk = vec![0.12f32; samples_per_frame];

    for idx in 0..num_frames {
        enc.write_texture_frame(&tex, (idx as i64) * frame_dur, idx == 0)
            .unwrap();
        if with_audio {
            enc.write_audio_samples(&audio_chunk).unwrap();
        }
    }
    enc.finalize().unwrap();
}

fn create_audio_only_mp4_fixture(path: &Path) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _mf = MediaFoundationContext::init().unwrap();

        let path_str = path.to_str().unwrap();
        let h_path = HSTRING::from(path_str);
        let sink_writer = MFCreateSinkWriterFromURL(PCWSTR(h_path.as_ptr()), None, None).unwrap();

        let out_audio = MFCreateMediaType().unwrap();
        out_audio.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
        out_audio.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).unwrap();
        out_audio.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).unwrap();
        out_audio.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000).unwrap();
        out_audio.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).unwrap();
        out_audio.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000).unwrap();
        let stream_idx = sink_writer.AddStream(&out_audio).unwrap();

        let in_audio = MFCreateMediaType().unwrap();
        in_audio.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
        in_audio.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).unwrap();
        in_audio.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).unwrap();
        in_audio.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000).unwrap();
        in_audio.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).unwrap();
        in_audio.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).unwrap();
        in_audio.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000).unwrap();
        sink_writer.SetInputMediaType(stream_idx, &in_audio, None).unwrap();

        sink_writer.BeginWriting().unwrap();
        for idx in 0..10i64 {
            let buf = MFCreateMemoryBuffer(4096).unwrap();
            buf.SetCurrentLength(4096).unwrap();
            let sample = MFCreateSample().unwrap();
            sample.AddBuffer(&buf).unwrap();
            sample.SetSampleTime(idx * 213_333).unwrap();
            sample.SetSampleDuration(213_333).unwrap();
            sink_writer.WriteSample(stream_idx, &sample).unwrap();
        }
        sink_writer.Finalize().unwrap();
    }
}

#[test]
fn test_trimmer_h264_aac_auto_and_reopen_via_mf() {
    let dir = make_temp_dir("h264_aac");
    let src = dir.join("source_av.mp4");
    let staging = dir.join("source_av_trimmed.job1.partial.mp4");
    create_test_mp4_fixture(&src, true, 30);

    let src_bytes_before = fs::read(&src).unwrap();

    let mut cfg = TrimPipelineConfig::new(src.clone(), staging.clone());
    cfg.hardware_preference = HardwarePreference::Auto;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 0,
        end_100ns: 5_000_000,
    });

    let res = run_trim_pipeline(&cfg, None).expect("Auto H.264+AAC trim pipeline should succeed");
    assert!(staging.exists(), "Finalized staging MP4 must exist");
    assert!(res.video_frames_written > 0);
    assert!(res.audio_blocks_written > 0);
    assert!(res.source_properties.has_audio);
    assert_eq!(res.telemetry.hardware_preference, HardwarePreference::Auto);
    assert!(res.telemetry.hardware_requested);
    assert!(res.telemetry.source_reader_has_d3d_manager);
    assert_eq!(res.telemetry.dxva_config, DxvaConfigMode::EnabledRequested);
    // Inbox decoder does not positively confirm DXVA activation via MF API -> must be Unknown (not Confirmed or Disabled)
    assert_eq!(res.telemetry.dxva_activation, DxvaActivationStatus::Unknown);
    assert!(!res.telemetry.negotiated_video_subtype.is_empty());
    assert!(
        !res.telemetry.encoder_transforms.is_empty(),
        "Expected IMFSinkWriterEx transform telemetry"
    );
    assert_eq!(
        res.telemetry.samples_backed_by_dxgi_buffer,
        res.telemetry.dxgi_buffer_samples > 0
    );

    println!(
        "[Step3 Telemetry H264+AAC] subtype={}, pref={:?}, hw_req={}, d3d11={}, reader_d3d_mgr={}, dxva_cfg={:?}, dxva_act={:?}, dec_hw_mft={:?}, enc_hw_mft={:?}, sw_audit={:?}, sw_fallback={}, dxgi_backed={}, dxgi_samples={}, cpu_samples={}, dec_transforms={:?}, enc_transforms={:?}",
        res.telemetry.negotiated_video_subtype,
        res.telemetry.hardware_preference,
        res.telemetry.hardware_requested,
        res.telemetry.hardware_d3d11_initialized,
        res.telemetry.source_reader_has_d3d_manager,
        res.telemetry.dxva_config,
        res.telemetry.dxva_activation,
        res.telemetry.decoder_hardware_mft,
        res.telemetry.encoder_hardware_mft,
        res.telemetry.software_mode_audit,
        res.telemetry.used_software_fallback,
        res.telemetry.samples_backed_by_dxgi_buffer,
        res.telemetry.dxgi_buffer_samples,
        res.telemetry.cpu_memory_samples,
        res.telemetry.decoder_transforms,
        res.telemetry.encoder_transforms
    );

    // Reopen generated MP4 through Media Foundation AND decode all samples to EOF
    let mf_props = inspect_mp4_via_media_foundation(&staging).unwrap();
    assert_eq!(mf_props.width, 640);
    assert_eq!(mf_props.height, 360);
    assert!(mf_props.has_audio);
    assert!(mf_props.duration_100ns > 0);

    let (decoded_v, decoded_a) = decode_all_samples_via_mf(&staging);
    assert_eq!(decoded_v, 30, "All 30 re-encoded video frames must decode to EOF");
    assert!(decoded_a > 0, "Re-encoded AAC stream must decode audio packets to EOF");

    let core_meta = parse_mp4_metadata(&staging).unwrap();
    assert_eq!(core_meta.width, 640);
    assert_eq!(core_meta.height, 360);
    assert!(core_meta.has_audio);
    assert!(core_meta.duration_secs > 0.0);

    // Source file must remain completely untouched
    assert_eq!(fs::read(&src).unwrap(), src_bytes_before);

    let _ = fs::remove_dir_all(&dir);
}

fn decode_all_samples_via_mf(path: &Path) -> (u64, u64) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _mf = MediaFoundationContext::init().unwrap();
        let h_path = HSTRING::from(path.to_str().unwrap());
        let reader = MFCreateSourceReaderFromURL(PCWSTR(h_path.as_ptr()), None).unwrap();

        let mut video_idx = None;
        let mut audio_idx = None;
        for idx in 0..8u32 {
            let Ok(mt) = reader.GetNativeMediaType(idx, 0) else {
                break;
            };
            let major = mt.GetGUID(&MF_MT_MAJOR_TYPE).unwrap();
            if major == MFMediaType_Video && video_idx.is_none() {
                video_idx = Some(idx);
                let dec_mt = MFCreateMediaType().unwrap();
                dec_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
                dec_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).unwrap();
                reader.SetCurrentMediaType(idx, None, &dec_mt).unwrap();
            } else if major == MFMediaType_Audio && audio_idx.is_none() {
                audio_idx = Some(idx);
                let dec_mt = MFCreateMediaType().unwrap();
                dec_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
                dec_mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).unwrap();
                reader.SetCurrentMediaType(idx, None, &dec_mt).unwrap();
            }
        }

        let mut v_count = 0u64;
        let mut a_count = 0u64;
        let mut v_done = video_idx.is_none();
        let mut a_done = audio_idx.is_none();
        while !(v_done && a_done) {
            let mut stream = 0u32;
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            reader
                .ReadSample(
                    MF_SOURCE_READER_ANY_STREAM.0 as u32,
                    0,
                    Some(&mut stream),
                    Some(&mut flags),
                    Some(&mut ts),
                    Some(&mut sample),
                )
                .unwrap();
            assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32, 0);
            if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                if Some(stream) == video_idx {
                    v_done = true;
                } else if Some(stream) == audio_idx {
                    a_done = true;
                }
            }
            if sample.is_some() {
                if Some(stream) == video_idx {
                    v_count += 1;
                } else if Some(stream) == audio_idx {
                    a_count += 1;
                }
            }
        }
        (v_count, a_count)
    }
}

#[test]
fn test_trimmer_video_only_source_produces_video_only_mp4() {
    let dir = make_temp_dir("video_only");
    let src = dir.join("source_v.mp4");
    let staging = dir.join("source_v_trimmed.job2.partial.mp4");
    create_test_mp4_fixture(&src, false, 20);

    let mut cfg = TrimPipelineConfig::new(src.clone(), staging.clone());
    cfg.hardware_preference = HardwarePreference::Software;

    let res = run_trim_pipeline(&cfg, None).expect("Video-only pipeline should succeed");
    assert_eq!(res.audio_blocks_written, 0);
    assert!(!res.source_properties.has_audio);
    assert_eq!(res.telemetry.hardware_preference, HardwarePreference::Software);
    assert!(!res.telemetry.hardware_requested);
    assert!(!res.telemetry.source_reader_has_d3d_manager);
    assert_eq!(
        res.telemetry.dxva_config,
        DxvaConfigMode::UnavailableNoD3dManager
    );
    assert_eq!(
        res.telemetry.dxva_activation,
        DxvaActivationStatus::Unavailable
    );
    assert_eq!(res.telemetry.decoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(res.telemetry.encoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(
        res.telemetry.software_mode_audit,
        SoftwareModeAuditStatus::NoHardwareMftObserved
    );
    assert!(!res.telemetry.samples_backed_by_dxgi_buffer);
    assert_eq!(res.telemetry.dxgi_buffer_samples, 0);
    println!(
        "[Step3 Telemetry Software Video-Only] dec_transforms={:?}, enc_transforms={:?}",
        res.telemetry.decoder_transforms, res.telemetry.encoder_transforms
    );

    let mf_props = inspect_mp4_via_media_foundation(&staging).unwrap();
    assert_eq!(mf_props.width, 640);
    assert_eq!(mf_props.height, 360);
    assert!(!mf_props.has_audio);

    let core_meta = parse_mp4_metadata(&staging).unwrap();
    assert!(!core_meta.has_audio);
    assert_eq!(core_meta.width, 640);
    assert_eq!(core_meta.height, 360);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_trimmer_hardware_unavailable_and_software_fallback() {
    let dir = make_temp_dir("hw_fallback");
    let src = dir.join("source.mp4");
    create_test_mp4_fixture(&src, true, 15);

    // 1. Forced Hardware mode with simulated hardware unavailability -> explicit error + no staging leak
    let staging_hw_fail = dir.join("hw_fail.job3.partial.mp4");
    let mut cfg_hw_only = TrimPipelineConfig::new(src.clone(), staging_hw_fail.clone());
    cfg_hw_only.hardware_preference = HardwarePreference::Hardware;
    cfg_hw_only.simulate_hardware_unavailable = true;

    let err = run_trim_pipeline(&cfg_hw_only, None).unwrap_err();
    assert!(matches!(err, TrimmerError::HardwareTransformUnavailable(_)));
    assert!(!staging_hw_fail.exists());

    // 2. Auto mode with simulated hardware unavailability -> clean fallback to software MFTs
    let staging_auto = dir.join("auto_fallback.job4.partial.mp4");
    let mut cfg_auto = TrimPipelineConfig::new(src.clone(), staging_auto.clone());
    cfg_auto.hardware_preference = HardwarePreference::Auto;
    cfg_auto.simulate_hardware_unavailable = true;

    let res = run_trim_pipeline(&cfg_auto, None).expect("Auto fallback should succeed");
    assert_eq!(res.telemetry.hardware_preference, HardwarePreference::Auto);
    assert!(res.telemetry.hardware_requested);
    assert!(res.telemetry.used_software_fallback);
    assert!(res.telemetry.fallback_reason.is_some());
    assert!(!res.telemetry.hardware_d3d11_initialized);
    assert!(!res.telemetry.source_reader_has_d3d_manager);
    assert_eq!(
        res.telemetry.dxva_config,
        DxvaConfigMode::UnavailableNoD3dManager
    );
    assert_eq!(
        res.telemetry.dxva_activation,
        DxvaActivationStatus::Unavailable
    );
    assert_eq!(res.telemetry.decoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(res.telemetry.encoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(
        res.telemetry.software_mode_audit,
        SoftwareModeAuditStatus::NoHardwareMftObserved
    );
    assert!(staging_auto.exists());

    let mf_props = inspect_mp4_via_media_foundation(&staging_auto).unwrap();
    assert!(mf_props.duration_100ns > 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_trimmer_error_paths_and_staging_cleanup() {
    let dir = make_temp_dir("errors");

    // 1. Missing source file
    let missing_src = dir.join("does_not_exist.mp4");
    let st1 = dir.join("out1.job1.partial.mp4");
    let err1 = run_trim_pipeline(&TrimPipelineConfig::new(missing_src, st1.clone()), None).unwrap_err();
    assert!(matches!(err1, TrimmerError::SourceNotFound(_)));
    assert!(!st1.exists());

    // 2. Corrupt/invalid MP4 file
    let corrupt_src = dir.join("corrupt.mp4");
    fs::write(&corrupt_src, b"NOT_A_VALID_MP4_CONTAINER_BYTES").unwrap();
    let st2 = dir.join("out2.job2.partial.mp4");
    let err2 = run_trim_pipeline(&TrimPipelineConfig::new(corrupt_src, st2.clone()), None).unwrap_err();
    assert!(matches!(err2, TrimmerError::SourceOpenFailed(_)));
    assert!(!st2.exists());

    // 3. Audio-only MP4 (missing video stream)
    let audio_only_src = dir.join("audio_only.mp4");
    create_audio_only_mp4_fixture(&audio_only_src);
    let st3 = dir.join("out3.job3.partial.mp4");
    let err3 = run_trim_pipeline(&TrimPipelineConfig::new(audio_only_src, st3.clone()), None).unwrap_err();
    assert!(matches!(err3, TrimmerError::MissingVideoStream));
    assert!(!st3.exists());

    // 4. Cancellation removes staging file cleanly without open handle leak
    let valid_src = dir.join("valid_cancel.mp4");
    create_test_mp4_fixture(&valid_src, false, 15);
    let st4 = dir.join("out4.job4.partial.mp4");
    let cancel = AtomicBool::new(true);
    let err4 = run_trim_pipeline(&TrimPipelineConfig::new(valid_src.clone(), st4.clone()), Some(&cancel))
        .unwrap_err();
    assert!(matches!(err4, TrimmerError::Cancelled));
    assert!(!st4.exists());

    // 5. Invalid TrimRange rejected before writing staging
    let st5 = dir.join("out5.job5.partial.mp4");
    let mut cfg_bad_range = TrimPipelineConfig::new(valid_src.clone(), st5.clone());
    cfg_bad_range.trim_range = Some(TrimRange {
        start_100ns: 10_000_000,
        end_100ns: 99_000_000,
    });
    let err5 = run_trim_pipeline(&cfg_bad_range, None).unwrap_err();
    assert!(matches!(err5, TrimmerError::InvalidTrimRange(_)));
    assert!(!st5.exists());

    // 6. Empty 0-byte MP4 file rejected cleanly without staging artifact
    let empty_src = dir.join("empty.mp4");
    fs::write(&empty_src, b"").unwrap();
    let st6 = dir.join("out6.job6.partial.mp4");
    let err6 = run_trim_pipeline(&TrimPipelineConfig::new(empty_src, st6.clone()), None).unwrap_err();
    assert!(matches!(err6, TrimmerError::SourceOpenFailed(_)));
    assert!(!st6.exists());

    // 7. Existing staging file is never overwritten
    let st7 = dir.join("out7.job7.partial.mp4");
    fs::write(&st7, b"DO_NOT_OVERWRITE").unwrap();
    let err7 = run_trim_pipeline(&TrimPipelineConfig::new(valid_src, st7.clone()), None).unwrap_err();
    assert!(matches!(err7, TrimmerError::Io(_)));
    assert_eq!(fs::read(&st7).unwrap(), b"DO_NOT_OVERWRITE");

    // 8. Unsupported video input subtype on ExportEncoderOptions fails cleanly
    let st8 = dir.join("out8.job8.partial.mp4");
    let bad_opts = screenrec_encoder::ExportEncoderOptions {
        video_config: VideoEncoderConfig {
            width: 0,
            height: 0,
            in_width: None,
            in_height: None,
            fps: 30,
            bitrate: 1_000_000,
            hardware_transforms: false,
        },
        audio_config: None,
        input_video_subtype: MFVideoFormat_NV12,
        input_stride: None,
        frame_rate_num: 30,
        frame_rate_den: 1,
        dxgi_manager: None,
    };
    let err8 = Mp4VideoEncoder::create_for_export(&st8, bad_opts, None);
    assert!(err8.is_err());

    let _ = fs::remove_dir_all(&dir);
}

fn make_transform_record(
    stream_kind: &str,
    hardware_url: Option<&str>,
    d3d11_aware: Option<bool>,
) -> ActiveTransformRecord {
    ActiveTransformRecord {
        stream_index: 0,
        stream_kind: stream_kind.to_string(),
        transform_index: 0,
        category: "TEST_CATEGORY".to_string(),
        clsid: Some("TEST_CLSID".to_string()),
        friendly_name: None,
        hardware_url: hardware_url.map(|s| s.to_string()),
        hardware_mft_confirmed: hardware_url.is_some(),
        d3d11_aware,
        dxva_d3d9_aware: None,
        is_async: hardware_url.is_some(),
    }
}

#[test]
fn test_telemetry_classification_separates_hw_mft_dxva_dxgi_and_software_audit() {
    // 1. Hardware MFT present vs absent + DXGI-backed samples without DXVA confirmation
    let dec_unconfirmed = make_transform_record("Video", None, Some(true));
    let enc_hw_confirmed = make_transform_record("Video", Some("PCI\\VEN_8086"), Some(true));
    let t1 = classify_transform_telemetry(
        HardwarePreference::Auto,
        true,
        true,
        true,
        true,
        false, // no positive DXVA runtime confirmation
        false,
        None,
        "NV12".to_string(),
        vec![dec_unconfirmed],
        vec![enc_hw_confirmed],
        30, // DXGI-backed samples must NOT imply DXVA Confirmed
        0,
    );
    assert_eq!(t1.decoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(t1.encoder_hardware_mft, HardwareMftStatus::Confirmed);
    assert!(t1.source_reader_has_d3d_manager);
    assert_eq!(t1.dxva_config, DxvaConfigMode::EnabledRequested);
    assert_eq!(t1.dxva_activation, DxvaActivationStatus::Unknown);
    assert!(t1.samples_backed_by_dxgi_buffer);
    assert_eq!(t1.software_mode_audit, SoftwareModeAuditStatus::NotApplicable);

    // 2. Decoder with MFT_ENUM_HARDWARE_URL_Attribute present + positive DXVA confirmation
    let dec_hw_confirmed = make_transform_record("Video", Some("HW_DECODER_URL"), Some(true));
    let t2 = classify_transform_telemetry(
        HardwarePreference::Hardware,
        true,
        true,
        true,
        true,
        true,
        false,
        None,
        "NV12".to_string(),
        vec![dec_hw_confirmed],
        vec![],
        10,
        0,
    );
    assert_eq!(t2.decoder_hardware_mft, HardwareMftStatus::Confirmed);
    assert_eq!(t2.encoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(t2.dxva_activation, DxvaActivationStatus::Confirmed);

    // 3. DXVA unavailable in Software mode without a Source Reader D3D manager
    let dec_sw = make_transform_record("Video", None, Some(false));
    let enc_sw = make_transform_record("Video", None, Some(false));
    let t3 = classify_transform_telemetry(
        HardwarePreference::Software,
        false,
        false,
        false,
        false,
        false,
        false,
        None,
        "NV12".to_string(),
        vec![dec_sw],
        vec![enc_sw],
        0,
        20,
    );
    assert_eq!(t3.hardware_preference, HardwarePreference::Software);
    assert!(!t3.hardware_requested);
    assert!(!t3.source_reader_has_d3d_manager);
    assert_eq!(
        t3.dxva_config,
        DxvaConfigMode::UnavailableNoD3dManager
    );
    assert_eq!(t3.dxva_activation, DxvaActivationStatus::Unavailable);
    assert_eq!(
        t3.software_mode_audit,
        SoftwareModeAuditStatus::NoHardwareMftObserved
    );
    assert!(!t3.samples_backed_by_dxgi_buffer);

    // 4. Software preference where a hardware MFT was unexpectedly instantiated
    // (must flag HardwareMftObservedUnexpectedly and keep hardware_preference == Software)
    let enc_unexpected_hw = make_transform_record("Video", Some("UNEXPECTED_HW_URL"), Some(true));
    let t4 = classify_transform_telemetry(
        HardwarePreference::Software,
        false,
        false,
        false,
        false,
        false,
        false,
        None,
        "NV12".to_string(),
        vec![make_transform_record("Video", None, None)],
        vec![enc_unexpected_hw],
        0,
        20,
    );
    assert_eq!(t4.hardware_preference, HardwarePreference::Software);
    assert_eq!(t4.encoder_hardware_mft, HardwareMftStatus::Confirmed);
    assert_eq!(
        t4.software_mode_audit,
        SoftwareModeAuditStatus::HardwareMftObservedUnexpectedly
    );
}
