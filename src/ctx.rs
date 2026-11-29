use crate::RenderContext;
use crate::winit::event_loop::EventLoopProxy;
use crate::winit::monitor::Fullscreen;
use crate::winit::window::Window;
#[cfg(target_os = "android")]
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(target_os = "android")]
use crate::android::{MobileViewport, TextInputConfig};
#[cfg(target_os = "android")]
use crate::winit::text_input::TextInputSessionId;
#[cfg(target_os = "android")]
use crate::winit::window::{
    ImeCapabilities, ImeEnableRequest, ImeHint, ImePurpose, ImeRequest, ImeRequestData,
};
#[cfg(target_os = "android")]
use winit_android_support::java_activity::WindowExtJavaActivity;

/// Cheap, clonable, `Send` handle that wakes the event loop from another
/// thread. Payloadless by design: data travels through channels the app owns;
/// this only guarantees the loop comes around soon so `update` can drain them.
/// Continuous-mode games never need it.
#[derive(Clone)]
pub struct Waker(pub(crate) EventLoopProxy);

impl Waker {
    pub fn wake(&self) {
        self.0.wake_up();
    }
}

/// The one library-defined type the app touches. Everything in it is either
/// raw (window, device, queue) or state only the runner can know (timing,
/// surface config, loop control). No wrappers over winit or wgpu.
pub struct Ctx {
    pub window: Arc<dyn Window>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface_format: wgpu::TextureFormat,

    /// Seconds per `update` tick: the fixed step under `Timestep::Fixed`,
    /// real clamped frame time under `Variable`.
    pub dt: f32,
    /// Seconds since init.
    pub elapsed: f32,
    /// Frames presented so far.
    pub frame_index: u64,
    pub focused: bool,

    pub(crate) surface: Option<wgpu::Surface<'static>>,
    pub(crate) surface_config: wgpu::SurfaceConfiguration,
    pub(crate) proxy: EventLoopProxy,
    pub(crate) exit: bool,
    pub(crate) surface_dirty: bool,
    pub(crate) alpha: f32,
    #[cfg(target_os = "android")]
    pub(crate) files_dir: PathBuf,
    #[cfg(target_os = "android")]
    pub(crate) mobile_viewport: MobileViewport,
    #[cfg(target_os = "android")]
    pub(crate) text_input: Option<TextInputConfig>,
}

impl Ctx {
    /// Current surface size in physical pixels (never zero).
    pub fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }

    pub fn scale_factor(&self) -> f64 {
        self.window.scale_factor()
    }

    /// Interpolation factor in [0, 1) between the last two fixed updates.
    /// Always 1.0 under `Timestep::Variable`.
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// The only way the app exits. The runner checks this after every callback.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Schedule a frame (meaningful under `RedrawMode::OnDemand`).
    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn set_vsync(&mut self, on: bool) {
        self.set_present_mode(if on {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        });
    }

    pub fn set_present_mode(&mut self, mode: wgpu::PresentMode) {
        if self.surface_config.present_mode != mode {
            self.surface_config.present_mode = mode;
            self.surface_dirty = true;
        }
    }

    pub fn toggle_fullscreen(&self) {
        let next = match self.window.fullscreen() {
            Some(_) => None,
            None => Some(Fullscreen::Borderless(None)),
        };
        self.window.set_fullscreen(next);
    }

    pub fn waker(&self) -> Waker {
        Waker(self.proxy.clone())
    }
}

#[cfg(target_os = "android")]
impl Ctx {
    /// Activity's private persistent files directory.
    pub fn files_dir(&self) -> &Path {
        &self.files_dir
    }

    pub fn mobile_viewport(&self) -> MobileViewport {
        self.mobile_viewport
    }

    /// Configures the focused text session without changing keyboard visibility.
    /// Android reads and edits the document through synchronous [`ChadApp::text_input_request`] calls.
    pub fn set_text_input(&mut self, config: TextInputConfig) -> Result<(), String> {
        if config.id == 0 {
            return Err("text input ID must be nonzero".into());
        }
        if self.text_input == Some(config) {
            return Ok(());
        }
        if self.text_input.map(|input| input.id) != Some(config.id) {
            self.window
                .as_ref()
                .set_text_input_session(TextInputSessionId::from_raw(config.id));
        }
        let mut hint = ImeHint::COMPLETION | ImeHint::SPELLCHECK;
        let purpose = if config.options.secure {
            hint |= ImeHint::HIDDEN_TEXT | ImeHint::SENSITIVE_DATA;
            ImePurpose::Password
        } else {
            ImePurpose::Normal
        };
        if config.options.multiline {
            hint |= ImeHint::MULTILINE;
        }
        let caret = config.caret_rect;
        let data = ImeRequestData::default()
            .with_hint_and_purpose(hint, purpose)
            .with_cursor_area(
                crate::winit::dpi::PhysicalPosition::new(caret.x, caret.y).into(),
                crate::winit::dpi::PhysicalSize::new(
                    caret.width.max(1.0),
                    caret.height.max(1.0),
                )
                .into(),
            );
        let request = if self.text_input.is_some() {
            ImeRequest::Update(data)
        } else {
            let capabilities = ImeCapabilities::new()
                .with_hint_and_purpose()
                .with_cursor_area();
            ImeRequest::Enable(
                ImeEnableRequest::new(capabilities, data)
                    .ok_or("invalid Android IME enable request")?,
            )
        };
        self.window
            .request_ime_update(request)
            .map_err(|error| format!("configure Android text input: {error}"))?;
        self.text_input = Some(config);
        Ok(())
    }

    pub fn clear_text_input(&mut self) -> Result<(), String> {
        if self.text_input.is_some() {
            self.window
                .request_ime_update(ImeRequest::Disable)
                .map_err(|error| format!("disable Android text input: {error}"))?;
            self.text_input = None;
        }
        Ok(())
    }

    pub fn show_keyboard(&self) -> Result<(), String> {
        self.window
            .as_ref()
            .set_keyboard_visible(true)
            .then_some(())
            .ok_or_else(|| "no Android text input session is configured".into())
    }

    pub fn hide_keyboard(&self) {
        self.window.as_ref().set_keyboard_visible(false);
    }

    pub fn move_task_to_back(&self) {
        self.window.as_ref().move_task_to_back();
    }

    pub fn show_text_menu(&self) -> Result<(), String> {
        self.window
            .as_ref()
            .show_text_menu()
            .then_some(())
            .ok_or_else(|| "no active Android text session for the text menu".into())
    }

    pub fn selection_haptic(&self) {
        self.window.as_ref().selection_haptic();
    }
}

impl RenderContext for Ctx {
    fn device(&self) -> &wgpu::Device {
        &self.device
    }

    fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    fn format(&self) -> wgpu::TextureFormat {
        self.surface_format
    }

    fn size(&self) -> (u32, u32) {
        self.size()
    }

    fn dt(&self) -> f32 {
        self.dt
    }

    fn elapsed(&self) -> f32 {
        self.elapsed
    }

    fn frame_index(&self) -> u64 {
        self.frame_index
    }

    fn alpha(&self) -> f32 {
        self.alpha()
    }
}
