use crate::winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use crate::winit::monitor::Fullscreen;
use crate::winit::window::Window;
#[cfg(target_os = "android")]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::cell::Cell;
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

#[cfg(not(target_arch = "wasm32"))]
const HEADLESS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[derive(Clone)]
pub(crate) enum WakerInner {
    EventLoop(EventLoopProxy),
    #[cfg(not(target_arch = "wasm32"))]
    Headless(Arc<AtomicBool>),
}

/// Cheap, clonable, `Send` handle that wakes the event loop from another
/// thread. Payloadless by design: data travels through channels the app owns;
/// this only guarantees the loop comes around soon so `update` can drain them.
/// In headless mode, sets a wake flag inspectable via [`Ctx::take_woken`].
#[derive(Clone)]
pub struct Waker(pub(crate) WakerInner);

impl Waker {
    pub fn wake(&self) {
        match &self.0 {
            WakerInner::EventLoop(proxy) => proxy.wake_up(),
            #[cfg(not(target_arch = "wasm32"))]
            WakerInner::Headless(flag) => flag.store(true, Ordering::Relaxed),
        }
    }
}

pub(crate) struct WindowTarget {
    pub(crate) window: Arc<dyn Window>,
    pub(crate) surface: Option<wgpu::Surface<'static>>,
    pub(crate) surface_config: wgpu::SurfaceConfiguration,
    pub(crate) proxy: EventLoopProxy,
    pub(crate) surface_dirty: bool,
    pub(crate) redraw_requested: Cell<bool>,
    pub(crate) refresh_period_secs: Option<f32>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct HeadlessTarget {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) size: (u32, u32),
    pub(crate) scale_factor: f64,
    pub(crate) woken: Arc<AtomicBool>,
}

pub(crate) enum CtxTarget {
    Window(WindowTarget),
    #[cfg(not(target_arch = "wasm32"))]
    Headless(HeadlessTarget),
}

/// The one library-defined context type shared by windowed and headless runs.
/// Everything in it is either raw (`device`, `queue`, optional `window()`) or
/// state only the runner can know (timing, target size, loop control).
pub struct Ctx {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface_format: wgpu::TextureFormat,

    /// Seconds per `update` tick: the fixed step under `Timestep::Fixed`,
    /// real clamped frame time under `Variable`.
    pub dt: f32,
    /// Seconds since init.
    pub elapsed: f32,
    /// Frames presented (or rendered headlessly) so far.
    pub frame_index: u64,
    pub focused: bool,

    pub(crate) target: CtxTarget,
    pub(crate) active_event_loop: Option<*const (dyn ActiveEventLoop + 'static)>,
    pub(crate) exit: bool,
    pub(crate) alpha: f32,
    #[cfg(target_os = "android")]
    pub(crate) files_dir: PathBuf,
    #[cfg(target_os = "android")]
    pub(crate) mobile_viewport: MobileViewport,
    #[cfg(target_os = "android")]
    pub(crate) text_input: Option<TextInputConfig>,
}

impl Ctx {
    /// Underlying winit window, or `None` when running headlessly.
    pub fn window(&self) -> Option<&Arc<dyn Window>> {
        match &self.target {
            CtxTarget::Window(w) => Some(&w.window),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => None,
        }
    }

    /// Active winit event loop during runner callbacks (for e.g. data transfer /
    /// drag-and-drop, clipboard, and monitor queries), or `None` headlessly.
    pub fn event_loop(&self) -> Option<&dyn ActiveEventLoop> {
        // SAFETY: `active_event_loop` is only set for the dynamic scope of a
        // runner callback via `with_event_loop`, and cleared by its `Drop` guard
        // before the `ActiveEventLoop` borrow ends. The returned reference's
        // lifetime is bounded by `&self`, which cannot outlive that scope.
        self.active_event_loop.map(|ptr| unsafe { &*ptr })
    }

    pub(crate) fn with_event_loop<R>(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        struct Guard<'a> {
            ctx: &'a mut Ctx,
            prev: Option<*const (dyn ActiveEventLoop + 'static)>,
        }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.ctx.active_event_loop = self.prev;
            }
        }
        // SAFETY: lifetime erasure is strictly bounded to `Guard`'s scope on
        // the current stack frame and restored on exit or unwind.
        let erased: *const (dyn ActiveEventLoop + 'static) = unsafe {
            std::mem::transmute::<*const dyn ActiveEventLoop, *const (dyn ActiveEventLoop + 'static)>(
                event_loop as *const dyn ActiveEventLoop,
            )
        };
        let prev = self.active_event_loop.replace(erased);
        let guard = Guard { ctx: self, prev };
        f(guard.ctx)
    }

    pub(crate) fn window_target(&self) -> &WindowTarget {
        match &self.target {
            CtxTarget::Window(w) => w,
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => unreachable!("windowed runner always holds WindowTarget"),
        }
    }

    pub(crate) fn window_target_mut(&mut self) -> &mut WindowTarget {
        match &mut self.target {
            CtxTarget::Window(w) => w,
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => unreachable!("windowed runner always holds WindowTarget"),
        }
    }

    /// Current surface or offscreen target size in physical pixels (never zero).
    pub fn size(&self) -> (u32, u32) {
        match &self.target {
            CtxTarget::Window(w) => (w.surface_config.width, w.surface_config.height),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(h) => h.size,
        }
    }

    pub fn scale_factor(&self) -> f64 {
        match &self.target {
            CtxTarget::Window(w) => w.window.scale_factor(),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(h) => h.scale_factor,
        }
    }

    /// Interpolation factor in [0, 1) between the last two fixed updates.
    /// Always 1.0 under `Timestep::Variable`.
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// Set the interpolation factor (useful for deterministic headless frames).
    pub fn set_alpha(&mut self, alpha: f32) {
        self.alpha = alpha.clamp(0.0, 1.0);
    }

    /// The only way the app exits. The runner checks this after every callback.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Schedule a frame (meaningful under `RedrawMode::OnDemand`; no-op headless).
    pub fn request_redraw(&self) {
        match &self.target {
            CtxTarget::Window(w) => {
                w.redraw_requested.set(true);
                w.window.request_redraw();
            }
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => {}
        }
    }

    /// Monitor refresh interval in seconds (e.g. `1/60`, `1/144`), falling back to 60 Hz.
    pub fn refresh_period(&self) -> f32 {
        match &self.target {
            CtxTarget::Window(w) => w.refresh_period_secs.unwrap_or(1.0 / 60.0),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => 1.0 / 60.0,
        }
    }

    pub(crate) fn known_refresh_period(&self) -> Option<f32> {
        match &self.target {
            CtxTarget::Window(w) => w.refresh_period_secs,
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => None,
        }
    }

    pub(crate) fn refresh_monitor_period(&mut self) {
        match &mut self.target {
            CtxTarget::Window(w) => {
                w.refresh_period_secs = w
                    .window
                    .current_monitor()
                    .and_then(|m| m.current_video_mode())
                    .and_then(|m| m.refresh_rate_millihertz())
                    .map(|r| r.get())
                    .filter(|mhz| (20_000..=500_000).contains(mhz))
                    .map(|mhz| 1000.0 / mhz as f32);
            }
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => {}
        }
    }

    pub(crate) fn take_redraw_requested(&self) -> bool {
        match &self.target {
            CtxTarget::Window(w) => w.redraw_requested.replace(false),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => false,
        }
    }

    pub fn set_vsync(&mut self, on: bool) {
        self.set_present_mode(if on {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        });
    }

    pub fn set_present_mode(&mut self, mode: wgpu::PresentMode) {
        match &mut self.target {
            CtxTarget::Window(w) => {
                if w.surface_config.present_mode != mode {
                    w.surface_config.present_mode = mode;
                    w.surface_dirty = true;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(_) => {}
        }
    }

    pub fn toggle_fullscreen(&self) {
        if let Some(window) = self.window() {
            let next = match window.fullscreen() {
                Some(_) => None,
                None => Some(Fullscreen::Borderless(None)),
            };
            window.set_fullscreen(next);
        }
    }

    pub fn waker(&self) -> Waker {
        match &self.target {
            CtxTarget::Window(w) => Waker(WakerInner::EventLoop(w.proxy.clone())),
            #[cfg(not(target_arch = "wasm32"))]
            CtxTarget::Headless(h) => Waker(WakerInner::Headless(h.woken.clone())),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Ctx {
    /// Create a standalone headless GPU context with an RGBA8 sRGB target of
    /// `(width, height)` physical pixels. Zero dimensions are clamped to one.
    pub fn headless(width: u32, height: u32) -> Result<Self, String> {
        Self::headless_with_config(&crate::Config {
            size: (width, height),
            ..Default::default()
        })
    }

    /// Create a standalone headless GPU context using `config`'s size (physical
    /// pixels), `power_preference`, `device_features`, and `device_limits`.
    pub fn headless_with_config(config: &crate::Config) -> Result<Self, String> {
        pollster::block_on(async {
            let descriptor = crate::platform_instance_descriptor(
                wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
            );
            let instance = wgpu::Instance::new(descriptor);
            let (_adapter, device, queue) = crate::request_adapter_and_device(
                &instance,
                None,
                config.power_preference,
                config.device_features,
                config.device_limits.clone(),
                "chad-headless-device",
            )
            .await?;
            let size = clamped_size(config.size);
            let (texture, view) = create_headless_target(&device, size);
            Ok(Self {
                device,
                queue,
                surface_format: HEADLESS_FORMAT,
                dt: 0.0,
                elapsed: 0.0,
                frame_index: 0,
                focused: true,
                target: CtxTarget::Headless(HeadlessTarget {
                    texture,
                    view,
                    size,
                    scale_factor: 1.0,
                    woken: Arc::new(AtomicBool::new(false)),
                }),
                active_event_loop: None,
                exit: false,
                alpha: 1.0,
                #[cfg(target_os = "android")]
                files_dir: PathBuf::new(),
                #[cfg(target_os = "android")]
                mobile_viewport: MobileViewport {
                    visible: crate::android::PhysicalRect::new(
                        0.0,
                        0.0,
                        size.0 as f32,
                        size.1 as f32,
                    ),
                    keyboard_visible: false,
                },
                #[cfg(target_os = "android")]
                text_input: None,
            })
        })
    }

    /// Owned offscreen render target view, or `None` when running windowed.
    pub fn headless_view(&self) -> Option<&wgpu::TextureView> {
        match &self.target {
            CtxTarget::Headless(h) => Some(&h.view),
            CtxTarget::Window(_) => None,
        }
    }

    /// Set the scale factor reported by `scale_factor()` when running headlessly.
    pub fn set_scale_factor(&mut self, scale: f64) {
        if let CtxTarget::Headless(h) = &mut self.target {
            h.scale_factor = scale.max(0.01);
        }
    }

    /// Replace the owned headless render target. Zero dimensions are clamped to one.
    pub fn resize_headless(&mut self, width: u32, height: u32) {
        let size = clamped_size((width, height));
        if let CtxTarget::Headless(h) = &mut self.target {
            if h.size == size {
                return;
            }
            let (texture, view) = create_headless_target(&self.device, size);
            h.texture = texture;
            h.view = view;
            h.size = size;
        }
    }

    /// Returns `true` if a [`Waker`] fired since the last check (headless only).
    pub fn take_woken(&self) -> bool {
        match &self.target {
            CtxTarget::Headless(h) => h.woken.swap(false, Ordering::Relaxed),
            CtxTarget::Window(_) => false,
        }
    }

    /// Read the owned headless target into tightly packed, top-to-bottom RGBA8 pixels.
    /// Call after submitting the commands that render the target.
    pub fn read_rgba8(&self) -> Result<Vec<u8>, String> {
        let CtxTarget::Headless(h) = &self.target else {
            return Err("read_rgba8 is only supported on a headless Ctx".into());
        };
        let unpadded = h.size.0 * 4;
        let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("chad-headless-readback"),
            size: (padded * h.size.1) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("chad-headless-copy"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &h.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h.size.1),
                },
            },
            wgpu::Extent3d {
                width: h.size.0,
                height: h.size.1,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| format!("poll headless readback: {error}"))?;
        let mapped = slice
            .get_mapped_range()
            .map_err(|error| format!("map headless readback: {error}"))?;
        let mut pixels = Vec::with_capacity((unpadded * h.size.1) as usize);
        for row in 0..h.size.1 {
            let start = (row * padded) as usize;
            pixels.extend_from_slice(&mapped[start..start + unpadded as usize]);
        }
        Ok(pixels)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn clamped_size(size: (u32, u32)) -> (u32, u32) {
    (size.0.max(1), size.1.max(1))
}

#[cfg(not(target_arch = "wasm32"))]
fn create_headless_target(
    device: &wgpu::Device,
    size: (u32, u32),
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("chad-headless-target"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HEADLESS_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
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
        let Some(window) = self.window() else {
            self.text_input = Some(config);
            return Ok(());
        };
        if self.text_input.map(|input| input.id) != Some(config.id) {
            window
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
        window
            .request_ime_update(request)
            .map_err(|error| format!("configure Android text input: {error}"))?;
        self.text_input = Some(config);
        Ok(())
    }

    pub fn clear_text_input(&mut self) -> Result<(), String> {
        if self.text_input.is_some() {
            if let Some(window) = self.window() {
                window
                    .request_ime_update(ImeRequest::Disable)
                    .map_err(|error| format!("disable Android text input: {error}"))?;
            }
            self.text_input = None;
        }
        Ok(())
    }

    pub fn show_keyboard(&self) -> Result<(), String> {
        let Some(window) = self.window() else {
            return Ok(());
        };
        window
            .as_ref()
            .set_keyboard_visible(true)
            .then_some(())
            .ok_or_else(|| "no Android text input session is configured".into())
    }

    pub fn hide_keyboard(&self) {
        if let Some(window) = self.window() {
            window.as_ref().set_keyboard_visible(false);
        }
    }

    pub fn move_task_to_back(&self) {
        if let Some(window) = self.window() {
            window.as_ref().move_task_to_back();
        }
    }

    pub fn show_text_menu(&self) -> Result<(), String> {
        let Some(window) = self.window() else {
            return Ok(());
        };
        window
            .as_ref()
            .show_text_menu()
            .then_some(())
            .ok_or_else(|| "no active Android text session for the text menu".into())
    }

    pub fn selection_haptic(&self) {
        if let Some(window) = self.window() {
            window.as_ref().selection_haptic();
        }
    }
}
