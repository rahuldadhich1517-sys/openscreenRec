use screenrec_audio::*;
use std::f32::consts::PI;

#[test]
fn test_audio_format_calculations() {
    let fmt = AudioFormat::new(2, 48000, 32, true);
    assert_eq!(fmt.channels, 2);
    assert_eq!(fmt.sample_rate, 48000);
    assert_eq!(fmt.bits_per_sample, 32);
    assert_eq!(fmt.block_align, 8);
    assert_eq!(fmt.avg_bytes_per_sec, 48000 * 8);
    assert!(fmt.is_float);
    assert_eq!(fmt.format_tag_name(), "IEEE_FLOAT");

    assert_eq!(fmt.frames_to_bytes(100), 800);
    assert_eq!(fmt.bytes_to_frames(800), 100);
    assert_eq!(fmt.frames_to_100ns(48000), 10_000_000);
}

#[test]
fn test_audio_packet_flags() {
    let flags_silent = AudioPacketFlags::from_wasapi_flags(0x2);
    assert!(flags_silent.is_silent);
    assert!(!flags_silent.is_data_discontinuity);

    let flags_discontinuity = AudioPacketFlags::from_wasapi_flags(0x1);
    assert!(!flags_discontinuity.is_silent);
    assert!(flags_discontinuity.is_data_discontinuity);
}

#[test]
fn test_sample_decoding_and_format_conversion() {
    // 1. 16-bit signed integer PCM
    let fmt_i16 = AudioFormat::new(1, 48000, 16, false);
    // +16384 -> +0.5, -32768 -> -1.0, 0 -> 0.0
    let mut bytes_i16 = Vec::new();
    bytes_i16.extend_from_slice(&16384i16.to_le_bytes());
    bytes_i16.extend_from_slice(&(-32768i16).to_le_bytes());
    bytes_i16.extend_from_slice(&0i16.to_le_bytes());

    let mut decoded = Vec::new();
    decode_samples(&bytes_i16, &fmt_i16, &mut decoded);
    assert_eq!(decoded.len(), 3);
    assert!((decoded[0] - 0.5).abs() < 1e-4);
    assert!((decoded[1] - (-1.0)).abs() < 1e-4);
    assert!(decoded[2].abs() < 1e-4);

    // 2. 32-bit float IEEE
    let fmt_f32 = AudioFormat::new(1, 48000, 32, true);
    let mut bytes_f32 = Vec::new();
    bytes_f32.extend_from_slice(&0.75f32.to_le_bytes());
    bytes_f32.extend_from_slice(&(-0.25f32).to_le_bytes());

    let mut decoded_f32 = Vec::new();
    decode_samples(&bytes_f32, &fmt_f32, &mut decoded_f32);
    assert_eq!(decoded_f32.len(), 2);
    assert!((decoded_f32[0] - 0.75).abs() < 1e-6);
    assert!((decoded_f32[1] - (-0.25)).abs() < 1e-6);
}

#[test]
fn test_channel_normalization() {
    // 1. Mono to stereo duplication
    let mono_input = vec![0.1f32, -0.2, 0.5];
    let mut stereo_out = Vec::new();
    normalize_channels_to_stereo(&mono_input, 1, &mut stereo_out);
    assert_eq!(stereo_out.len(), 6);
    assert_eq!(stereo_out, vec![0.1, 0.1, -0.2, -0.2, 0.5, 0.5]);

    // 2. Stereo passthrough
    let stereo_in = vec![0.1, 0.2, 0.3, 0.4];
    let mut stereo_out2 = Vec::new();
    normalize_channels_to_stereo(&stereo_in, 2, &mut stereo_out2);
    assert_eq!(stereo_out2, stereo_in);

    // 3. 5.1 downmix to stereo
    // FrontLeft=1.0, FrontRight=1.0, others=0.0
    let surround_in = vec![1.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    let mut downmixed = Vec::new();
    normalize_channels_to_stereo(&surround_in, 6, &mut downmixed);
    assert_eq!(downmixed.len(), 2);
    // Left and right are balanced and normalized without clipping
    assert!(downmixed[0] > 0.0 && downmixed[0] <= 1.0);
    assert!((downmixed[0] - downmixed[1]).abs() < 1e-6);
}

#[test]
fn test_streaming_resampling_continuity() {
    // Test resampling a 440 Hz sine wave from 44.1 kHz to 48.0 kHz in streaming chunks
    let in_rate = 44100;
    let out_rate = 48000;
    let freq = 440.0;
    let total_in_frames = 44100; // 1 full second
    let chunk_size = 441; // 100 chunks of 10ms each

    let mut full_input_mono = Vec::with_capacity(total_in_frames);
    for n in 0..total_in_frames {
        let t = n as f32 / in_rate as f32;
        full_input_mono.push((2.0 * PI * freq * t).sin());
    }

    let mut resampler = StreamingSincResampler::new(in_rate, out_rate, 1);
    let mut resampled_output = Vec::new();

    // Feed in chunks to simulate WASAPI arrival
    for chunk in full_input_mono.chunks(chunk_size) {
        resampler.process(chunk, &mut resampled_output);
    }

    // Expected output frames for 1 second of 48 kHz is ~48,000 (allow slight filter latency margin)
    assert!(
        resampled_output.len() >= 47900 && resampled_output.len() <= 48100,
        "Resampled output length {} should be ~48000",
        resampled_output.len()
    );

    // Verify smoothness across boundary (no infinite slope, NaN or click)
    for i in 1..resampled_output.len() {
        let delta = (resampled_output[i] - resampled_output[i - 1]).abs();
        assert!(delta < 0.2, "Discontinuity detected at index {}: delta = {}", i, delta);
    }

    // Verify peak amplitude is preserved (~1.0)
    let peak = resampled_output.iter().cloned().fold(0.0f32, f32::max);
    assert!(peak > 0.95 && peak <= 1.05, "Peak amplitude {} should be close to 1.0", peak);
}

#[test]
fn test_soft_limiter_behavior() {
    let mut limiter = SoftLimiter::new(48000, -1.0);

    // 1. Normal signals below threshold pass through cleanly
    let mut normal_l = 0.5f32;
    let mut normal_r = -0.5f32;
    limiter.process_frame(&mut normal_l, &mut normal_r);
    assert!((normal_l - 0.5).abs() < 1e-4);
    assert!((normal_r - (-0.5)).abs() < 1e-4);

    // 2. Extreme overdriven signals (e.g. +6 dBFS = 2.0) are limited below 1.0
    let mut loud_l = 2.5f32;
    let mut loud_r = 3.0f32;
    limiter.process_frame(&mut loud_l, &mut loud_r);
    assert!(loud_l > 0.0 && loud_l <= 1.0, "Loud left {} must be clamped <= 1.0", loud_l);
    assert!(loud_r > 0.0 && loud_r <= 1.0, "Loud right {} must be clamped <= 1.0", loud_r);
}

#[test]
fn test_timeline_gap_handling() {
    let in_format = AudioFormat::new(2, 48000, 32, true);
    let start_qpc = 1_000_000_000i64; // arbitrary base QPC

    let mut pipeline = AudioStreamPipeline::new(
        AudioDeviceType::Microphone,
        in_format.clone(),
        start_qpc,
        false,
    );

    // Packet 1: arrives at start_qpc + 10ms (100,000 in 100ns units = 480 frames lead-in)
    let ts1 = AudioTimestamp {
        device_position: 0,
        qpc_100ns: start_qpc + 100_000,
        raw_qpc: 0,
        qpc_frequency: 10_000_000,
    };
    let data1 = vec![0u8; 480 * 8]; // 480 frames of silence
    let pkt1 = AudioPacket {
        data: data1,
        format: in_format.clone(),
        frame_count: 480,
        timestamp: ts1,
        flags: AudioPacketFlags::none(),
        device_type: AudioDeviceType::Microphone,
    };

    let chunk1 = pipeline.process_packet(&pkt1).expect("Chunk 1 produced");
    assert_eq!(chunk1.timeline_frame_start, 0);
    // Lead-in silence (480 frames) + packet frames (480 frames) = 960 frames
    assert_eq!(chunk1.frame_count, 960);
    assert_eq!(pipeline.stats().lead_in_silence_frames, 480);

    // Packet 2: arrives with an intentional 50ms gap (500,000 in 100ns units = 2400 frames gap)
    let ts2 = AudioTimestamp {
        device_position: 480,
        qpc_100ns: start_qpc + 100_000 + 100_000 + 500_000,
        raw_qpc: 0,
        qpc_frequency: 10_000_000,
    };
    let data2 = vec![0u8; 480 * 8];
    let pkt2 = AudioPacket {
        data: data2,
        format: in_format,
        frame_count: 480,
        timestamp: ts2,
        flags: AudioPacketFlags::from_wasapi_flags(0x1), // discontinuity
        device_type: AudioDeviceType::Microphone,
    };

    let chunk2 = pipeline.process_packet(&pkt2).expect("Chunk 2 produced");
    assert!(chunk2.is_discontinuity);
    assert!(pipeline.stats().gap_silence_frames > 0);
    println!("Gap silence frames inserted: {}", pipeline.stats().gap_silence_frames);
}

#[test]
fn test_wav_writer_and_audio_mixer_end_to_end() {
    let temp_dir = std::env::temp_dir();
    let wav_path = temp_dir.join("test_mixed_audio_e2e.wav");

    let (mic_tx, mic_rx) = crossbeam_channel::bounded(32);
    let (sys_tx, sys_rx) = crossbeam_channel::bounded(32);

    let mut raw_qpc: i64 = 0;
    let mut qpf: i64 = 0;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut raw_qpc);
        let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut qpf);
    }
    let start_qpc = ((raw_qpc as i128 * 10_000_000) / qpf as i128) as i64;
    let mut mixer = AudioMixer::start(mic_rx, sys_rx, start_qpc, 128);

    // Generate 1 second of mic audio (440 Hz) and 1 second of system audio (1000 Hz)
    let num_blocks = 50; // 50 * 960 = 48000 frames = 1.0s
    let frames_per_block = 960;

    for b in 0..num_blocks {
        let mut mic_samples = Vec::with_capacity(frames_per_block * 2);
        let mut sys_samples = Vec::with_capacity(frames_per_block * 2);

        for f in 0..frames_per_block {
            let total_frame = b * frames_per_block + f;
            let t = total_frame as f32 / 48000.0;
            let mic_val = (2.0 * PI * 440.0 * t).sin() * 0.4;
            let sys_val = (2.0 * PI * 1000.0 * t).sin() * 0.4;

            mic_samples.push(mic_val);
            mic_samples.push(mic_val);

            sys_samples.push(sys_val);
            sys_samples.push(sys_val);
        }

        let mic_chunk = NormalizedAudioChunk {
            samples: mic_samples,
            frame_count: frames_per_block,
            timeline_frame_start: (b * frames_per_block) as u64,
            timestamp_100ns: start_qpc + (b as i64 * 200_000),
            device_type: AudioDeviceType::Microphone,
            is_discontinuity: false,
        };

        let sys_chunk = NormalizedAudioChunk {
            samples: sys_samples,
            frame_count: frames_per_block,
            timeline_frame_start: (b * frames_per_block) as u64,
            timestamp_100ns: start_qpc + (b as i64 * 200_000),
            device_type: AudioDeviceType::SystemAudio,
            is_discontinuity: false,
        };

        let _ = mic_tx.send(mic_chunk);
        let _ = sys_tx.send(sys_chunk);
    }
    drop(mic_tx);
    drop(sys_tx);

    // Collect mixed chunks and write to WAV
    let mut wav_writer = WavWriter::create(&wav_path, 48000, 2, false).expect("WavWriter create");
    let out_rx = mixer.output_receiver().clone();
    let mut total_written_frames = 0usize;

    // Read until all 48000 frames arrive or 3s timeout
    let timeout = std::time::Instant::now() + std::time::Duration::from_millis(3000);
    while std::time::Instant::now() < timeout && total_written_frames < 48000 {
        if let Ok(chunk) = out_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            wav_writer.write_samples(&chunk.samples).expect("WAV write");
            total_written_frames += chunk.frame_count;
        }
    }

    let stats = mixer.stop();

    // Drain any remaining flushed chunks
    while let Ok(chunk) = out_rx.try_recv() {
        wav_writer.write_samples(&chunk.samples).expect("WAV write");
        total_written_frames += chunk.frame_count;
    }

    let data_bytes = wav_writer.finalize().expect("WAV finalize");

    println!("Mixer stats: {:?}", stats);
    println!("WAV written to {:?} ({} bytes, ~{} frames)", wav_path, data_bytes, total_written_frames);

    assert!(total_written_frames >= 47000, "Should have received ~48000 frames");
    assert!(stats.total_mixed_frames >= 47000);
    assert!(stats.peak_amplitude > 0.3 && stats.peak_amplitude <= 1.0);
    assert!(wav_path.exists());
    let _ = std::fs::remove_file(wav_path);
}

#[test]
fn test_device_enumeration() {
    let enumerator = match AudioDeviceEnumerator::new() {
        Ok(e) => e,
        Err(e) => {
            println!("Skipping audio device test (COM / audio service unavailable): {}", e);
            return;
        }
    };

    let mic_res = enumerator.enumerate_devices(AudioDeviceType::Microphone);
    assert!(mic_res.is_ok(), "Microphone enumeration must succeed");

    let sys_res = enumerator.enumerate_devices(AudioDeviceType::SystemAudio);
    assert!(sys_res.is_ok(), "System audio (render) enumeration must succeed");
}

#[test]
fn test_default_device_query() {
    let enumerator = match AudioDeviceEnumerator::new() {
        Ok(e) => e,
        Err(_) => return,
    };

    let _ = enumerator.get_default_device(AudioDeviceType::SystemAudio);
    let _ = enumerator.get_default_device(AudioDeviceType::Microphone);
}

#[test]
fn test_audio_capture_lifecycle() {
    let config = AudioCaptureConfig {
        device_id: None,
        device_type: AudioDeviceType::SystemAudio,
        buffer_duration_ms: 100,
        channel_capacity: 64,
    };

    let session_res = AudioCaptureSession::start(config);
    let mut session = match session_res {
        Ok(s) => s,
        Err(e) => {
            println!("Audio capture start skipped or unavailable: {}", e);
            return;
        }
    };

    assert!(session.is_running());
    std::thread::sleep(std::time::Duration::from_millis(200));
    let stats = session.stop();
    assert!(!session.is_running());
    assert!(stats.duration_ms >= 150);
}

#[test]
fn test_duplicate_device_name_disambiguation() {
    let mut devices = vec![
        AudioDevice {
            id: "{guid-1}".to_string(),
            name: "USB Audio Device".to_string(),
            device_type: AudioDeviceType::Microphone,
            is_default: true,
            state: AudioDeviceState::Active,
            mix_format: None,
        },
        AudioDevice {
            id: "{guid-2}".to_string(),
            name: "USB Audio Device".to_string(),
            device_type: AudioDeviceType::Microphone,
            is_default: false,
            state: AudioDeviceState::Active,
            mix_format: None,
        },
        AudioDevice {
            id: "{guid-3}".to_string(),
            name: "Realtek High Definition Audio".to_string(),
            device_type: AudioDeviceType::Microphone,
            is_default: false,
            state: AudioDeviceState::Active,
            mix_format: None,
        },
    ];

    disambiguate_device_names(&mut devices);

    assert_eq!(devices[0].name, "USB Audio Device (1)");
    assert_eq!(devices[1].name, "USB Audio Device (2)");
    assert_eq!(devices[2].name, "Realtek High Definition Audio");
}

#[test]
fn test_mixer_dynamic_controls_and_muting() {
    let controls = MixerControls::new();
    assert_eq!(controls.get_mic_gain(), 1.0);
    assert_eq!(controls.get_sys_gain(), 1.0);
    assert!(!controls.is_mic_muted());
    assert!(!controls.is_sys_muted());

    // Test gain updates and clamping
    controls.set_mic_gain(1.75);
    assert!((controls.get_mic_gain() - 1.75).abs() < 1e-6);

    controls.set_mic_gain(10.0); // clamped to 4.0
    assert!((controls.get_mic_gain() - 4.0).abs() < 1e-6);

    // Test mute toggles
    controls.set_mic_muted(true);
    assert!(controls.is_mic_muted());
    controls.set_mic_muted(false);
    assert!(!controls.is_mic_muted());

    controls.set_sys_muted(true);
    assert!(controls.is_sys_muted());
}

#[test]
fn test_mixer_synthetic_silence_on_stream_disconnection() {
    let (mic_tx, mic_rx) = crossbeam_channel::bounded(16);
    let (sys_tx, sys_rx) = crossbeam_channel::bounded(16);

    // Initial base QPC 100ns timestamp
    let mut raw_qpc: i64 = 0;
    let mut qpf: i64 = 0;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut raw_qpc);
        let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut qpf);
    }
    let start_qpc_100ns = ((raw_qpc as i128 * 10_000_000) / qpf as i128) as i64;
    let mut mixer = AudioMixer::start(mic_rx, sys_rx, start_qpc_100ns, 64);

    // Drop senders to simulate abrupt disconnection of both audio devices
    drop(mic_tx);
    drop(sys_tx);

    // Wait 100ms: the mixer should synthesize silence chunks matching QPC time
    std::thread::sleep(std::time::Duration::from_millis(100));

    let stats = mixer.stop();
    // Mixer must continue advancing and synthesize frames despite no incoming packets
    assert!(stats.total_mixed_frames > 0, "Mixer must synthesize silence when input feeds stall");
}
