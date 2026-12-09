use screenrec_capture::{
    D3D11Context, FrameFreshnessStatus, OutputTexturePool, PipCompositor, WebcamFrame,
};
use screenrec_core::config::{WebcamConfig, WebcamPosition, WebcamShape, WebcamSize};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Helper to create a D3D11 default texture filled with a solid BGRA color
fn create_test_texture(
    d3d11: &D3D11Context,
    width: u32,
    height: u32,
    bgra_color: [u8; 4],
) -> ID3D11Texture2D {
    let row_bytes = width * 4;
    let total_bytes = (row_bytes * height) as usize;
    let mut pixels = Vec::with_capacity(total_bytes);
    for _ in 0..(width * height) {
        pixels.extend_from_slice(&bgra_color);
    }

    let subresource = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr() as *const _,
        SysMemPitch: row_bytes,
        SysMemSlicePitch: 0,
    };

    let tex_desc = D3D11_TEXTURE2D_DESC {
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

    let mut texture = None;
    unsafe {
        d3d11
            .device
            .CreateTexture2D(&tex_desc, Some(&subresource), Some(&mut texture))
            .expect("Failed to create test texture");
    }
    texture.unwrap()
}

/// Helper to create a synthetic WebcamFrame
fn create_synthetic_webcam_frame(
    width: u32,
    height: u32,
    generator: impl Fn(u32, u32) -> [u8; 4],
) -> WebcamFrame {
    let row_pitch = width * 4;
    let mut data = Vec::with_capacity((row_pitch * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let px = generator(x, y);
            data.extend_from_slice(&px);
        }
    }

    WebcamFrame {
        width,
        height,
        row_pitch,
        data: Arc::from(data.as_slice()),
        imf_pts_100ns: 100_000,
        qpc_receipt_100ns: 105_000,
        sequence_number: 1,
    }
}

/// Helper to read back a specific pixel [B, G, R, A] from a D3D11 texture
fn read_pixel(d3d11: &D3D11Context, texture: &ID3D11Texture2D, x: u32, y: u32) -> [u8; 4] {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc); }

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: desc.Width,
        Height: desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging = None;
    unsafe {
        d3d11.device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).unwrap();
        let staging = staging.unwrap();

        d3d11.context.CopyResource(&staging, texture);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        d3d11.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();

        let row_ptr = (mapped.pData as *const u8).add((y as usize) * (mapped.RowPitch as usize));
        let px_ptr = row_ptr.add((x as usize) * 4);
        let b = *px_ptr;
        let g = *px_ptr.add(1);
        let r = *px_ptr.add(2);
        let a = *px_ptr.add(3);

        d3d11.context.Unmap(&staging, 0);
        [b, g, r, a]
    }
}

#[test]
fn test_pip_compositor_circle_overlay_and_center_crop() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let (out_w, out_h) = (1280, 720);
    let mut compositor = PipCompositor::new(d3d11.clone(), out_w, out_h).unwrap();

    // Solid Blue desktop: [255, 0, 0, 255]
    let desktop = create_test_texture(&d3d11, out_w, out_h, [255, 0, 0, 255]);

    // 4:3 640x480 webcam where center square [x: 80..560] is pure Green, outer horizontal edges are Red.
    // Center-square cropping for Circle mode MUST sample only the center Green region and exclude Red bars!
    let cam_frame = create_synthetic_webcam_frame(640, 480, |x, _y| {
        if x < 80 || x >= 560 {
            [0, 0, 255, 255] // Outer Red strip (cropped out in circular mode)
        } else {
            [0, 255, 0, 255] // Center Green square
        }
    });

    let config = WebcamConfig {
        enabled: true,
        show_overlay: true,
        device_id: None,
        position: WebcamPosition::BottomRight,
        size: WebcamSize::Medium, // 24% of 720 = 173 px
        shape: WebcamShape::Circle,
        mirror: false,
    };

    let lease = compositor
        .composite_frame(&desktop, out_w, out_h, Some(&cam_frame), &config)
        .expect("Composite frame failed");

    // 1. Outside the overlay area: desktop must be pure Blue
    let px_outside = read_pixel(&d3d11, &lease, 200, 200);
    assert_eq!(px_outside, [255, 0, 0, 255], "Outside overlay must be untouched Blue desktop");

    // 2. Center and inner horizontal edges of Bottom-Right overlay circle:
    // Center is at (1176, 616). Inner left/right around x=1110 and x=1240 must still be pure Green (Red edges cropped out!)
    let px_center = read_pixel(&d3d11, &lease, 1176, 616);
    let px_inner_left = read_pixel(&d3d11, &lease, 1110, 616);
    let px_inner_right = read_pixel(&d3d11, &lease, 1240, 616);
    assert!(px_center[1] > 200, "Circle center must be Green: {:?}", px_center);
    assert!(px_inner_left[1] > 200 && px_inner_left[2] < 30, "Left outer Red strip must be center-cropped out: {:?}", px_inner_left);
    assert!(px_inner_right[1] > 200 && px_inner_right[2] < 30, "Right outer Red strip must be center-cropped out: {:?}", px_inner_right);

    // 3. Corner of the circle's bounding box must be untouched Blue desktop
    let px_corner = read_pixel(&d3d11, &lease, 1092, 532);
    assert_eq!(px_corner[0], 255, "Corner outside circle mask must reveal Blue desktop");
    assert!(px_corner[1] < 30, "Corner outside circle mask must not contain Green");
}

#[test]
fn test_pip_compositor_rounded_rect_corners_and_sizes() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let (out_w, out_h) = (1280, 720);
    let mut compositor = PipCompositor::new(d3d11.clone(), out_w, out_h).unwrap();

    let desktop = create_test_texture(&d3d11, out_w, out_h, [100, 100, 100, 255]); // Gray desktop
    let cam_frame = create_synthetic_webcam_frame(640, 360, |_x, _y| [0, 0, 255, 255]); // Red camera (16:9)

    // Test all 4 corners + Small, Medium, Large sizes
    let cases = [
        (WebcamPosition::TopLeft, WebcamSize::Small, 100, 80),
        (WebcamPosition::TopRight, WebcamSize::Medium, 1150, 90),
        (WebcamPosition::BottomLeft, WebcamSize::Large, 150, 600),
        (WebcamPosition::BottomRight, WebcamSize::Medium, 1150, 630),
    ];

    for (pos, size, sample_x, sample_y) in cases {
        let config = WebcamConfig {
            enabled: true,
            show_overlay: true,
            device_id: None,
            position: pos,
            size,
            shape: WebcamShape::RoundedRect,
            mirror: false,
        };

        let lease = compositor
            .composite_frame(&desktop, out_w, out_h, Some(&cam_frame), &config)
            .unwrap();

        let px = read_pixel(&d3d11, &lease, sample_x, sample_y);
        assert!(px[2] > 180, "Inside {:?}/{:?} overlay must be Red camera: {:?}", pos, size, px);
    }

    // Explicitly verify rounded-corner transparency cut-out on TopLeft Large (height = 230px, width = 409px, margin = 18px)
    // Exact bounding box corner is (18, 18). With corner radius 23px, pixel (19, 19) is outside the rounded shape -> untouched Gray desktop!
    let px_rounded_corner = read_pixel(&d3d11, &compositor.composite_frame(
        &desktop, out_w, out_h, Some(&cam_frame),
        &WebcamConfig { enabled: true, show_overlay: true, device_id: None, position: WebcamPosition::TopLeft, size: WebcamSize::Large, shape: WebcamShape::RoundedRect, mirror: false }
    ).unwrap(), 19, 19);
    assert_eq!(px_rounded_corner, [100, 100, 100, 255], "Rounded rect outer corner pixel must remain Gray desktop");
}

#[test]
fn test_pip_compositor_horizontal_mirroring() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let (out_w, out_h) = (1280, 720);
    let mut compositor = PipCompositor::new(d3d11.clone(), out_w, out_h).unwrap();

    let desktop = create_test_texture(&d3d11, out_w, out_h, [0, 0, 0, 255]); // Black desktop

    // Webcam has split color: Left half = Pure Red [0, 0, 255, 255], Right half = Pure Blue [255, 0, 0, 255]
    let cam_frame = create_synthetic_webcam_frame(640, 480, |x, _y| {
        if x < 320 {
            [0, 0, 255, 255] // Red
        } else {
            [255, 0, 0, 255] // Blue
        }
    });

    // 1. Without Mirror (mirror = false)
    let config_normal = WebcamConfig {
        enabled: true,
        show_overlay: true,
        device_id: None,
        position: WebcamPosition::BottomRight,
        size: WebcamSize::Medium,
        shape: WebcamShape::RoundedRect,
        mirror: false,
    };
    let lease_normal = compositor
        .composite_frame(&desktop, out_w, out_h, Some(&cam_frame), &config_normal)
        .unwrap();

    let px_left_normal = read_pixel(&d3d11, &lease_normal, 1070, 616);
    let px_right_normal = read_pixel(&d3d11, &lease_normal, 1220, 616);
    assert!(px_left_normal[2] > 200, "Left side must be Red without mirror: {:?}", px_left_normal);
    assert!(px_right_normal[0] > 200, "Right side must be Blue without mirror: {:?}", px_right_normal);

    // 2. With Mirror (mirror = true)
    let mut config_mirror = config_normal.clone();
    config_mirror.mirror = true;
    let mut cam_frame_seq2 = cam_frame.clone();
    cam_frame_seq2.sequence_number = 2;

    let lease_mirror = compositor
        .composite_frame(&desktop, out_w, out_h, Some(&cam_frame_seq2), &config_mirror)
        .unwrap();

    let px_left_mirror = read_pixel(&d3d11, &lease_mirror, 1070, 616);
    let px_right_mirror = read_pixel(&d3d11, &lease_mirror, 1220, 616);
    assert!(px_left_mirror[0] > 200, "Left side must be Blue with mirror: {:?}", px_left_mirror);
    assert!(px_right_mirror[2] > 200, "Right side must be Red with mirror: {:?}", px_right_mirror);
}

#[test]
fn test_pip_compositor_desktop_scaling_and_aspect_preservation() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let config = WebcamConfig::default();

    // 1. Matching resolution: 1600x900 -> 1600x900
    {
        let mut comp_900 = PipCompositor::new(d3d11.clone(), 1600, 900).unwrap();
        let src_900 = create_test_texture(&d3d11, 1600, 900, [40, 80, 120, 255]);
        let lease = comp_900.composite_frame(&src_900, 1600, 900, None, &config).unwrap();
        assert_eq!(read_pixel(&d3d11, &lease, 800, 450), [40, 80, 120, 255]);
    }

    // 2. Scaled resolution: 1600x900 -> 1280x720 and 1920x1080 -> 1280x720
    let mut comp_720 = PipCompositor::new(d3d11.clone(), 1280, 720).unwrap();

    let desktop_900 = create_test_texture(&d3d11, 1600, 900, [50, 150, 250, 255]);
    let lease_900 = comp_720.composite_frame(&desktop_900, 1600, 900, None, &config).unwrap();
    assert_eq!(read_pixel(&d3d11, &lease_900, 640, 360), [50, 150, 250, 255]);

    let desktop_1080 = create_test_texture(&d3d11, 1920, 1080, [10, 20, 30, 255]);
    let lease_1080 = comp_720.composite_frame(&desktop_1080, 1920, 1080, None, &config).unwrap();
    assert_eq!(read_pixel(&d3d11, &lease_1080, 640, 360), [10, 20, 30, 255]);

    // 3. Aspect-ratio preservation (4:3 source 1600x1200 -> 16:9 output 1280x720):
    // 4:3 width inside 1280x720 = 960 px wide, leaving 160px black pillarbox bars on left & right!
    let desktop_4_3 = create_test_texture(&d3d11, 1600, 1200, [200, 200, 200, 255]);
    let lease_4_3 = comp_720.composite_frame(&desktop_4_3, 1600, 1200, None, &config).unwrap();
    // Center must be gray desktop
    assert_eq!(read_pixel(&d3d11, &lease_4_3, 640, 360), [200, 200, 200, 255]);
    // Far left pillarbox bar (x = 20) must be black [0, 0, 0, 255], confirming NO horizontal stretching!
    assert_eq!(read_pixel(&d3d11, &lease_4_3, 20, 360), [0, 0, 0, 255]);
}

#[test]
fn test_pip_compositor_freshness_gating_and_dedup_uploads() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let (out_w, out_h) = (1280, 720);
    let mut compositor = PipCompositor::new(d3d11.clone(), out_w, out_h).unwrap();

    let desktop = create_test_texture(&d3d11, out_w, out_h, [255, 0, 0, 255]); // Blue
    let cam_frame = create_synthetic_webcam_frame(640, 480, |_x, _y| [0, 255, 0, 255]); // Green (qpc_receipt = 105_000)

    let config = WebcamConfig {
        enabled: true,
        show_overlay: true,
        device_id: None,
        position: WebcamPosition::BottomRight,
        size: WebcamSize::Medium,
        shape: WebcamShape::Circle,
        mirror: false,
    };

    // 1. Fresh frame (screen_qpc = 60ms later -> 600_000 + 105_000)
    let screen_qpc_fresh = 105_000 + 600_000;
    let lease_fresh = compositor
        .composite_frame_with_qpc(&desktop, out_w, out_h, Some(&cam_frame), &config, Some(screen_qpc_fresh), false)
        .unwrap();
    assert_eq!(compositor.stats().last_freshness_status, Some(FrameFreshnessStatus::Fresh));
    assert_eq!(compositor.stats().webcam_uploads, 1);
    assert!(read_pixel(&d3d11, &lease_fresh, 1176, 616)[1] > 200);
    drop(lease_fresh);

    // 2. Same sequence_number + HeldRecent (250ms later -> > 150ms, <= 500ms)
    // Must render held overlay AND skip redundant UpdateSubresource upload!
    let screen_qpc_held = 105_000 + 2_500_000;
    let lease_held = compositor
        .composite_frame_with_qpc(&desktop, out_w, out_h, Some(&cam_frame), &config, Some(screen_qpc_held), false)
        .unwrap();
    assert_eq!(compositor.stats().last_freshness_status, Some(FrameFreshnessStatus::HeldRecent));
    assert_eq!(compositor.stats().webcam_uploads, 1);
    assert_eq!(compositor.stats().webcam_upload_skips_unchanged, 1);
    assert!(read_pixel(&d3d11, &lease_held, 1176, 616)[1] > 200);
    drop(lease_held);

    // 3. Stale timeout (> 500ms later, e.g. 600ms)
    // Must hide overlay cleanly and return untouched Blue desktop!
    let screen_qpc_stale = 105_000 + 6_000_000;
    let lease_stale = compositor
        .composite_frame_with_qpc(&desktop, out_w, out_h, Some(&cam_frame), &config, Some(screen_qpc_stale), false)
        .unwrap();
    assert_eq!(compositor.stats().last_freshness_status, Some(FrameFreshnessStatus::StaleTimedOut));
    assert_eq!(compositor.stats().stale_timeout_skips, 1);
    assert_eq!(read_pixel(&d3d11, &lease_stale, 1176, 616), [255, 0, 0, 255]);
    drop(lease_stale);

    // 4. Temporarily unavailable camera (None) -> desktop unchanged
    let lease_unavail = compositor
        .composite_frame_with_qpc(&desktop, out_w, out_h, None, &config, Some(screen_qpc_fresh), false)
        .unwrap();
    assert_eq!(compositor.stats().last_freshness_status, Some(FrameFreshnessStatus::Unavailable));
    assert_eq!(read_pixel(&d3d11, &lease_unavail, 1176, 616), [255, 0, 0, 255]);
}

#[test]
fn test_output_texture_pool_exhaustion_and_cloned_lease_retention() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let mut pool = OutputTexturePool::new(&d3d11.device, 1280, 720, 4).unwrap();

    assert_eq!(pool.available_count(), 4);

    // Acquire all 4 slots and retain their leases
    let (lease1, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();
    let (lease2, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();
    let (lease3, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();
    let (lease4, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();

    // Simulate Media Foundation retaining lease1 via a cloned lease attachment on IMFSample
    let mf_sample_retained_clone = lease1.clone();
    // Dropping the primary lease1 MUST NOT release the slot while mf_sample_retained_clone lives!
    drop(lease1);
    assert_eq!(pool.available_count(), 0);

    let fail_res = pool.acquire(&d3d11.context, Duration::from_millis(15));
    assert!(fail_res.is_err(), "Slot must stay locked while downstream consumer clone lives");

    // Once Media Foundation drops its sample attachment, the slot becomes reusable
    drop(mf_sample_retained_clone);
    assert_eq!(pool.available_count(), 1);

    let (reacquired, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();
    assert_eq!(reacquired.pool_index, 0);

    drop(lease2);
    drop(lease3);
    drop(lease4);
    drop(reacquired);
    assert_eq!(pool.available_count(), 4);

    // Additional lifetime test: simulate Media Foundation retaining an IMFDXGIBuffer::SetUnknown
    // lease holder inside an IMFMediaBuffer AFTER OutputFrameLease and IMFSample are dropped!
    unsafe {
        use windows::core::Interface;
        use windows::Win32::Foundation::BOOL;
        use windows::Win32::Media::MediaFoundation::{
            IMFMediaBuffer, IMFSample, IMFDXGIBuffer, MFCreateDXGISurfaceBuffer, MFCreateSample,
            MFStartup, MFSTARTUP_FULL, MF_VERSION,
        };
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        let test_guid = windows::core::GUID::from_u128(0x7c8e2f10_5a31_4c92_9b4d_8e1a2b3c4d5e);

        let (lease_mf, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(10)).unwrap();
        let mf_lease = lease_mf.to_com_lease();
        let buffer: IMFMediaBuffer =
            MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &*lease_mf, 0, BOOL(0)).unwrap();
        let dxgi_buf: IMFDXGIBuffer = buffer.cast().unwrap();
        dxgi_buf.SetUnknown(&test_guid, &mf_lease).unwrap();
        let sample: IMFSample = MFCreateSample().unwrap();
        sample.AddBuffer(&buffer).unwrap();

        // Drop local Rust lease, local mf_lease wrapper, IMFDXGIBuffer wrapper, and outer IMFSample
        drop(lease_mf);
        drop(mf_lease);
        drop(dxgi_buf);
        drop(sample);

        // Pool MUST STILL consider slot 0 occupied because IMFMediaBuffer retains the SetUnknown COM lease!
        assert_eq!(pool.available_count(), 3, "Slot 0 must stay locked while IMFMediaBuffer retains SetUnknown lease");

        // Once Media Foundation / async MFT drops the IMFMediaBuffer, slot 0 returns to idle!
        drop(buffer);
        assert_eq!(pool.available_count(), 4, "Slot 0 must return to available when IMFMediaBuffer drops");
    }
}

#[test]
fn test_pip_compositor_gpu_performance_benchmarks() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let (out_w, out_h) = (1920, 1080);
    let mut compositor = PipCompositor::new(d3d11.clone(), out_w, out_h).unwrap();

    let desktop_1080 = create_test_texture(&d3d11, out_w, out_h, [128, 128, 128, 255]);
    let desktop_900 = create_test_texture(&d3d11, 1600, 900, [128, 128, 128, 255]);
    let mut cam_frame = create_synthetic_webcam_frame(640, 480, |_x, _y| [0, 255, 0, 255]);

    let config = WebcamConfig {
        enabled: true,
        show_overlay: true,
        device_id: None,
        position: WebcamPosition::BottomRight,
        size: WebcamSize::Medium,
        shape: WebcamShape::Circle,
        mirror: true,
    };

    // 1. Measure CPU-to-GPU upload latency
    let iters = 30;
    let upload_start = std::time::Instant::now();
    for i in 1..=iters {
        cam_frame.sequence_number = i;
        compositor.update_webcam_texture(&cam_frame).unwrap();
    }
    let avg_upload_ms = (upload_start.elapsed().as_secs_f64() * 1000.0) / iters as f64;

    // 2. Measure Same-Resolution Composition Latency with D3D11 GPU Timestamp Queries (1080p -> 1080p)
    let mut copy_gpu_sum = 0.0;
    let mut overlay_gpu_sum = 0.0;
    let comp_start = std::time::Instant::now();
    for i in 1..=iters {
        cam_frame.sequence_number = 100 + i;
        let lease = compositor
            .composite_frame_with_qpc(&desktop_1080, out_w, out_h, Some(&cam_frame), &config, None, true)
            .unwrap();
        copy_gpu_sum += compositor.stats().last_desktop_gpu_ms;
        overlay_gpu_sum += compositor.stats().last_overlay_gpu_ms;
        drop(lease);
    }
    let avg_comp_wall_ms = (comp_start.elapsed().as_secs_f64() * 1000.0) / iters as f64;

    // 3. Measure Scaling + Composition Latency (1600x900 -> 1080p Bilinear Scale + PiP)
    let mut scale_gpu_sum = 0.0;
    let scale_start = std::time::Instant::now();
    for i in 1..=iters {
        cam_frame.sequence_number = 200 + i;
        let lease = compositor
            .composite_frame_with_qpc(&desktop_900, 1600, 900, Some(&cam_frame), &config, None, true)
            .unwrap();
        scale_gpu_sum += compositor.stats().last_desktop_gpu_ms;
        drop(lease);
    }
    let avg_scale_wall_ms = (scale_start.elapsed().as_secs_f64() * 1000.0) / iters as f64;

    let vram_mb = compositor.stats().total_vram_bytes as f64 / (1024.0 * 1024.0);

    println!("\n  === PipCompositor D3D11 Measured Benchmarks ===");
    println!("  CPU-to-GPU Upload (640x480 RGB32):   Avg CPU: {:.3} ms / frame", avg_upload_ms);
    println!("  GPU Desktop Copy (1080p -> 1080p):   Avg GPU Query: {:.3} ms", copy_gpu_sum / iters as f64);
    println!("  GPU Desktop Scale (900p -> 1080p):   Avg GPU Query: {:.3} ms", scale_gpu_sum / iters as f64);
    println!("  GPU PiP Overlay Pass (Circle 1080p): Avg GPU Query: {:.3} ms", overlay_gpu_sum / iters as f64);
    println!("  Total End-to-End (1080p / Scaled):   {:.3} ms / {:.3} ms", avg_comp_wall_ms, avg_scale_wall_ms);
    println!("  Compositor GPU VRAM Footprint:       {:.2} MB", vram_mb);
    println!("  Output Pool Available Count:         {}/{}", compositor.output_pool.available_count(), screenrec_capture::pip_compositor::DEFAULT_OUTPUT_POOL_SIZE);
    println!("  Composition Failures:                {}", compositor.stats().composition_failures);

    assert_eq!(compositor.stats().composition_failures, 0);
    assert_eq!(compositor.output_pool.available_count(), screenrec_capture::pip_compositor::DEFAULT_OUTPUT_POOL_SIZE);
}

#[test]
fn test_output_texture_pool_slow_consumer_recovery_and_bounded_drops() {
    let d3d11 = Arc::new(D3D11Context::new().unwrap());
    let pool_cap = screenrec_capture::pip_compositor::DEFAULT_OUTPUT_POOL_SIZE;
    let mut pool = OutputTexturePool::new(&d3d11.device, 640, 360, pool_cap).unwrap();
    assert_eq!(pool.available_count(), pool_cap);

    // Fill all slots to simulate a slow async encoder consumer
    let mut held = Vec::with_capacity(pool_cap);
    for _ in 0..pool_cap {
        let (lease, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(5)).unwrap();
        held.push(lease);
    }
    assert_eq!(pool.available_count(), 0);

    // Next acquire must fail cleanly (controlled drop) without allocating unbounded memory
    let err = pool.acquire(&d3d11.context, Duration::from_millis(2));
    assert!(err.is_err());

    // Releasing one slot allows immediate recovery without stalling the remaining slots
    let released = held.remove(0);
    drop(released);
    assert_eq!(pool.available_count(), 1);
    let (reacquired, _, _) = pool.acquire(&d3d11.context, Duration::from_millis(5)).unwrap();
    held.push(reacquired);
    assert_eq!(pool.available_count(), 0);

    drop(held);
    assert_eq!(pool.available_count(), pool_cap);
}
