#[cfg(target_os = "android")]
use chad::android::MobileViewport;
#[cfg(target_os = "android")]
use chad::{ChadApp, Config, Ctx, wgpu, winit};

#[cfg(target_os = "android")]
struct AndroidExample;

#[cfg(target_os = "android")]
impl ChadApp for AndroidExample {
    fn event(&mut self, _ctx: &mut Ctx, _event: &winit::event::WindowEvent) {}

    fn viewport_changed(&mut self, _ctx: &mut Ctx, _viewport: MobileViewport) {}

    fn update(&mut self, _ctx: &mut Ctx) {}

    fn frame(&mut self, _ctx: &mut Ctx, _view: &wgpu::TextureView) {}
}

#[cfg(target_os = "android")]
chad::android_entry!(AndroidExample, Config::default(), |_ctx| Ok(AndroidExample));

fn main() {}
