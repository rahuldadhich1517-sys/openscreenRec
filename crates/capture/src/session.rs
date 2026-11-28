use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use crossbeam_channel::Sender;
use screenrec_core::error::{AppError, AppResult};
use screenrec_core::geometry::Rect;
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
};

use crate::d3d11::D3D11Context;
use crate::target::CaptureTarget;

pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub timestamp_100ns: i64,
    pub width: u32,
    pub height: u32,
}

unsafe impl Send for CapturedFrame {}
unsafe impl Sync for CapturedFrame {}

pub enum CaptureMessage {
    Frame(CapturedFrame),
    Stop,
    Cancel,
}

#[derive(Debug, Default)]
pub struct CaptureMetrics {
    pub wgc_delivered_frames: AtomicU64,
    pub producer_accepted_frames: AtomicU64,
    pub queue_rejected_frames: AtomicU64,
}

pub struct CaptureEngine {
    session: GraphicsCaptureSession,
    frame_pool: Direct3D11CaptureFramePool,
    _item: GraphicsCaptureItem,
    event_token: Arc<Mutex<Option<EventRegistrationToken>>>,
    frame_sender: Arc<Mutex<Option<Sender<CaptureMessage>>>>,
    is_running: Arc<AtomicBool>,
    pub metrics: Arc<CaptureMetrics>,
    pub width: u32,
    pub height: u32,
}

impl CaptureEngine {
    pub fn start(
        d3d11: Arc<D3D11Context>,
        target: CaptureTarget,
        crop: Option<Rect>,
        frame_sender: Sender<CaptureMessage>,
    ) -> AppResult<Self> {
        Self::start_with_cursor(d3d11, target, crop, frame_sender, true)
    }

    pub fn start_with_cursor(
        d3d11: Arc<D3D11Context>,
        target: CaptureTarget,
        crop: Option<Rect>,
        frame_sender: Sender<CaptureMessage>,
        capture_cursor: bool,
    ) -> AppResult<Self> {
        let item = target.create_capture_item()?;
        let item_size = item.Size()
            .map_err(|e| AppError::Display(format!("Failed to query item size: {:?}", e)))?;

        let source_width = item_size.Width as u32;
        let source_height = item_size.Height as u32;

        let (output_width, output_height, active_crop) = if let Some(mut r) = crop {
            // Clamp to source dimensions
            if r.x < 0 { r.x = 0; }
            if r.y < 0 { r.y = 0; }
            if r.x as u32 + r.width > source_width {
                r.width = source_width.saturating_sub(r.x as u32);
            }
            if r.y as u32 + r.height > source_height {
                r.height = source_height.saturating_sub(r.y as u32);
            }
            // Ensure even width and height for H.264 codec compatibility
            let w = (r.width & !1).max(2);
            let h = (r.height & !1).max(2);
            r.width = w;
            r.height = h;
            (w, h, Some(r))
        } else {
            let w = (source_width & !1).max(2);
            let h = (source_height & !1).max(2);
            (w, h, None)
        };

        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d11.winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            item_size,
        ).map_err(|e| AppError::Display(format!("Failed to create capture frame pool: {:?}", e)))?;

        screenrec_core::log_diagnostic(
            "Frame pool created.",
            &format!("Dimensions: {}x{}, Format: BGRA8", output_width, output_height),
        );

        let session = frame_pool.CreateCaptureSession(&item)
            .map_err(|e| AppError::Display(format!("Failed to create capture session: {:?}", e)))?;

        // Disable capture border where supported (Windows 10 2004+)
        let _ = session.SetIsBorderRequired(false);
        // Set mouse cursor in capture
        let _ = session.SetIsCursorCaptureEnabled(capture_cursor);

        let is_running = Arc::new(AtomicBool::new(true));
        let running_clone = is_running.clone();
        let d3d11_clone = d3d11.clone();
        let sender_holder = Arc::new(Mutex::new(Some(frame_sender)));
        let sender_clone = sender_holder.clone();
        let first_frame_flag = Arc::new(AtomicBool::new(false));
        let metrics = Arc::new(CaptureMetrics::default());
        let metrics_clone = metrics.clone();

        let bind_flags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;

        // Set up the FreeThreaded frame arrival callback
        let token = frame_pool.FrameArrived(&TypedEventHandler::new(move |pool: &Option<Direct3D11CaptureFramePool>, _args| {
            if !running_clone.load(Ordering::Relaxed) {
                return Ok(());
            }

            metrics_clone.wgc_delivered_frames.fetch_add(1, Ordering::Relaxed);

            if let Some(pool) = pool {
                if let Ok(frame) = pool.TryGetNextFrame() {
                    let timestamp_100ns = frame.SystemRelativeTime()
                        .map(|t| t.Duration)
                        .unwrap_or(0);

                    if let Ok(surface) = frame.Surface() {
                        if let Ok(src_texture) = d3d11_clone.surface_to_texture(&surface) {
                            // Allocate destination texture in GPU VRAM
                            if let Ok(dst_texture) = d3d11_clone.create_texture(output_width, output_height, bind_flags) {
                                if let Some(crop_rect) = active_crop {
                                    // 100% GPU VRAM-to-VRAM crop
                                    d3d11_clone.copy_region(&src_texture, &dst_texture, crop_rect);
                                } else {
                                    // Full copy VRAM-to-VRAM
                                    unsafe {
                                        d3d11_clone.context.CopyResource(&dst_texture, &src_texture);
                                    }
                                }

                                metrics_clone.producer_accepted_frames.fetch_add(1, Ordering::Relaxed);

                                if !first_frame_flag.swap(true, Ordering::SeqCst) {
                                    screenrec_core::log_diagnostic(
                                        "First frame received.",
                                        &format!("{}x{}, timestamp: {} (100ns)", output_width, output_height, timestamp_100ns),
                                    );
                                }

                                let captured = CapturedFrame {
                                    texture: dst_texture,
                                    timestamp_100ns,
                                    width: output_width,
                                    height: output_height,
                                };

                                if let Ok(guard) = sender_clone.lock() {
                                    if let Some(ref sender) = *guard {
                                        match sender.try_send(CaptureMessage::Frame(captured)) {
                                            Ok(()) => {},
                                            Err(crossbeam_channel::TrySendError::Full(_)) => {
                                                metrics_clone.queue_rejected_frames.fetch_add(1, Ordering::Relaxed);
                                            }
                                            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        })).map_err(|e| AppError::Display(format!("Failed to register FrameArrived handler: {:?}", e)))?;

        session.StartCapture()
            .map_err(|e| AppError::Display(format!("Failed to start capture: {:?}", e)))?;

        screenrec_core::log_diagnostic(
            "Capture session started.",
            &format!("Resolution: {}x{}", output_width, output_height),
        );

        Ok(Self {
            session,
            frame_pool,
            _item: item,
            event_token: Arc::new(Mutex::new(Some(token))),
            frame_sender: sender_holder,
            is_running,
            metrics,
            width: output_width,
            height: output_height,
        })
    }

    pub fn stop(&self) {
        self.is_running.store(false, Ordering::SeqCst);

        // Unregister FrameArrived event handler
        if let Ok(mut token_guard) = self.event_token.lock() {
            if let Some(token) = token_guard.take() {
                let _ = self.frame_pool.RemoveFrameArrived(token);
            }
        }

        // Close session and frame pool
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();

        // Drop the channel sender reference held in capture engine
        if let Ok(mut sender_guard) = self.frame_sender.lock() {
            sender_guard.take();
        }

        screenrec_core::log_diagnostic(
            "Capture session stopped.",
            "Session and frame pool closed, event unhooked, sender dropped",
        );
    }
}

impl Drop for CaptureEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
