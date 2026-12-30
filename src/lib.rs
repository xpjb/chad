//! Thin platform layer over winit + wgpu. The runner owns the event loop,
//! window, GPU init, surface lifecycle, and frame timing, and exposes raw winit
//! events and wgpu types across Desktop, Web, Android, and Headless runs.
//!
//! Windowed and headless runs share the exact same [`ChadApp`] trait and [`Ctx`]
//! type: drive any app headlessly (with real GPU readback and synthetic events,
//! no Xvfb needed) via [`Headless`], or create a standalone offscreen context
//! with [`Ctx::headless`].
//!
//! Pins **winit 0.31** (via `winit-android-support`) and **wgpu 30**. They are
//! re-exported as [`chad::winit`](winit) and [`chad::wgpu`](wgpu) — write your
//! code against those, don't add your own.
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

mod config;
pub use config::*;
mod ctx;
pub use ctx::*;
#[cfg(not(target_arch = "wasm32"))]
mod headless;
#[cfg(not(target_arch = "wasm32"))]
pub use headless::*;
mod runner;
#[cfg(not(target_os = "android"))]
pub use runner::run;
mod scroll;
pub use scroll::{KineticScroll, WheelDecoder, WheelScroll};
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

pub(crate) fn advance_timestep<G: ChadApp>(
    game: &mut G,
    ctx: &mut Ctx,
    timestep: Timestep,
    accumulator: &mut f32,
    real_dt: f32,
) {
    match timestep {
        Timestep::Variable => {
            ctx.dt = real_dt;
            ctx.alpha = 1.0;
            game.update(ctx);
        }
        Timestep::Fixed {
            hz,
            max_updates_per_frame,
        } => {
            let step = 1.0 / hz.max(1) as f32;
            *accumulator = (*accumulator + real_dt).min(step * max_updates_per_frame.max(1) as f32);
            ctx.dt = step;
            while *accumulator >= step && !ctx.exit {
                game.update(ctx);
                *accumulator -= step;
            }
            ctx.alpha = *accumulator / step;
        }
    }
}

use winit::event::{DeviceEvent, WindowEvent};
#[cfg(target_os = "android")]
use winit::text_input::{TextInputRequest, TextInputResponse, TextInputSessionId};

pub trait ChadApp: Sized {
    /// Raw window events, unfiltered. Surface bookkeeping for `SurfaceResized`
    /// runs before forwarding. `CloseRequested` is forwarded, not acted on —
    /// call `ctx.exit()` yourself. `RedrawRequested` is not forwarded;
    /// [`Self::frame`] is the redraw.
    fn event(&mut self, ctx: &mut Ctx, event: &WindowEvent);

    /// Raw device events (e.g. `DeviceEvent::PointerMotion` for unaccelerated
    /// mouse deltas).
    fn device_event(&mut self, _ctx: &mut Ctx, _event: &DeviceEvent) {}

    /// Called after initialization and whenever a destroyed surface is recreated.
    fn resumed(&mut self, _ctx: &mut Ctx) {}

    /// Called after the wgpu surface is dropped and before the OS releases its surface.
    fn suspended(&mut self, _ctx: &mut Ctx) {}

    #[cfg(target_os = "android")]
    fn viewport_changed(&mut self, _ctx: &mut Ctx, _viewport: android::MobileViewport) {}

    /// Synchronously services the focused Android `InputConnection`.
    #[cfg(target_os = "android")]
    fn text_input_request(
        &mut self,
        _ctx: &mut Ctx,
        _session_id: TextInputSessionId,
        _request: TextInputRequest,
    ) -> TextInputResponse {
        TextInputResponse::Unsupported
    }

    /// Return `true` to consume Android Back.
    #[cfg(target_os = "android")]
    fn back_requested(&mut self, _ctx: &mut Ctx) -> bool {
        false
    }

    /// Simulation tick. Under `Timestep::Variable`, called once per frame with
    /// `ctx.dt` = real (clamped) frame time. Under `Timestep::Fixed`, called
    /// 0..max_updates times per frame with `ctx.dt` = the constant step.
    fn update(&mut self, ctx: &mut Ctx);

    /// Render the frame into `view`. Acquire/present are the runner's job;
    /// skipped while minimized or suspended. Under `Timestep::Fixed`,
    /// `ctx.alpha()` is the interpolation factor.
    fn frame(&mut self, ctx: &mut Ctx, view: &wgpu::TextureView);
}
