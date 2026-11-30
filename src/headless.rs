use crate::winit::dpi::PhysicalSize;
use crate::winit::event::{DeviceEvent, WindowEvent};
use crate::{ChadApp, Config, Ctx, Timestep};

/// Headless driver for any [`ChadApp`]. Runs the same app and [`Ctx`] without
/// creating a window, event loop, or display server connection (no Xvfb needed).
pub struct Headless<G> {
    pub app: G,
    pub ctx: Ctx,
    timestep: Timestep,
    max_dt: f32,
    accumulator: f32,
}

impl<G: ChadApp> Headless<G> {
    /// Initialize `G` against an offscreen RGBA8 sRGB target sized to
    /// `config.size` physical pixels, using `config`'s GPU and timestep settings.
    pub fn new(
        config: Config,
        init: impl FnOnce(&mut Ctx) -> Result<G, String>,
    ) -> Result<Self, String> {
        let mut ctx = Ctx::headless_with_config(&config)?;
        let mut app = init(&mut ctx)?;
        app.resumed(&mut ctx);
        Ok(Self {
            app,
            ctx,
            timestep: config.timestep,
            max_dt: config.max_dt,
            accumulator: 0.0,
        })
    }

    /// Dispatch a synthetic `WindowEvent` with the same bookkeeping as the windowed runner.
    pub fn event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::Focused(focused) => self.ctx.focused = *focused,
            WindowEvent::SurfaceResized(size) if size.width > 0 && size.height > 0 => {
                self.ctx.resize_headless(size.width, size.height);
            }
            _ => {}
        }
        self.app.event(&mut self.ctx, event);
    }

    /// Dispatch a synthetic `DeviceEvent`.
    pub fn device_event(&mut self, event: &DeviceEvent) {
        self.app.device_event(&mut self.ctx, event);
    }

    /// Resize the offscreen target and deliver `WindowEvent::SurfaceResized`.
    pub fn resize(&mut self, width: u32, height: u32) {
        let size = (width.max(1), height.max(1));
        self.ctx.resize_headless(size.0, size.1);
        self.app.event(
            &mut self.ctx,
            &WindowEvent::SurfaceResized(PhysicalSize::new(size.0, size.1)),
        );
    }

    pub fn set_scale_factor(&mut self, scale: f64) {
        self.ctx.set_scale_factor(scale);
    }

    /// Advance simulation by `dt` seconds (applying `Timestep` and `max_dt`),
    /// then render one frame into the offscreen target unless `ctx.exit()` was called.
    pub fn step(&mut self, dt: f32) {
        let real_dt = dt.max(0.0).min(self.max_dt);
        self.ctx.elapsed += real_dt;
        crate::advance_timestep(
            &mut self.app,
            &mut self.ctx,
            self.timestep,
            &mut self.accumulator,
            real_dt,
        );
        if !self.ctx.exit {
            self.render();
        }
    }

    /// Render one frame into the offscreen target without advancing `dt` or calling `update`.
    pub fn render(&mut self) {
        let view = self
            .ctx
            .headless_view()
            .expect("Headless always holds an offscreen target")
            .clone();
        self.app.frame(&mut self.ctx, &view);
        self.ctx.frame_index += 1;
    }

    /// Read back tightly packed, top-to-bottom RGBA8 pixels from the last rendered frame.
    pub fn read_rgba8(&self) -> Result<Vec<u8>, String> {
        self.ctx.read_rgba8()
    }

    pub fn exited(&self) -> bool {
        self.ctx.exit
    }

    pub fn take_woken(&self) -> bool {
        self.ctx.take_woken()
    }
}
