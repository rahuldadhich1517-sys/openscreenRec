use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use screenrec_core::{parse_mp4_metadata, TrimRange};
use screenrec_encoder::{
    audit_trimmed_mp4_via_mf, classify_transform_telemetry, compute_pcm_buffer_slice,
    extract_d3d_awareness, inspect_mp4_via_media_foundation, run_trim_pipeline,
    ticks_100ns_to_sample_index_ceil, ActiveTransformRecord, AudioBlockAccumulator,
    AudioEncoderConfig, DxvaActivationStatus, DxvaConfigMode, ExportEncoderOptions,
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
    assert_eq!(decoded_v, 15, "Half-open [0, 5_000_000) trim of 30fps source must decode 15 video frames");
    assert_eq!(decoded_v, res.video_frames_written);
    assert!(decoded_a > 0, "Re-encoded AAC stream must decode audio packets to EOF");

    let mf_audit = audit_trimmed_mp4_via_mf(&staging).unwrap();
    assert!(mf_audit.video_monotonic);
    assert_eq!(mf_audit.video_frame_count, 15);
    assert_eq!(mf_audit.video_pts_100ns.first().copied(), Some(0));
    let audio_audit = res.audio_audit.as_ref().expect("Expected audio audit");
    assert_eq!(audio_audit.source_pcm_frames_selected, 24_000);
    assert_eq!(audio_audit.aac_trailing_padding_frames, 576);
    assert_eq!(audio_audit.aac_packets_written, 24);
    assert!(!mf_audit.has_elst_box);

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
    dxva_d3d9_aware: Option<bool>,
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
        dxva_d3d9_aware,
        is_async: hardware_url.is_some(),
    }
}

#[test]
fn test_extract_d3d_awareness_separates_d3d11_and_legacy_d3d9() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _mf = MediaFoundationContext::init().unwrap();

        // 1. D3D11-aware true, D3D9-aware false
        let mut attrs_11_only: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_11_only, 2).unwrap();
        let attrs_11_only = attrs_11_only.unwrap();
        attrs_11_only.SetUINT32(&MF_SA_D3D11_AWARE, 1).unwrap();
        attrs_11_only.SetUINT32(&MF_SA_D3D_AWARE, 0).unwrap();
        assert_eq!(
            extract_d3d_awareness(&attrs_11_only),
            (Some(true), Some(false))
        );

        // 2. D3D11-aware false, D3D9-aware true
        let mut attrs_9_only: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_9_only, 2).unwrap();
        let attrs_9_only = attrs_9_only.unwrap();
        attrs_9_only.SetUINT32(&MF_SA_D3D11_AWARE, 0).unwrap();
        attrs_9_only.SetUINT32(&MF_SA_D3D_AWARE, 1).unwrap();
        assert_eq!(
            extract_d3d_awareness(&attrs_9_only),
            (Some(false), Some(true))
        );

        // 2b. MF_SA_D3D11_AWARE absent, MF_SA_D3D_AWARE true -> must NOT fall back to D3D9
        let mut attrs_9_no_fallback: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_9_no_fallback, 2).unwrap();
        let attrs_9_no_fallback = attrs_9_no_fallback.unwrap();
        attrs_9_no_fallback.SetUINT32(&MF_SA_D3D_AWARE, 1).unwrap();
        assert_eq!(
            extract_d3d_awareness(&attrs_9_no_fallback),
            (None, Some(true))
        );

        // 3. Both true
        let mut attrs_both_true: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_both_true, 2).unwrap();
        let attrs_both_true = attrs_both_true.unwrap();
        attrs_both_true.SetUINT32(&MF_SA_D3D11_AWARE, 1).unwrap();
        attrs_both_true.SetUINT32(&MF_SA_D3D_AWARE, 1).unwrap();
        assert_eq!(
            extract_d3d_awareness(&attrs_both_true),
            (Some(true), Some(true))
        );

        // 4. Both unavailable
        let mut attrs_none: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_none, 2).unwrap();
        let attrs_none = attrs_none.unwrap();
        assert_eq!(extract_d3d_awareness(&attrs_none), (None, None));
    }
}

#[test]
fn test_telemetry_classification_separates_hw_mft_dxva_dxgi_and_software_audit() {
    // 1. Hardware MFT present vs absent + D3D11/D3D9 awareness + DXGI-backed samples without DXVA confirmation
    let dec_unconfirmed = make_transform_record("Video", None, Some(true), Some(true));
    let enc_hw_confirmed =
        make_transform_record("Video", Some("PCI\\VEN_8086"), Some(true), Some(false));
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
        30, // DXGI-backed samples + D3D awareness must NOT imply DXVA Confirmed
        0,
    );
    assert_eq!(t1.decoder_hardware_mft, HardwareMftStatus::NotConfirmed);
    assert_eq!(t1.encoder_hardware_mft, HardwareMftStatus::Confirmed);
    assert_eq!(t1.decoder_transforms[0].d3d11_aware, Some(true));
    assert_eq!(t1.decoder_transforms[0].dxva_d3d9_aware, Some(true));
    assert_eq!(t1.encoder_transforms[0].d3d11_aware, Some(true));
    assert_eq!(t1.encoder_transforms[0].dxva_d3d9_aware, Some(false));
    assert!(t1.source_reader_has_d3d_manager);
    assert_eq!(t1.dxva_config, DxvaConfigMode::EnabledRequested);
    assert_eq!(t1.dxva_activation, DxvaActivationStatus::Unknown);
    assert!(t1.samples_backed_by_dxgi_buffer);
    assert_eq!(t1.software_mode_audit, SoftwareModeAuditStatus::NotApplicable);

    // 2. Decoder with MFT_ENUM_HARDWARE_URL_Attribute present + positive DXVA confirmation
    let dec_hw_confirmed =
        make_transform_record("Video", Some("HW_DECODER_URL"), Some(true), Some(false));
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
    let dec_sw = make_transform_record("Video", None, Some(false), Some(true));
    let enc_sw = make_transform_record("Video", None, Some(false), Some(false));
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
    assert_eq!(t3.decoder_transforms[0].d3d11_aware, Some(false));
    assert_eq!(t3.decoder_transforms[0].dxva_d3d9_aware, Some(true));
    assert_eq!(
        t3.software_mode_audit,
        SoftwareModeAuditStatus::NoHardwareMftObserved
    );
    assert!(!t3.samples_backed_by_dxgi_buffer);

    // 3b. No-manager configuration remains UnavailableNoD3dManager / Unavailable even if
    // dxva_enabled=true (since MF_SOURCE_READER_DISABLE_DXVA is ignored without a D3D manager)
    let t3_no_mgr_dxva_flag = classify_transform_telemetry(
        HardwarePreference::Auto,
        true,
        false,
        false,
        true,
        true,
        false,
        None,
        "NV12".to_string(),
        vec![make_transform_record("Video", None, None, None)],
        vec![],
        0,
        10,
    );
    assert!(!t3_no_mgr_dxva_flag.source_reader_has_d3d_manager);
    assert_eq!(
        t3_no_mgr_dxva_flag.dxva_config,
        DxvaConfigMode::UnavailableNoD3dManager
    );
    assert_eq!(
        t3_no_mgr_dxva_flag.dxva_activation,
        DxvaActivationStatus::Unavailable
    );

    // 3c. Bound D3D manager with DXVA explicitly disabled -> Disabled
    let t3_disabled = classify_transform_telemetry(
        HardwarePreference::Auto,
        true,
        true,
        true,
        false,
        false,
        false,
        None,
        "NV12".to_string(),
        vec![],
        vec![],
        0,
        10,
    );
    assert!(t3_disabled.source_reader_has_d3d_manager);
    assert_eq!(t3_disabled.dxva_config, DxvaConfigMode::Disabled);
    assert_eq!(t3_disabled.dxva_activation, DxvaActivationStatus::Disabled);

    // 4. Software preference where a hardware MFT was unexpectedly instantiated
    // (must flag HardwareMftObservedUnexpectedly and keep hardware_preference == Software)
    let enc_unexpected_hw =
        make_transform_record("Video", Some("UNEXPECTED_HW_URL"), Some(true), None);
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
        vec![make_transform_record("Video", None, None, None)],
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

// =============================================================================
// Phase 8 Step 4: Timestamp, Pre-Roll, VFR, B-Frame & AAC Boundary Audit Tests
// =============================================================================

fn run_ffmpeg_test_tool(args: &[&str]) {
    let out = Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .args(args)
        .output()
        .expect("dev/test-only ffmpeg must be available on PATH");
    assert!(
        out.status.success(),
        "ffmpeg failed ({:?}): {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_ffprobe_test_tool(args: &[&str]) -> String {
    let out = Command::new("ffprobe")
        .args(args)
        .output()
        .expect("dev/test-only ffprobe must be available on PATH");
    assert!(
        out.status.success(),
        "ffprobe failed ({:?}): {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn assert_ffmpeg_decodes_cleanly(mp4_path: &Path) {
    run_ffmpeg_test_tool(&["-i", mp4_path.to_str().unwrap(), "-f", "null", "-"]);
}

fn decode_pcm_frames_via_ffmpeg(mp4_path: &Path, work_dir: &Path, tag: &str) -> Vec<i16> {
    let raw_path = work_dir.join(format!("{}.s16le.pcm", tag));
    run_ffmpeg_test_tool(&[
        "-i",
        mp4_path.to_str().unwrap(),
        "-vn",
        "-f",
        "s16le",
        "-acodec",
        "pcm_s16le",
        "-ar",
        "48000",
        "-ac",
        "2",
        raw_path.to_str().unwrap(),
    ]);
    let bytes = fs::read(&raw_path).unwrap();
    bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// Extract decoded video frames as raw RGB24 via ffmpeg and return the (R, G, B) center pixel
/// of every decoded frame so visual color markers confirm exact frame boundaries.
fn decode_video_center_rgb_via_ffmpeg(
    mp4_path: &Path,
    width: u32,
    height: u32,
    work_dir: &Path,
    tag: &str,
) -> Vec<(u8, u8, u8)> {
    let raw_path = work_dir.join(format!("{}.rgb24.raw", tag));
    run_ffmpeg_test_tool(&[
        "-i",
        mp4_path.to_str().unwrap(),
        "-an",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        raw_path.to_str().unwrap(),
    ]);
    let bytes = fs::read(&raw_path).unwrap();
    let frame_bytes = (width as usize) * (height as usize) * 3;
    assert_eq!(bytes.len() % frame_bytes, 0);
    let cy = (height as usize) / 2;
    let cx = (width as usize) / 2;
    let pixel_off = (cy * (width as usize) + cx) * 3;
    bytes
        .chunks_exact(frame_bytes)
        .map(|f| (f[pixel_off], f[pixel_off + 1], f[pixel_off + 2]))
        .collect()
}

fn create_color_segmented_gop_mp4(
    path: &Path,
    work_dir: &Path,
    gop_frames: u32,
    b_frames: u32,
) {
    // 3.0s @ 30fps (90 frames):
    // 0.0..0.5s = Red, 0.5..1.5s = Green, 1.5..2.5s = Blue, 2.5..3.0s = White
    // Audio: 440Hz sine @ 48kHz stereo
    let filter = concat!(
        "[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0[v];",
        "[4:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[a]"
    );
    let _ = work_dir;
    let gop_str = gop_frames.to_string();
    let bf_str = b_frames.to_string();
    run_ffmpeg_test_tool(&[
        "-f", "lavfi", "-i", "color=c=red:s=320x240:r=30:d=0.5",
        "-f", "lavfi", "-i", "color=c=green:s=320x240:r=30:d=1.0",
        "-f", "lavfi", "-i", "color=c=blue:s=320x240:r=30:d=1.0",
        "-f", "lavfi", "-i", "color=c=white:s=320x240:r=30:d=0.5",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3.0",
        "-filter_complex", filter,
        "-map", "[v]", "-map", "[a]",
        "-c:v", "libx264", "-g", &gop_str, "-keyint_min", &gop_str, "-sc_threshold", "0",
        "-bf", &bf_str, "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        "-use_editlist", "0",
        path.to_str().unwrap(),
    ]);
}

#[test]
fn test_step4_non_keyframe_cut_and_preroll_mid_gop() {
    let dir = make_temp_dir("step4_preroll_gop");
    let src = dir.join("gop64_src.mp4");
    // GOP = 64 frames @ 30fps = 2.133s IDR interval (matches OpenScreenRec capture GOP)
    create_color_segmented_gop_mp4(&src, &dir, 64, 0);
    let src_bytes = fs::read(&src).unwrap();

    // 1. Cut [0.45s, 1.45s) strictly inside the first 2.133s GOP (no keyframe at 0.45s).
    // 0.45s lands inside frame 13 (0.433s..0.467s, Red), followed by Green (0.50s..1.45s).
    let out1 = dir.join("cut_mid_gop.job1.partial.mp4");
    let mut cfg1 = TrimPipelineConfig::new(src.clone(), out1.clone());
    cfg1.hardware_preference = HardwarePreference::Auto;
    cfg1.trim_range = Some(TrimRange {
        start_100ns: 4_500_000,
        end_100ns: 14_500_000,
    });
    let res1 = run_trim_pipeline(&cfg1, None).unwrap();
    assert!(res1.timeline_audit.preroll_frames_discarded >= 12);
    assert!(res1.timeline_audit.used_preroll_hold_frame);
    assert_eq!(res1.timeline_audit.output_video_start_100ns, 0);
    assert_eq!(res1.timeline_audit.output_video_duration_100ns, 10_000_000);
    assert!(res1.timeline_audit.vfr_cadence_preserved);

    let mf1 = audit_trimmed_mp4_via_mf(&out1).unwrap();
    assert!(mf1.video_monotonic);
    assert_eq!(mf1.video_pts_100ns.first().copied(), Some(0));
    assert_eq!(mf1.video_frame_count, res1.video_frames_written);
    // Expected frames: frame 13 (hold) + frames 14..=43 -> 31 frames
    assert_eq!(mf1.video_frame_count, 31);
    assert_ffmpeg_decodes_cleanly(&out1);

    let colors1 = decode_video_center_rgb_via_ffmpeg(&out1, 320, 240, &dir, "cut1");
    assert_eq!(colors1.len(), 31);
    // With -use_editlist 0, AAC priming shifts video by +21.33ms so frames 12..14 (Red) cover
    // [0.421s..0.521s), frame 12 is the Red pre-roll hold frame, and frames >=15 (index >= 3) are Green.
    assert!(colors1[0].0 > 200 && colors1[0].1 < 40, "First frame must be Red pre-roll hold, got {:?}", colors1[0]);
    assert!(colors1[3].1 > 100 && colors1[3].0 < 40, "First Green frame (~0.52s) must be Green, got {:?}", colors1[3]);
    assert!(
        colors1.iter().all(|&(_, _, b)| b < 60),
        "Blue segment (>=1.5s) must never appear in [0.45s, 1.45s) trim"
    );

    // 2. Cut [1.00s, 2.50s) starting mid-GOP before the 2.133s keyframe and crossing it.
    let out2 = dir.join("cut_cross_gop.job2.partial.mp4");
    let mut cfg2 = TrimPipelineConfig::new(src.clone(), out2.clone());
    cfg2.hardware_preference = HardwarePreference::Software;
    cfg2.trim_range = Some(TrimRange {
        start_100ns: 10_000_000,
        end_100ns: 25_000_000,
    });
    let res2 = run_trim_pipeline(&cfg2, None).unwrap();
    assert!(
        res2.timeline_audit.preroll_frames_discarded >= 29
            && res2.timeline_audit.preroll_frames_discarded <= 30,
        "Expected 29..30 discarded preroll frames, got {}",
        res2.timeline_audit.preroll_frames_discarded
    );
    assert_eq!(res2.timeline_audit.output_video_start_100ns, 0);
    assert!(
        (res2.timeline_audit.output_video_duration_100ns - 15_000_000).abs() <= 1,
        "Expected ~15_000_000, got {}",
        res2.timeline_audit.output_video_duration_100ns
    );

    let mf2 = audit_trimmed_mp4_via_mf(&out2).unwrap();
    assert!(mf2.video_monotonic);
    assert_eq!(mf2.video_frame_count, 46);
    assert_ffmpeg_decodes_cleanly(&out2);

    let colors2 = decode_video_center_rgb_via_ffmpeg(&out2, 320, 240, &dir, "cut2");
    assert!(colors2[0].1 > 100 && colors2[0].0 < 40, "1.00s start must be Green (Red pre-roll discarded)");
    assert!(colors2.last().unwrap().2 > 200 && colors2.last().unwrap().0 < 40, "End before 2.50s must be Blue (White excluded)");

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_bframes_ctts_non_keyframe_cut() {
    let dir = make_temp_dir("step4_bframes");
    let src = dir.join("bframes_src.mp4");
    create_color_segmented_gop_mp4(&src, &dir, 45, 2);
    let src_bytes = fs::read(&src).unwrap();

    // Verify source actually has B-frames and CTTS (pts != dts) via ffprobe
    let src_stream_json = run_ffprobe_test_tool(&[
        "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=has_b_frames", "-of", "default=noprint_wrappers=1",
        src.to_str().unwrap(),
    ]);
    assert!(
        src_stream_json.contains("has_b_frames=2"),
        "Expected B-frame source (got: {})",
        src_stream_json
    );
    let src_pkts = run_ffprobe_test_tool(&[
        "-v", "error", "-select_streams", "v:0", "-show_packets",
        "-show_entries", "packet=pts,dts", "-of", "compact",
        src.to_str().unwrap(),
    ]);
    assert!(
        src_pkts.lines().any(|line| {
            let pts = line.split("pts=").nth(1).and_then(|s| s.split('|').next());
            let dts = line.split("dts=").nth(1).and_then(|s| s.split('|').next());
            pts.is_some() && dts.is_some() && pts != dts
        }),
        "Expected CTTS offsets (pts != dts) in B-frame fixture"
    );

    // Non-keyframe cut [0.45s, 1.65s) across B-frames and GOP boundary at 1.50s
    let out = dir.join("bframes_trimmed.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), out.clone());
    cfg.hardware_preference = HardwarePreference::Auto;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 4_500_000,
        end_100ns: 16_500_000,
    });
    let res = run_trim_pipeline(&cfg, None).unwrap();
    assert!(res.timeline_audit.preroll_frames_discarded > 0);
    assert_eq!(res.timeline_audit.output_video_start_100ns, 0);
    assert_eq!(res.timeline_audit.output_video_duration_100ns, 12_000_000);

    let mf = audit_trimmed_mp4_via_mf(&out).unwrap();
    assert!(mf.video_monotonic, "Output PTS must be strictly monotonic on B-frame source");
    assert_eq!(mf.video_pts_100ns.first().copied(), Some(0));
    assert!(
        mf.video_frame_count == 36 || mf.video_frame_count == 37,
        "Expected 36 or 37 frames for [0.45s, 1.65s), got {}",
        mf.video_frame_count
    );
    assert_ffmpeg_decodes_cleanly(&out);

    let colors = decode_video_center_rgb_via_ffmpeg(&out, 320, 240, &dir, "bf_cut");
    assert_eq!(colors.len() as u64, mf.video_frame_count);
    assert!(colors[0].0 > 200 && colors[0].1 < 40, "0.45s pre-roll hold must be Red, got {:?}", colors[0]);
    assert!(colors[10].1 > 100 && colors[10].0 < 40, "Mid-trim must be Green, got {:?}", colors[10]);
    assert!(colors.last().unwrap().2 > 200 && colors.last().unwrap().0 < 40, "1.65s end must be Blue, got {:?}", colors.last());

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_vfr_cadence_preservation() {
    let dir = make_temp_dir("step4_vfr");
    let src = dir.join("vfr_source.mp4");
    let (device, tex) = create_test_d3d11_texture(320, 240);

    // Build genuine VFR source with deliberately varying frame intervals (no CFR conversion):
    // [20ms, 80ms, 30ms, 150ms, 40ms, 120ms, 50ms, 100ms, 30ms, 80ms] -> total 700ms (7_000_000 ticks)
    let src_pts_list = [
        0i64, 200_000, 1_000_000, 1_300_000, 2_800_000, 3_200_000, 4_400_000, 4_900_000,
        5_900_000, 6_200_000,
    ];
    let src_durs = [
        200_000i64, 800_000, 300_000, 1_500_000, 400_000, 1_200_000, 500_000, 1_000_000,
        300_000, 800_000,
    ];

    {
        let mut enc = Mp4VideoEncoder::create_for_export(
            &src,
            ExportEncoderOptions {
                video_config: VideoEncoderConfig {
                    width: 320,
                    height: 240,
                    in_width: None,
                    in_height: None,
                    fps: 60,
                    bitrate: 1_500_000,
                    hardware_transforms: false,
                },
                audio_config: None,
                input_video_subtype: MFVideoFormat_NV12,
                input_stride: None,
                frame_rate_num: 60,
                frame_rate_den: 1,
                dxgi_manager: None,
            },
            Some(&device),
        )
        .unwrap();

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let y_len = 320 * 240;
            let uv_len = 320 * 120;
            for (idx, (&pts, &dur)) in src_pts_list.iter().zip(src_durs.iter()).enumerate() {
                let buf = MFCreateMemoryBuffer((y_len + uv_len) as u32).unwrap();
                let mut ptr = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None).unwrap();
                std::ptr::write_bytes(ptr, 40 + (idx as u8) * 18, y_len);
                std::ptr::write_bytes(ptr.add(y_len), 128, uv_len);
                buf.Unlock().unwrap();
                buf.SetCurrentLength((y_len + uv_len) as u32).unwrap();
                let sample = MFCreateSample().unwrap();
                sample.AddBuffer(&buf).unwrap();
                sample.SetSampleTime(pts).unwrap();
                sample.SetSampleDuration(dur).unwrap();
                enc.write_video_sample(&sample, dur).unwrap();
            }
            let _ = &tex;
        }
        enc.finalize().unwrap();
    }

    let src_bytes = fs::read(&src).unwrap();
    let src_audit = audit_trimmed_mp4_via_mf(&src).unwrap();
    assert_eq!(src_audit.video_pts_100ns, src_pts_list);

    // Trim [50ms, 550ms) = [500_000, 5_500_000):
    // - Frame 0 [0, 200k) discarded (pre-roll)
    // - Frame 1 [200k, 1000k) held at out_pts = 0 (remaining 500k)
    // - Frame 2 [1000k, 1300k) -> out_pts = 500k
    // - Frame 3 [1300k, 2800k) -> out_pts = 800k
    // - Frame 4 [2800k, 3200k) -> out_pts = 2300k
    // - Frame 5 [3200k, 4400k) -> out_pts = 2700k
    // - Frame 6 [4400k, 4900k) -> out_pts = 3900k
    // - Frame 7 [4900k, 5900k) -> out_pts = 4400k (clamped end at 5500k)
    // - Frames 8..9 excluded (>= 5500k)
    let out = dir.join("vfr_trimmed.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), out.clone());
    cfg.hardware_preference = HardwarePreference::Auto;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 500_000,
        end_100ns: 5_500_000,
    });
    let res = run_trim_pipeline(&cfg, None).unwrap();
    assert!(res.timeline_audit.vfr_cadence_preserved);
    assert_eq!(res.timeline_audit.preroll_frames_discarded, 1);
    assert!(res.timeline_audit.used_preroll_hold_frame);
    assert_eq!(res.timeline_audit.output_video_duration_100ns, 5_000_000);
    assert_eq!(res.video_frames_written, 7);

    let out_audit = audit_trimmed_mp4_via_mf(&out).unwrap();
    let expected_out_pts = [0i64, 500_000, 800_000, 2_300_000, 2_700_000, 3_900_000, 4_400_000];
    assert_eq!(out_audit.video_pts_100ns.len(), expected_out_pts.len());
    for (got, exp) in out_audit.video_pts_100ns.iter().zip(expected_out_pts.iter()) {
        assert!(
            (got - exp).abs() <= 5_000,
            "VFR presentation timestamps must match rebased VFR intervals within MP4 mdhd timescale quantization (got {:?}, expected {:?})",
            out_audit.video_pts_100ns,
            expected_out_pts
        );
    }

    // Cross-verify VFR packet pts_time via ffprobe
    let ffprobe_pkts = run_ffprobe_test_tool(&[
        "-v", "error", "-select_streams", "v:0", "-show_packets",
        "-show_entries", "packet=pts_time", "-of", "default=noprint_wrappers=1:nokey=1",
        out.to_str().unwrap(),
    ]);
    let ff_times: Vec<f64> = ffprobe_pkts
        .lines()
        .filter_map(|l| l.trim().parse::<f64>().ok())
        .collect();
    assert_eq!(ff_times.len(), 7);
    let expected_secs = [0.0, 0.05, 0.08, 0.23, 0.27, 0.39, 0.44];
    for (got, exp) in ff_times.iter().zip(expected_secs.iter()) {
        assert!(
            (got - exp).abs() < 0.001,
            "Expected VFR pts_time {}, got {}",
            exp,
            got
        );
    }
    assert_ffmpeg_decodes_cleanly(&out);

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_nonzero_initial_pts_and_av_offsets() {
    let dir = make_temp_dir("step4_nonzero_pts");

    // Part A: Non-zero initial presentation timestamps (all streams shifted +1.5s)
    let src_shifted = dir.join("shifted_1_5s.mp4");
    run_ffmpeg_test_tool(&[
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=3.0",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3.0",
        "-output_ts_offset", "1.5",
        "-c:v", "libx264", "-bf", "0", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        src_shifted.to_str().unwrap(),
    ]);
    let src_shifted_bytes = fs::read(&src_shifted).unwrap();

    let out_shifted = dir.join("shifted_trimmed.job1.partial.mp4");
    let mut cfg_a = TrimPipelineConfig::new(src_shifted.clone(), out_shifted.clone());
    cfg_a.hardware_preference = HardwarePreference::Auto;
    cfg_a.trim_range = Some(TrimRange {
        start_100ns: 5_000_000,
        end_100ns: 20_000_000,
    });
    let res_a = run_trim_pipeline(&cfg_a, None).unwrap();
    assert!(
        res_a.timeline_audit.source_timeline_origin_100ns >= 14_700_000,
        "Origin must reflect non-zero initial timestamps (got {})",
        res_a.timeline_audit.source_timeline_origin_100ns
    );
    assert_eq!(
        res_a.timeline_audit.mapped_source_start_100ns,
        res_a.timeline_audit.source_timeline_origin_100ns + 5_000_000
    );
    assert_eq!(res_a.timeline_audit.output_video_start_100ns, 0);
    assert_eq!(res_a.timeline_audit.output_video_duration_100ns, 15_000_000);

    let mf_a = audit_trimmed_mp4_via_mf(&out_shifted).unwrap();
    assert!(mf_a.video_monotonic);
    assert_eq!(mf_a.video_pts_100ns.first().copied(), Some(0));
    assert!(
        (mf_a.video_total_duration_100ns - 15_000_000).abs() <= 400_000,
        "Decoded duration {} should match 1.5s",
        mf_a.video_total_duration_100ns
    );
    assert_ffmpeg_decodes_cleanly(&out_shifted);
    assert_eq!(fs::read(&src_shifted).unwrap(), src_shifted_bytes);

    // Part B: Video starts at 0.0s, Audio starts +0.400s later (-itsoffset 0.400)
    let src_av_offset = dir.join("av_diff_offset.mp4");
    run_ffmpeg_test_tool(&[
        "-f", "lavfi", "-i", "color=c=blue:s=320x240:r=30:d=2.0",
        "-itsoffset", "0.400",
        "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=1.6",
        "-map", "0:v", "-map", "1:a",
        "-c:v", "libx264", "-bf", "0", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        src_av_offset.to_str().unwrap(),
    ]);
    let src_av_bytes = fs::read(&src_av_offset).unwrap();

    let out_av = dir.join("av_diff_offset_trimmed.job2.partial.mp4");
    let mut cfg_b = TrimPipelineConfig::new(src_av_offset.clone(), out_av.clone());
    cfg_b.hardware_preference = HardwarePreference::Software;
    cfg_b.trim_range = Some(TrimRange {
        start_100ns: 0,
        end_100ns: 15_000_000,
    });
    let res_b = run_trim_pipeline(&cfg_b, None).unwrap();
    let v0 = res_b.timeline_audit.source_first_video_pts_100ns.unwrap();
    let a0 = res_b.timeline_audit.source_first_audio_pts_100ns.unwrap();
    assert!(
        a0 - v0 >= 3_500_000,
        "Audio start ({}) must be ~400ms after video start ({})",
        a0,
        v0
    );
    let audio_audit_b = res_b.audio_audit.as_ref().unwrap();
    assert!(
        audio_audit_b.leading_silence_frames_inserted >= 17_000,
        "Expected ~0.38..0.40s leading silence to preserve A/V offset, got {} frames",
        audio_audit_b.leading_silence_frames_inserted
    );

    // Decode exported audio with ffmpeg and verify 880Hz tone does NOT start at frame 0 (starts ~0.38s..0.40s)!
    let pcm_b = decode_pcm_frames_via_ffmpeg(&out_av, &dir, "av_offset");
    let first_loud_frame = pcm_b
        .chunks_exact(2)
        .position(|lr| lr[0].unsigned_abs() > 2000)
        .expect("Expected 880Hz tone in decoded output");
    assert!(
        first_loud_frame >= 17_000 && first_loud_frame <= 20_000,
        "Audio tone must remain offset near ~0.38..0.40s (frame {}), not reset to 0",
        first_loud_frame
    );
    assert_ffmpeg_decodes_cleanly(&out_av);
    assert_eq!(fs::read(&src_av_offset).unwrap(), src_av_bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_pcm_slicing_boundaries_and_aac_audit() {
    let dir = make_temp_dir("step4_aac_audit");
    let src = dir.join("aac_boundary_src.mp4");
    let (device, tex) = create_test_d3d11_texture(320, 240);

    // Create 1.5s deterministic source:
    // Audio: [0.0s .. 0.25s) silence, [0.25s .. 0.75s) 880Hz sine, [0.75s .. 1.50s) silence
    {
        let mut enc = Mp4VideoEncoder::create_with_audio(
            &src,
            VideoEncoderConfig {
                width: 320,
                height: 240,
                fps: 30,
                hardware_transforms: false,
                ..VideoEncoderConfig::default()
            },
            Some(AudioEncoderConfig::default()),
            Some(&device),
        )
        .unwrap();
        for i in 0..45i64 {
            enc.write_texture_frame(&tex, i * 333_333, i == 0).unwrap();
        }
        let total_frames = 72_000usize; // 1.500s @ 48 kHz
        let mut pcm = Vec::with_capacity(total_frames * 2);
        for f in 0..total_frames {
            let s = if (12_000..36_000).contains(&f) {
                let t = (f - 12_000) as f32 / 48_000.0;
                ((2.0 * std::f32::consts::PI * 880.0 * t).sin() * 0.5 * 32767.0).round() as i16
            } else {
                0
            };
            pcm.push(s);
            pcm.push(s);
        }
        enc.write_audio_i16_samples(&pcm).unwrap();
        enc.finalize().unwrap();
    }
    let src_bytes = fs::read(&src).unwrap();

    // Case 1: Exact PCM boundary & non-divisible-by-1024 length:
    // Trim [0.25s, 0.75s) = [2_500_000, 7_500_000) -> 24_000 valid PCM frames (23 * 1024 + 448; pad = 576)
    let out1 = dir.join("exact_24000.job1.partial.mp4");
    let mut cfg1 = TrimPipelineConfig::new(src.clone(), out1.clone());
    cfg1.hardware_preference = HardwarePreference::Auto;
    cfg1.trim_range = Some(TrimRange {
        start_100ns: 2_500_000,
        end_100ns: 7_500_000,
    });
    let res1 = run_trim_pipeline(&cfg1, None).unwrap();
    let aa1 = res1.audio_audit.as_ref().unwrap();
    assert_eq!(aa1.source_pcm_frames_selected, 24_000);
    assert_eq!(aa1.valid_pcm_frames_submitted, 24_000);
    assert_eq!(aa1.aac_trailing_padding_frames, 576);
    assert_eq!(aa1.aac_packets_written, 24);
    assert_eq!(aa1.selected_pcm_duration_100ns, 5_000_000);
    assert_eq!(aa1.aac_packetized_duration_100ns, 5_120_000);
    assert_eq!(aa1.aac_quantization_delta_100ns, 120_000);

    let mf1 = audit_trimmed_mp4_via_mf(&out1).unwrap();
    assert!(!mf1.has_elst_box);
    assert_eq!(mf1.audio_packet_count, 24);
    assert_eq!(mf1.audio_decoded_pcm_frames, 24_576);
    let av_delta = mf1.av_duration_delta_100ns.expect("Expected A/V duration delta");
    assert!(
        av_delta.abs() <= 350_000,
        "Decoded audio/video duration delta ({}) should stay within ~1 AAC packet + 1 video frame",
        av_delta
    );
    assert_ffmpeg_decodes_cleanly(&out1);

    let pcm1 = decode_pcm_frames_via_ffmpeg(&out1, &dir, "exact_24000");
    let first_loud = pcm1.chunks_exact(2).position(|lr| lr[0].unsigned_abs() > 2000).unwrap();
    let last_loud = pcm1.chunks_exact(2).rposition(|lr| lr[0].unsigned_abs() > 2000).unwrap();
    println!(
        "[Step4 AAC Audit 24000 frames] mf_decoded_frames={}, ffmpeg_decoded_frames={}, first_loud={}, last_loud={}, trailing_pad={}, elst={}",
        mf1.audio_decoded_pcm_frames,
        pcm1.len() / 2,
        first_loud,
        last_loud,
        aa1.aac_trailing_padding_frames,
        mf1.has_elst_box
    );
    // Windows AAC MFT has a ~459-sample initial MDCT priming attenuation when tone starts at frame 0,
    // and ends right around valid_pcm_frames_submitted (24_000) with trailing zero-padding after.
    assert!(first_loud < 1_024, "First loud sample ({}) should be within first AAC frame", first_loud);
    assert!(
        last_loud >= 23_800 && last_loud <= 24_100,
        "Last loud sample ({}) must end near 24_000 (excluding 576 trailing zero-pad)",
        last_loud
    );

    // Case 2: Sub-sample boundary between PCM sample instants (e.g. +105 ticks = half a 48kHz sample):
    // [2_500_105, 7_500_105) -> 24_000 samples (ceil(105*48k/10M) = 1, shifted by +1 sample)
    let out2 = dir.join("subsample_cut.job2.partial.mp4");
    let mut cfg2 = TrimPipelineConfig::new(src.clone(), out2.clone());
    cfg2.hardware_preference = HardwarePreference::Software;
    cfg2.trim_range = Some(TrimRange {
        start_100ns: 2_500_105,
        end_100ns: 7_500_105,
    });
    let res2 = run_trim_pipeline(&cfg2, None).unwrap();
    let aa2 = res2.audio_audit.as_ref().unwrap();
    assert_eq!(aa2.source_pcm_frames_selected, 24_000);
    assert_eq!(aa2.aac_trailing_padding_frames, 576);
    assert_ffmpeg_decodes_cleanly(&out2);

    // Verify integer ceiling helper directly on unaligned slice within a buffer
    assert_eq!(ticks_100ns_to_sample_index_ceil(105, 48_000).unwrap(), 1);
    assert_eq!(
        compute_pcm_buffer_slice(0, 1024, 48_000, 105, 1_000_105).unwrap(),
        Some((1, 1024))
    );

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_short_audio_below_one_aac_packet() {
    let dir = make_temp_dir("step4_short_aac");
    let src = dir.join("short_audio_src.mp4");
    let (device, tex) = create_test_d3d11_texture(320, 240);

    // 1.0s video (30 frames), but audio is exactly 10 AAC blocks = 10_240 frames (0.213333s).
    // Trimming [0.200s, 0.400s) captures exactly 10_240 - 9_600 = 640 PCM frames (< 1024)!
    {
        let mut enc = Mp4VideoEncoder::create_with_audio(
            &src,
            VideoEncoderConfig {
                width: 320,
                height: 240,
                fps: 30,
                hardware_transforms: false,
                ..VideoEncoderConfig::default()
            },
            Some(AudioEncoderConfig::default()),
            Some(&device),
        )
        .unwrap();
        for i in 0..30i64 {
            enc.write_texture_frame(&tex, i * 333_333, i == 0).unwrap();
        }
        let mut pcm = Vec::with_capacity(10_240 * 2);
        for f in 0..10_240usize {
            let t = f as f32 / 48_000.0;
            let s = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5 * 32767.0).round() as i16;
            pcm.push(s);
            pcm.push(s);
        }
        enc.write_audio_i16_samples(&pcm).unwrap();
        enc.finalize().unwrap();
    }
    let src_bytes = fs::read(&src).unwrap();

    // Direct AudioBlockAccumulator < 1024 check
    let mut accum = AudioBlockAccumulator::new(2, 48_000);
    accum.push_i16_samples(&vec![100i16; 500 * 2], |_, _, _| Ok(())).unwrap();
    let mut flushed = 0usize;
    accum.finalize(|bytes, pts, dur| {
        flushed += 1;
        assert_eq!(bytes.len(), 1024 * 4);
        assert_eq!(pts, 0);
        assert_eq!(dur, 213_333);
        Ok(())
    }).unwrap();
    assert_eq!(flushed, 1);
    assert_eq!(accum.valid_pcm_frames(), 500);
    assert_eq!(accum.padded_frames(), 524);

    // Full pipeline trim [0.200s, 0.400s) -> 640 source PCM frames (< 1024)
    let out = dir.join("short_audio_trimmed.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), out.clone());
    cfg.hardware_preference = HardwarePreference::Software;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 2_000_000,
        end_100ns: 4_000_000,
    });
    let res = run_trim_pipeline(&cfg, None).unwrap();
    let aa = res.audio_audit.as_ref().unwrap();
    assert!(
        aa.source_pcm_frames_selected > 0 && aa.source_pcm_frames_selected < 1024,
        "Expected < 1024 selected PCM frames, got {}",
        aa.source_pcm_frames_selected
    );
    assert_eq!(
        aa.valid_pcm_frames_submitted + aa.aac_trailing_padding_frames,
        1024
    );
    assert_eq!(aa.aac_packets_written, 1);
    let mf = audit_trimmed_mp4_via_mf(&out).unwrap();
    assert_eq!(mf.video_frame_count, 6);
    assert!(mf.video_monotonic);
    assert_eq!(mf.audio_packet_count, 1);
    assert_eq!(mf.audio_decoded_pcm_frames, 1024);
    assert_ffmpeg_decodes_cleanly(&out);
    let pcm_short = decode_pcm_frames_via_ffmpeg(&out, &dir, "short_639");
    let peak_short = pcm_short.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(
        peak_short > 2_000,
        "Single-block AAC output must contain audible decoded signal (peak={})",
        peak_short
    );
    println!(
        "[Step4 Short <1024 AAC] selected_pcm={}, pad={}, mft_emitted_packets={}, mf_decoded_pcm_frames={}, ffmpeg_decoded_frames={}, peak={}",
        aa.source_pcm_frames_selected,
        aa.aac_trailing_padding_frames,
        aa.aac_packets_written,
        mf.audio_decoded_pcm_frames,
        pcm_short.len() / 2,
        peak_short
    );

    // Exactly 1 AAC block (1024 valid frames, 0 padding) + >=100ms video where audio ends early.
    let src_1blk = dir.join("exact_1blk_src.mp4");
    {
        let mut enc = Mp4VideoEncoder::create_with_audio(
            &src_1blk,
            VideoEncoderConfig {
                width: 320,
                height: 240,
                fps: 30,
                hardware_transforms: false,
                ..VideoEncoderConfig::default()
            },
            Some(AudioEncoderConfig::default()),
            Some(&device),
        )
        .unwrap();
        let dur_100ns = 333_333i64;
        for idx in 0..30i64 {
            enc.write_texture_frame(&tex, idx * dur_100ns, idx == 0).unwrap();
        }
        let mut pcm = Vec::with_capacity(1024 * 2);
        for i in 0..1024usize {
            let phase = (i as f64 / 48_000.0) * 880.0 * std::f64::consts::TAU;
            let s = (phase.sin() * 16_000.0) as i16;
            pcm.push(s);
            pcm.push(s);
        }
        enc.write_audio_i16_samples(&pcm).unwrap();
        enc.finalize().unwrap();
    }
    let out_exact_1 = dir.join("exact_1024.job2.partial.mp4");
    let mut cfg_1 = TrimPipelineConfig::new(src_1blk.clone(), out_exact_1.clone());
    cfg_1.hardware_preference = HardwarePreference::Auto;
    cfg_1.trim_range = Some(TrimRange {
        start_100ns: 0,
        end_100ns: 3_000_000,
    });
    let res_1 = run_trim_pipeline(&cfg_1, None).unwrap();
    let aa_1 = res_1.audio_audit.as_ref().unwrap();
    assert_eq!(aa_1.source_pcm_frames_selected, 1024);
    assert_eq!(aa_1.aac_trailing_padding_frames, 0);
    assert_eq!(aa_1.aac_packets_written, 1);
    assert_eq!(res_1.decoded_audit.audio_packet_count, 1);
    assert_eq!(res_1.decoded_audit.audio_decoded_pcm_frames, 1024);
    assert_eq!(res_1.decoded_audit.video_frame_count, 9);
    assert_ffmpeg_decodes_cleanly(&out_exact_1);

    // Two AAC blocks (1500 valid frames + 548 pad = 2048 frames): [1500 frames from end = 1_820_800 ticks, 4_000_000)
    // Using 1_820_800 ticks -> ceil((1_820_800 - 1_706_666) * 48_000 / 10_000_000) = 548 -> 10_240 - 8740 = 1500 frames!
    let out_2blk = dir.join("two_blocks_1500.job3.partial.mp4");
    let mut cfg_2 = TrimPipelineConfig::new(src.clone(), out_2blk.clone());
    cfg_2.hardware_preference = HardwarePreference::Auto;
    cfg_2.trim_range = Some(TrimRange {
        start_100ns: 1_820_800,
        end_100ns: 4_000_000,
    });
    let res_2 = run_trim_pipeline(&cfg_2, None).unwrap();
    let aa_2 = res_2.audio_audit.as_ref().unwrap();
    assert_eq!(aa_2.source_pcm_frames_selected, 1500);
    assert_eq!(aa_2.aac_trailing_padding_frames, 548);
    assert_eq!(aa_2.aac_packets_written, 2);
    assert_eq!(res_2.decoded_audit.audio_packet_count, 2);
    assert_eq!(res_2.decoded_audit.audio_decoded_pcm_frames, 2048);
    assert_ffmpeg_decodes_cleanly(&out_2blk);

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_audio_discontinuity_preserves_av_sync() {
    let dir = make_temp_dir("step4_audio_gap");
    let src = dir.join("audio_gap_src.mp4");

    // 1.5s video; audio has 440Hz tone in [0..0.40s) and 880Hz tone in [0.70s..1.50s), with a
    // genuine 300ms timestamp discontinuity (packets in [0.40s..0.70s) dropped via aselect without asetpts).
    run_ffmpeg_test_tool(&[
        "-f", "lavfi", "-i", "color=c=blue:s=320x240:r=30:d=1.5",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1.5",
        "-af", "aselect='lt(t,0.40)+gte(t,0.70)'",
        "-c:v", "libx264", "-bf", "0", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        "-use_editlist", "0",
        src.to_str().unwrap(),
    ]);
    let src_bytes = fs::read(&src).unwrap();

    // Trim [0.20s, 1.20s) -> spans across the 0.40s..0.70s discontinuity!
    let out = dir.join("audio_gap_trimmed.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), out.clone());
    cfg.hardware_preference = HardwarePreference::Auto;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 2_000_000,
        end_100ns: 12_000_000,
    });
    let res = run_trim_pipeline(&cfg, None).unwrap();
    let aa = res.audio_audit.as_ref().unwrap();
    assert!(
        aa.discontinuities_handled >= 1,
        "Expected audio discontinuity detection (got {})",
        aa.discontinuities_handled
    );
    assert!(
        aa.gap_silence_frames_inserted >= 12_000,
        "Expected ~300ms (~14_400 frames) silence inserted for gap, got {}",
        aa.gap_silence_frames_inserted
    );
    assert_eq!(aa.valid_pcm_frames_submitted, 48_000);

    // Decode output audio and confirm silent gap around [0.20s..0.50s] of output (frames ~9600..24000)
    // and tone resuming after ~0.50s (sync preserved!).
    let pcm = decode_pcm_frames_via_ffmpeg(&out, &dir, "audio_gap");
    let gap_window_peak = pcm[11_000 * 2..22_000 * 2]
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0);
    let post_gap_peak = pcm[26_000 * 2..40_000 * 2]
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0);
    assert!(
        gap_window_peak < 1_000,
        "Inserted discontinuity silence window must be silent (peak={})",
        gap_window_peak
    );
    assert!(
        post_gap_peak > 4_000,
        "Post-gap audio must resume at synchronized position (peak={})",
        post_gap_peak
    );
    assert_ffmpeg_decodes_cleanly(&out);

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_end_between_frames_near_duration_and_min_100ms_trim() {
    let dir = make_temp_dir("step4_bounds_min100ms");
    let src = dir.join("bounds_src.mp4");
    create_test_mp4_fixture(&src, true, 60); // 2.0s @ 30fps
    let src_bytes = fs::read(&src).unwrap();

    // 1. Trim ending between video frames: [0, 0.510s) -> 16 frames (frame 15 clamped to 10ms)
    let out_between = dir.join("end_between.job1.partial.mp4");
    let mut cfg1 = TrimPipelineConfig::new(src.clone(), out_between.clone());
    cfg1.trim_range = Some(TrimRange {
        start_100ns: 0,
        end_100ns: 5_100_000,
    });
    let res1 = run_trim_pipeline(&cfg1, None).unwrap();
    assert_eq!(res1.video_frames_written, 16);
    assert_eq!(res1.timeline_audit.effective_video_source_end_100ns, 5_100_000);
    assert_eq!(res1.timeline_audit.output_video_duration_100ns, 5_100_000);
    let mf1 = audit_trimmed_mp4_via_mf(&out_between).unwrap();
    assert_eq!(mf1.video_frame_count, 16);
    assert_ffmpeg_decodes_cleanly(&out_between);

    // 2. Minimum valid 100ms trim: [0.500s, 0.600s) = 1_000_000 ticks
    let out_100ms = dir.join("min_100ms.job2.partial.mp4");
    let mut cfg2 = TrimPipelineConfig::new(src.clone(), out_100ms.clone());
    cfg2.trim_range = Some(TrimRange {
        start_100ns: 5_000_000,
        end_100ns: 6_000_000,
    });
    let res2 = run_trim_pipeline(&cfg2, None).unwrap();
    assert!(
        (res2.timeline_audit.output_video_duration_100ns - 1_000_000).abs() <= 1,
        "Expected ~100ms (1_000_000 ticks), got {}",
        res2.timeline_audit.output_video_duration_100ns
    );
    let aa2 = res2.audio_audit.as_ref().unwrap();
    assert_eq!(aa2.source_pcm_frames_selected, 4_800);
    assert_eq!(aa2.aac_trailing_padding_frames, 320); // 5 * 1024 - 4800
    assert_eq!(aa2.aac_packets_written, 5);
    let mf2 = audit_trimmed_mp4_via_mf(&out_100ms).unwrap();
    assert!(mf2.video_monotonic);
    assert_eq!(mf2.video_frame_count, 3);
    assert_ffmpeg_decodes_cleanly(&out_100ms);

    // 3. Start and end boundaries near source duration: last 150ms up to exact MF_PD_DURATION
    let props = inspect_mp4_via_media_foundation(&src).unwrap();
    let out_tail = dir.join("near_end.job3.partial.mp4");
    let mut cfg3 = TrimPipelineConfig::new(src.clone(), out_tail.clone());
    cfg3.trim_range = Some(TrimRange {
        start_100ns: props.duration_100ns - 1_500_000,
        end_100ns: props.duration_100ns,
    });
    let res3 = run_trim_pipeline(&cfg3, None).unwrap();
    assert!(res3.video_frames_written >= 4);
    assert!(
        res3.timeline_audit.output_video_duration_100ns > 1_000_000
            && res3.timeline_audit.output_video_duration_100ns <= 1_500_000,
        "Tail video duration ({}) must clamp cleanly when MF_PD_DURATION extends slightly past last video frame due to AAC block length",
        res3.timeline_audit.output_video_duration_100ns
    );
    let mf3 = audit_trimmed_mp4_via_mf(&out_tail).unwrap();
    assert!(mf3.video_monotonic);
    assert_ffmpeg_decodes_cleanly(&out_tail);

    // 4. Video-only source with non-zero TrimRange
    let src_vo = dir.join("vo_src.mp4");
    create_test_mp4_fixture(&src_vo, false, 45); // 1.5s
    let out_vo = dir.join("vo_trimmed.job4.partial.mp4");
    let mut cfg4 = TrimPipelineConfig::new(src_vo.clone(), out_vo.clone());
    cfg4.trim_range = Some(TrimRange {
        start_100ns: 2_000_000,
        end_100ns: 8_000_000,
    });
    let res4 = run_trim_pipeline(&cfg4, None).unwrap();
    assert!(res4.audio_audit.is_none());
    assert_eq!(res4.audio_blocks_written, 0);
    assert!(
        (res4.timeline_audit.output_video_duration_100ns - 6_000_000).abs() <= 1,
        "Expected ~600ms (6_000_000 ticks), got {}",
        res4.timeline_audit.output_video_duration_100ns
    );
    let mf4 = audit_trimmed_mp4_via_mf(&out_vo).unwrap();
    assert!(mf4.video_monotonic);
    assert_eq!(mf4.audio_packet_count, 0);
    assert_ffmpeg_decodes_cleanly(&out_vo);

    assert_eq!(fs::read(&src).unwrap(), src_bytes);
    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn test_step4_vfr_rgb32_fallback_rejected_and_cfr_rgb32_preserved() {
    let dir = make_temp_dir("step4_vfr_rgb32_fallback");
    let (device, _tex) = create_test_d3d11_texture(320, 240);

    // 1. VFR source with forced NV12 negotiation failure (RGB32 fallback) -> must reject explicitly
    // instead of silently converting VFR to CFR, and clean up staging without touching source.
    let vfr_src = dir.join("vfr_forced_rgb32.mp4");
    let vfr_pts = [0i64, 200_000, 1_000_000, 1_300_000, 2_800_000, 3_200_000];
    let vfr_durs = [200_000i64, 800_000, 300_000, 1_500_000, 400_000, 800_000];
    {
        let mut enc = Mp4VideoEncoder::create_for_export(
            &vfr_src,
            ExportEncoderOptions {
                video_config: VideoEncoderConfig {
                    width: 320,
                    height: 240,
                    in_width: None,
                    in_height: None,
                    fps: 60,
                    bitrate: 1_000_000,
                    hardware_transforms: false,
                },
                audio_config: None,
                input_video_subtype: MFVideoFormat_NV12,
                input_stride: None,
                frame_rate_num: 60,
                frame_rate_den: 1,
                dxgi_manager: None,
            },
            Some(&device),
        )
        .unwrap();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let buf_len = (320 * 240 * 3 / 2) as u32;
            for (&pts, &dur) in vfr_pts.iter().zip(vfr_durs.iter()) {
                let buf = MFCreateMemoryBuffer(buf_len).unwrap();
                buf.SetCurrentLength(buf_len).unwrap();
                let s = MFCreateSample().unwrap();
                s.AddBuffer(&buf).unwrap();
                s.SetSampleTime(pts).unwrap();
                s.SetSampleDuration(dur).unwrap();
                enc.write_video_sample(&s, dur).unwrap();
            }
        }
        enc.finalize().unwrap();
    }
    let vfr_bytes = fs::read(&vfr_src).unwrap();
    let vfr_out = dir.join("vfr_rgb32_fail.job1.partial.mp4");
    let mut cfg_vfr = TrimPipelineConfig::new(vfr_src.clone(), vfr_out.clone());
    cfg_vfr.hardware_preference = HardwarePreference::Software;
    cfg_vfr.simulate_nv12_negotiation_failure = true;
    cfg_vfr.trim_range = Some(TrimRange {
        start_100ns: 500_000,
        end_100ns: 3_500_000,
    });
    let err = run_trim_pipeline(&cfg_vfr, None).unwrap_err();
    assert!(
        matches!(err, TrimmerError::UnsupportedMediaType(_)),
        "Expected UnsupportedMediaType when VFR hits RGB32 fallback, got {:?}",
        err
    );
    assert!(!vfr_out.exists(), "Staging file must be cleaned up on VFR fallback error");
    assert_eq!(fs::read(&vfr_src).unwrap(), vfr_bytes);

    // 2. Normal CFR source with forced RGB32 fallback -> continues to work and reports
    // vfr_cadence_preserved = false accurately.
    let cfr_src = dir.join("cfr_rgb32_ok.mp4");
    create_test_mp4_fixture(&cfr_src, true, 30);
    let cfr_bytes = fs::read(&cfr_src).unwrap();
    let cfr_out = dir.join("cfr_rgb32_ok.job2.partial.mp4");
    let mut cfg_cfr = TrimPipelineConfig::new(cfr_src.clone(), cfr_out.clone());
    cfg_cfr.hardware_preference = HardwarePreference::Software;
    cfg_cfr.simulate_nv12_negotiation_failure = true;
    cfg_cfr.trim_range = Some(TrimRange {
        start_100ns: 0,
        end_100ns: 5_000_000,
    });
    let res_cfr = run_trim_pipeline(&cfg_cfr, None).expect("CFR RGB32 fallback should succeed");
    assert_eq!(res_cfr.telemetry.negotiated_video_subtype, "RGB32");
    assert!(!res_cfr.timeline_audit.source_is_vfr);
    assert!(!res_cfr.timeline_audit.vfr_cadence_preserved);
    assert!(res_cfr.decoded_audit.video_frame_count > 0);
    assert!(res_cfr.decoded_audit.audio_decoded_pcm_frames > 0);
    assert_ffmpeg_decodes_cleanly(&cfr_out);
    assert_eq!(fs::read(&cfr_src).unwrap(), cfr_bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_nontrivial_elst_rejected_cleanly() {
    let dir = make_temp_dir("step4_elst_policy");
    let src = dir.join("nontrivial_elst.mp4");

    // Generate MP4 with nontrivial edit list (ffmpeg -bf 2 without -use_editlist 0 writes
    // elst entries with media_time > 0 that IMFSourceReader ignores on decode).
    run_ffmpeg_test_tool(&[
        "-f", "lavfi", "-i", "color=c=red:s=320x240:r=30:d=1.5",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1.5",
        "-c:v", "libx264", "-bf", "2", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        src.to_str().unwrap(),
    ]);
    let src_bytes = fs::read(&src).unwrap();

    let staging = dir.join("nontrivial_elst_out.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), staging.clone());
    cfg.trim_range = Some(TrimRange {
        start_100ns: 2_000_000,
        end_100ns: 10_000_000,
    });
    let err = run_trim_pipeline(&cfg, None).unwrap_err();
    assert!(
        matches!(err, TrimmerError::UnsupportedMediaType(_)),
        "Expected UnsupportedMediaType for nontrivial elst media_time > 0, got {:?}",
        err
    );
    assert!(!staging.exists(), "Staging file must not remain after elst rejection");
    assert_eq!(fs::read(&src).unwrap(), src_bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_step4_av_content_marker_synchronization() {
    let dir = make_temp_dir("step4_av_sync_markers");
    let src = dir.join("av_sync_markers.mp4");
    let (device, _tex) = create_test_d3d11_texture(320, 240);

    // Construct a 2.0s deterministic A/V fixture without edit lists:
    // - Video (30fps NV12): frames 0..15 (0.00..0.50s) luma Y=40 (dark), frames 15..38 (0.50..1.27s) luma Y=210 (bright),
    //   frames 38..60 (1.27..2.00s) luma Y=40 (dark).
    // - Audio (48kHz stereo): samples 0..24_000 (0.00..0.50s) silence, samples 24_000..60_000 (0.50..1.25s) 880Hz sine,
    //   samples 60_000..96_000 (1.25..2.00s) silence.
    {
        let mut enc = Mp4VideoEncoder::create_for_export(
            &src,
            ExportEncoderOptions {
                video_config: VideoEncoderConfig {
                    width: 320,
                    height: 240,
                    in_width: None,
                    in_height: None,
                    fps: 30,
                    bitrate: 1_500_000,
                    hardware_transforms: false,
                },
                audio_config: Some(AudioEncoderConfig::default()),
                input_video_subtype: MFVideoFormat_NV12,
                input_stride: None,
                frame_rate_num: 30,
                frame_rate_den: 1,
                dxgi_manager: None,
            },
            Some(&device),
        )
        .unwrap();

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let y_len = 320 * 240;
            let uv_len = 320 * 120;
            for f in 0..60i64 {
                let pts = ((f as i128 * 10_000_000) / 30) as i64;
                let next_pts = (((f + 1) as i128 * 10_000_000) / 30) as i64;
                let dur = next_pts - pts;
                let buf = MFCreateMemoryBuffer((y_len + uv_len) as u32).unwrap();
                let mut ptr = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None).unwrap();
                let y_val = if (15..38).contains(&f) { 210u8 } else { 40u8 };
                std::ptr::write_bytes(ptr, y_val, y_len);
                std::ptr::write_bytes(ptr.add(y_len), 128u8, uv_len);
                buf.Unlock().unwrap();
                buf.SetCurrentLength((y_len + uv_len) as u32).unwrap();
                let s = MFCreateSample().unwrap();
                s.AddBuffer(&buf).unwrap();
                s.SetSampleTime(pts).unwrap();
                s.SetSampleDuration(dur).unwrap();
                enc.write_video_sample(&s, dur).unwrap();
            }
        }

        let mut pcm = Vec::with_capacity(96_000 * 2);
        for f in 0..96_000usize {
            let v = if (24_000..60_000).contains(&f) {
                let t = (f - 24_000) as f32 / 48_000.0;
                ((2.0 * std::f32::consts::PI * 880.0 * t).sin() * 0.5 * 32767.0).round() as i16
            } else {
                0
            };
            pcm.push(v);
            pcm.push(v);
        }
        enc.write_audio_i16_samples(&pcm).unwrap();
        enc.finalize().unwrap();
    }
    let src_bytes = fs::read(&src).unwrap();

    // Trim [0.250s, 1.500s) -> expected transition marker in output:
    // - Video bright onset at output t = 0.250s (2_500_000 ticks)
    // - Audio 880Hz tone onset at output sample 12_000 (0.250s = 2_500_000 ticks)
    // - Audio 880Hz tone offset at output sample 48_000 (1.000s = 10_000_000 ticks)
    let out = dir.join("av_sync_markers_trimmed.job1.partial.mp4");
    let mut cfg = TrimPipelineConfig::new(src.clone(), out.clone());
    cfg.hardware_preference = HardwarePreference::Auto;
    cfg.trim_range = Some(TrimRange {
        start_100ns: 2_500_000,
        end_100ns: 15_000_000,
    });
    let res = run_trim_pipeline(&cfg, None).unwrap();
    let aa = res.audio_audit.as_ref().unwrap();
    let mf = &res.decoded_audit;

    let rgbs = decode_video_center_rgb_via_ffmpeg(&out, 320, 240, &dir, "av_markers");
    let bright_idx = rgbs
        .iter()
        .position(|&(r, g, b)| r > 150 && g > 150 && b > 150)
        .expect("Expected bright video transition marker");
    let video_marker_100ns = mf.video_pts_100ns[bright_idx];

    let pcm = decode_pcm_frames_via_ffmpeg(&out, &dir, "av_markers");
    let first_loud = pcm
        .chunks_exact(2)
        .position(|lr| lr[0].unsigned_abs() > 2_000)
        .expect("Expected tone onset");
    let last_loud = pcm
        .chunks_exact(2)
        .rposition(|lr| lr[0].unsigned_abs() > 2_000)
        .expect("Expected tone offset");

    let audio_onset_100ns = ((first_loud as i128 * 10_000_000) / 48_000) as i64;
    let audio_offset_100ns = ((last_loud as i128 * 10_000_000) / 48_000) as i64;
    let aac_padding_dur_100ns = ((aa.aac_trailing_padding_frames as i128 * 10_000_000) / 48_000) as i64;
    let sync_error_100ns = (video_marker_100ns - audio_onset_100ns).abs();

    println!(
        "[Step4 A/V Sync Report] decoded_video_dur={}, decoded_audio_dur={}, aac_pad_dur={}, first_loud={} ({}), last_loud={} ({}), video_marker={}, audio_onset={}, sync_error_100ns={}",
        mf.video_total_duration_100ns,
        mf.audio_decoded_duration_100ns,
        aac_padding_dur_100ns,
        first_loud,
        audio_onset_100ns,
        last_loud,
        audio_offset_100ns,
        video_marker_100ns,
        audio_onset_100ns,
        sync_error_100ns
    );

    assert!(
        sync_error_100ns <= 350_000,
        "Measured A/V content-marker sync error ({} ticks) exceeds 35ms",
        sync_error_100ns
    );
    assert!(
        (audio_offset_100ns - 10_000_000).abs() <= 250_000,
        "Tone offset ({} ticks) must align with 1.000s marker",
        audio_offset_100ns
    );
    assert_ffmpeg_decodes_cleanly(&out);
    assert_eq!(fs::read(&src).unwrap(), src_bytes);

    let _ = fs::remove_dir_all(&dir);
}