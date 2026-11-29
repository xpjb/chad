//! Thin platform layer over winit + wgpu. The runner owns the event loop,
//! window, GPU init, surface lifecycle, and frame timing. Desktop/web games use
//! `ChadApp` and `Ctx`; Android uses its separate `android::App` and `android::Ctx`.
//! Both expose raw winit events and wgpu types.
//! Window-independent rendering can target [`RenderContext`]; native tools can
//! render through an owning [`HeadlessCtx`] without a window or event loop.
//!
//! Pins **winit 0.30** on desktop/web, the experimental current-git Android fork on Android,
//! and **wgpu 30**. They are re-exported as [`chad::winit`](winit) and
//! [`chad::wgpu`](wgpu) — write your code against those, don't add your own.
//!
//! Scope rule: something belongs in this crate only if implementing it
//! correctly requires touching the event loop, window, or surface lifecycle —
//! or if it is identical in every game. Everything else is userland.

pub use wgpu;
#[cfg(not(target_os = "android"))]
pub use winit;
#[cfg(target_os = "android")]
pub mod winit {
    pub use winit_core_android_support::{
        application, cursor, data_transfer, error, event, event_loop, icon, keyboard, monitor,
        text_input, window,
    };

    pub mod dpi {
        pub use dpi_android_support::*;
    }
}

mod mobile;
pub use mobile::*;

mod config;
pub use config::*;
mod render;
pub use render::*;
#[cfg(not(target_os = "android"))]
mod ctx;
#[cfg(not(target_os = "android"))]
pub use ctx::*;
#[cfg(not(target_arch = "wasm32"))]
mod headless;
#[cfg(not(target_arch = "wasm32"))]
pub use headless::*;
#[cfg(not(target_os = "android"))]
mod runner;
#[cfg(not(target_os = "android"))]
pub use runner::*;
#[cfg(target_os = "android")]
pub mod android;

pub(crate) fn platform_instance_descriptor(
    descriptor: wgpu::InstanceDescriptor,
) -> wgpu::InstanceDescriptor {
    #[cfg(target_os = "windows")]
    {
        let mut descriptor = descriptor;
        if wgpu::Backends::from_env().is_none() {
            descriptor.backends = wgpu::Backends::DX12;
        }
        descriptor
    }
    #[cfg(target_os = "android")]
    {
        let mut descriptor = descriptor;
        descriptor.backends = wgpu::Backends::VULKAN;
        descriptor
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        descriptor
    }
}

pub(crate) async fn request_adapter_and_device(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
    power_preference: wgpu::PowerPreference,
    required_features: wgpu::Features,
    required_limits: wgpu::Limits,
    label: &str,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            compatible_surface: surface,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| format!("request_adapter: {e}"))?;
    let info = adapter.get_info();
    log::info!(
        "GPU: {} ({:?}, {:?})",
        info.name,
        info.device_type,
        info.backend
    );
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            required_features,
            required_limits,
            memory_hints: wgpu::MemoryHints::default(),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("request_device: {e}"))?;
    Ok((adapter, device, queue))
}

#[cfg(not(target_os = "android"))]
use winit::event::{DeviceEvent, WindowEvent};

#[cfg(not(target_os = "android"))]
pub trait ChadApp: Sized {
    /// Called once, on the main thread, after the window and GPU are ready.
    fn init(ctx: &mut Ctx) -> Result<Self, String>;

    /// Raw window events, unfiltered. The runner has already handled surface
    /// bookkeeping for `Resized` before forwarding it. `CloseRequested` is
    /// forwarded, not acted on — call `ctx.exit()` yourself (or intercept it
    /// for a save prompt). `RedrawRequested` is not forwarded; [`Self::frame`]
    /// is the redraw.
    fn event(&mut self, ctx: &mut Ctx, event: &WindowEvent);

    /// Raw device events (e.g. `DeviceEvent::MouseMotion` for unaccelerated
    /// mouse deltas — what a mouselook camera wants, unlike `CursorMoved`).
    fn device_event(&mut self, _ctx: &mut Ctx, _event: &DeviceEvent) {}

    /// Simulation tick. Under `Timestep::Variable`, called once per frame with
    /// `ctx.dt` = real (clamped) frame time. Under `Timestep::Fixed`, called
    /// 0..max_updates times per frame with `ctx.dt` = the constant step.
    fn update(&mut self, ctx: &mut Ctx);

    /// Render the frame into `view`. Acquire/present are the runner's job;
    /// record and submit whatever passes you like. Skipped while minimized.
    /// Under `Timestep::Fixed`, `ctx.alpha()` is the interpolation factor.
    fn frame(&mut self, ctx: &mut Ctx, view: &wgpu::TextureView);
}
