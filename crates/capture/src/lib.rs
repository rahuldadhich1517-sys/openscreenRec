pub mod d3d11;
pub mod target;
pub mod session;
pub mod screenshot;
pub mod webcam;
pub mod pip_compositor;
pub mod camera_coordinator;

pub use d3d11::D3D11Context;
pub use target::CaptureTarget;
pub use session::{CaptureEngine, CapturedFrame, CaptureMessage};
pub use screenshot::{capture_rect, capture_screenshot, CapturedImage, ScreenshotMode};
pub use webcam::{
    capture_webcam_snapshot, enumerate_webcams, query_qpc_100ns, WebcamCaptureSession,
    WebcamDeviceInfo, WebcamFormatInfo, WebcamFrame, WebcamReaderHandle, WebcamState, WebcamStats,
};
pub use camera_coordinator::{
    CameraCoordinatorState, CameraCoordinatorStatus, CameraOwner, CameraSessionCoordinator,
    PreviewMetrics, RecordingCameraAcquisition,
};
pub use pip_compositor::{
    FrameFreshnessStatus, OutputFrameLease, OutputTexturePool, PipCompositor, PipCompositorStats,
    DEFAULT_FRESHNESS_WINDOW_MS, DEFAULT_STALL_TIMEOUT_MS,
};
