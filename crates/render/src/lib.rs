//! GPU rendering of molecules. Knows nothing about the UI: it draws into its own texture, which the
//! caller shows however it likes.

mod camera;
mod scene;

pub use camera::OrbitCamera;
pub use scene::{
    Lighting, MAX_SAMPLE_COUNT, RenderOptions, SceneData, SurfaceVertex, SceneRenderer, TARGET_FORMAT,
    VibrationData,
};

/// Which graphics APIs to use on this platform. GL is the fallback for weak Android drivers.
pub fn preferred_backends() -> wgpu::Backends {
    if cfg!(target_arch = "wasm32") {
        wgpu::Backends::BROWSER_WEBGPU
    } else if cfg!(windows) {
        // Vulkan drivers for Intel integrated GPUs have crashed here at device creation.
        wgpu::Backends::DX12
    } else {
        wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::GL
    }
}
