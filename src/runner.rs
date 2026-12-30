use crate::ctx::{CtxTarget, WindowTarget};
use crate::winit::application::ApplicationHandler;
use crate::winit::event::{DeviceEvent, DeviceId, WindowEvent};
use crate::winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use crate::winit::window::{Window, WindowAttributes, WindowId};
use crate::{ChadApp, Config, Ctx, RedrawMode, wgpu};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::Timestep;
use std::cell::Cell;
#[cfg(not(target_os = "android"))]
use std::rc::Rc;
use std::sync::Arc;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::time::Duration;
use web_time::Instant;

#[cfg(target_os = "android")]
use crate::android::{MobileViewport, PhysicalRect};
#[cfg(target_os = "android")]
use crate::winit::application::BackResponse;
#[cfg(target_os = "android")]
use crate::winit::text_input::{TextInputRequest, TextInputResponse, TextInputSessionId};
#[cfg(target_os = "android")]
use std::path::PathBuf;
#[cfg(target_os = "android")]
use winit_android_support::java_activity::{
    ActiveEventLoopExtJavaActivity, WindowExtJavaActivity,
};

type InitFn<G> = Box<dyn FnOnce(&mut Ctx) -> Result<G, String>>;

/// Run the app on Desktop or Web. Owns the event loop, window, GPU init,
/// surface lifecycle, and frame loop; returns when the app calls `ctx.exit()`
/// (or init fails).
///
/// On wasm this hands control to the browser and returns immediately; GPU init
/// runs as a spawned future (the browser forbids blocking the main thread) and
/// `init` fires when it completes. A `chad-ready` event is dispatched on
/// `window` after the first frame is presented.
#[cfg(not(target_os = "android"))]
pub fn run<G: ChadApp + 'static>(
    config: Config,
    init: impl FnOnce(&mut Ctx) -> Result<G, String> + 'static,
) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if config.init_logging {
            let _ = env_logger::Builder::from_env(
                env_logger::Env::default()
                    .default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
            )
            .try_init();
        }
        if let Some(path) = config.crash_log.clone() {
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let backtrace = std::backtrace::Backtrace::force_capture();
                let _ = std::fs::write(&path, format!("{info}\n\nbacktrace:\n{backtrace}\n"));
                prev(info);
            }));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if config.init_logging {
            let _ = console_log::init_with_level(log::Level::Info);
        }
        console_error_panic_hook::set_once();
    }

    let event_loop =
        crate::winit::event_loop::EventLoop::new().map_err(|e| format!("event loop: {e}"))?;
    #[cfg(not(target_arch = "wasm32"))]
    let init_error = Rc::new(Cell::new(None));
    let runner = Runner::<G> {
        config,
        init: Some(Box::new(init)),
        state: None,
        #[cfg(not(target_arch = "wasm32"))]
        init_error: init_error.clone(),
        #[cfg(target_arch = "wasm32")]
        pending_gpu: Rc::new(Cell::new(None)),
        #[cfg(target_arch = "wasm32")]
        init_started: false,
    };
    event_loop
        .run_app(runner)
        .map_err(|e| format!("event loop: {e}"))?;
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(e) = init_error.take() {
        return Err(e);
    }
    Ok(())
}

/// Owned GPU subset of Config so the wasm init future can take ownership.
struct GpuOptions {
    power_preference: wgpu::PowerPreference,
    features: wgpu::Features,
    limits: wgpu::Limits,
    present_mode: wgpu::PresentMode,
    desired_maximum_frame_latency: u32,
}

struct BuiltGpu {
    ctx: Ctx,
    #[cfg(target_os = "android")]
    instance: wgpu::Instance,
    #[cfg(target_os = "android")]
    adapter: wgpu::Adapter,
}

/// Async GPU init: adapter, device, configured surface, assembled Ctx.
/// Blocked on via pollster on native/Android; spawned as a browser future on wasm.
async fn build_ctx(
    opts: GpuOptions,
    window: Arc<dyn Window>,
    proxy: EventLoopProxy,
    #[cfg(target_os = "android")] files_dir: PathBuf,
) -> Result<BuiltGpu, String> {
    let descriptor = crate::platform_instance_descriptor(
        wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(window.clone())),
    );
    let instance = wgpu::Instance::new(descriptor);
    let surface = instance
        .create_surface(window.clone())
        .map_err(|e| format!("create_surface: {e}"))?;
    let label = if cfg!(target_os = "android") {
        "chad-android-device"
    } else {
        "chad-device"
    };
    let (adapter, device, queue) = crate::request_adapter_and_device(
        &instance,
        Some(&surface),
        opts.power_preference,
        opts.features,
        opts.limits,
        label,
    )
    .await?;

    let caps = surface.get_capabilities(&adapter);
    let base_format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .or_else(|| caps.formats.first().copied())
        .ok_or("surface has no supported formats")?;
    let surface_format = base_format.add_srgb_suffix();
    let view_formats = if surface_format != base_format {
        vec![surface_format]
    } else {
        vec![]
    };
    let size = window.surface_size();
    let surface_config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format: base_format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: opts.present_mode,
        alpha_mode: caps.alpha_modes[0],
        view_formats,
        desired_maximum_frame_latency: opts.desired_maximum_frame_latency,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(&device, &surface_config);
    log::info!(
        "surface ready ({}x{}, {:?} via {:?}, {:?})",
        surface_config.width,
        surface_config.height,
        surface_format,
        base_format,
        surface_config.present_mode
    );

    let focused = window.has_focus();
    #[cfg(target_os = "android")]
    let mobile_viewport = MobileViewport {
        visible: PhysicalRect::new(
            0.0,
            0.0,
            surface_config.width as f32,
            surface_config.height as f32,
        ),
        keyboard_visible: false,
    };

    let mut ctx = Ctx {
        device,
        queue,
        surface_format,
        dt: 0.0,
        elapsed: 0.0,
        frame_index: 0,
        focused,
        target: CtxTarget::Window(WindowTarget {
            window,
            surface: Some(surface),
            surface_config,
            proxy,
            surface_dirty: false,
            redraw_requested: Cell::new(false),
            refresh_period_secs: None,
        }),
        active_event_loop: None,
        exit: false,
        alpha: 1.0,
        #[cfg(target_os = "android")]
        files_dir,
        #[cfg(target_os = "android")]
        mobile_viewport,
        #[cfg(target_os = "android")]
        text_input: None,
    };
    ctx.refresh_monitor_period();

    Ok(BuiltGpu {
        ctx,
        #[cfg(target_os = "android")]
        instance,
        #[cfg(target_os = "android")]
        adapter,
    })
}

/// Unified winit application handler for Desktop, Web, and Android.
pub struct Runner<G> {
    config: Config,
    init: Option<InitFn<G>>,
    state: Option<State<G>>,
    #[cfg(target_os = "android")]
    crash_log_path: Option<PathBuf>,
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    init_error: Rc<Cell<Option<String>>>,
    #[cfg(target_arch = "wasm32")]
    pending_gpu: Rc<Cell<Option<Result<BuiltGpu, String>>>>,
    #[cfg(target_arch = "wasm32")]
    init_started: bool,
}

#[cfg(target_os = "android")]
impl<G> Runner<G> {
    #[doc(hidden)]
    pub fn new_android(
        config: Config,
        init: impl FnOnce(&mut Ctx) -> Result<G, String> + 'static,
    ) -> Self {
        if config.init_logging {
            let _ = env_logger::Builder::from_env(
                env_logger::Env::default()
                    .default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
            )
            .try_init();
        }
        Self {
            config,
            init: Some(Box::new(init)),
            state: None,
            crash_log_path: None,
        }
    }
}

struct State<G> {
    game: G,
    ctx: Ctx,
    #[cfg(target_os = "android")]
    instance: wgpu::Instance,
    #[cfg(target_os = "android")]
    adapter: wgpu::Adapter,
    start: Instant,
    last: Instant,
    accumulator: f32,
    shown: bool,
    minimized: bool,
    was_idle: bool,
}

#[cfg(target_os = "android")]
impl<G: ChadApp> State<G> {
    fn attach_surface(&mut self) -> Result<(), String> {
        let window = self.ctx.window_target().window.clone();
        let surface = self
            .instance
            .create_surface(window.clone())
            .map_err(|error| format!("recreate Android surface: {error}"))?;
        let caps = surface.get_capabilities(&self.adapter);
        if !caps
            .formats
            .contains(&self.ctx.window_target().surface_config.format)
        {
            return Err("Android surface format changed; restart the app".into());
        }
        let size = window.surface_size();
        {
            let device = &self.ctx.device;
            let wt = match &mut self.ctx.target {
                CtxTarget::Window(w) => w,
                CtxTarget::Headless(_) => unreachable!(),
            };
            wt.surface_config.width = size.width.max(1);
            wt.surface_config.height = size.height.max(1);
            surface.configure(device, &wt.surface_config);
            wt.surface = Some(surface);
            wt.surface_dirty = false;
        }
        self.last = Instant::now();
        self.was_idle = true;
        self.ctx.dt = 0.0;
        self.ctx.elapsed = (self.last - self.start).as_secs_f32();
        self.ctx.focused = window.has_focus();
        self.refresh_mobile_viewport();
        let (width, height) = self.ctx.size();
        log::info!("Android surface ready: {width}x{height}");
        Ok(())
    }

    fn refresh_mobile_viewport(&mut self) {
        let (insets, keyboard_visible) = {
            let window = &self.ctx.window_target().window;
            (window.safe_area(), window.as_ref().keyboard_visible())
        };
        let (width, height) = self.ctx.size();
        let viewport = MobileViewport {
            visible: PhysicalRect::new(
                insets.left as f32,
                insets.top as f32,
                width.saturating_sub(insets.left.saturating_add(insets.right)) as f32,
                height.saturating_sub(insets.top.saturating_add(insets.bottom)) as f32,
            ),
            keyboard_visible,
        };
        if viewport != self.ctx.mobile_viewport {
            self.ctx.mobile_viewport = viewport;
            self.game.viewport_changed(&mut self.ctx, viewport);
        }
    }
}

impl<G: ChadApp> Runner<G> {
    fn finish_init(&mut self, built: BuiltGpu, event_loop: &dyn ActiveEventLoop) {
        let mut ctx = built.ctx;
        {
            let wt = ctx.window_target_mut();
            let size = wt.window.surface_size();
            if size.width > 0
                && size.height > 0
                && (size.width, size.height) != (wt.surface_config.width, wt.surface_config.height)
            {
                wt.surface_config.width = size.width;
                wt.surface_config.height = size.height;
                wt.surface_dirty = true;
            }
        }
        let Some(init) = self.init.take() else {
            return;
        };
        match ctx.with_event_loop(event_loop, init) {
            Ok(game) => {
                let now = Instant::now();
                self.state = Some(State {
                    game,
                    ctx,
                    #[cfg(target_os = "android")]
                    instance: built.instance,
                    #[cfg(target_os = "android")]
                    adapter: built.adapter,
                    start: now,
                    last: now,
                    accumulator: 0.0,
                    shown: cfg!(any(target_arch = "wasm32", target_os = "android")),
                    minimized: false,
                    was_idle: true,
                });
                let state = self.state.as_mut().unwrap();
                #[cfg(target_os = "android")]
                state.refresh_mobile_viewport();
                state.ctx.with_event_loop(event_loop, |ctx| state.game.resumed(ctx));
                if state.ctx.exit {
                    event_loop.exit();
                    return;
                }
                #[cfg(target_os = "android")]
                state.ctx.request_redraw();
                #[cfg(not(target_os = "android"))]
                {
                    if let Err(e) = Self::tick(state, &self.config, event_loop) {
                        self.fail(e, event_loop);
                        return;
                    }
                    if !state.shown {
                        state.ctx.window_target().window.set_visible(true);
                        state.shown = true;
                        state.ctx.request_redraw();
                    }
                    if state.ctx.exit {
                        event_loop.exit();
                    }
                }
            }
            Err(e) => self.fail(format!("app init: {e}"), event_loop),
        }
    }

    fn fail(&mut self, e: String, event_loop: &dyn ActiveEventLoop) {
        log::error!("init failed: {e}");
        #[cfg(target_os = "android")]
        if let Some(path) = &self.crash_log_path {
            let _ = std::fs::write(path, format!("init failed: {e}\n"));
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        self.init_error.set(Some(e));
        event_loop.exit();
    }

    fn advance(
        state: &mut State<G>,
        cfg: &Config,
        event_loop: &dyn ActiveEventLoop,
        presented: bool,
    ) {
        let now = Instant::now();
        let raw_dt = (now - state.last).as_secs_f32();
        let vsync = matches!(
            state.ctx.window_target().surface_config.present_mode,
            wgpu::PresentMode::AutoVsync | wgpu::PresentMode::Fifo | wgpu::PresentMode::FifoRelaxed
        );
        let real_dt = pace_dt(
            raw_dt,
            cfg.max_dt,
            matches!(cfg.redraw, RedrawMode::OnDemand),
            state.was_idle,
            vsync && presented,
            state.ctx.known_refresh_period(),
        );
        state.last = now;
        state.ctx.elapsed = (now - state.start).as_secs_f32();
        state.ctx.with_event_loop(event_loop, |ctx| {
            crate::advance_timestep(
                &mut state.game,
                ctx,
                cfg.timestep,
                &mut state.accumulator,
                real_dt,
            );
        });
    }

    fn tick(
        state: &mut State<G>,
        cfg: &Config,
        event_loop: &dyn ActiveEventLoop,
    ) -> Result<(), String> {
        // Acquire the swapchain texture before sampling frame time and running
        // `update`, so any VSync wait in `get_current_texture` happens before
        // `dt` is measured rather than injecting jitter between `update` and `present`.
        let mut frame_retry = false;
        let acquired = if !state.minimized {
            {
                let device = &state.ctx.device;
                let wt = match &mut state.ctx.target {
                    CtxTarget::Window(w) => w,
                    #[cfg(not(target_arch = "wasm32"))]
                    CtxTarget::Headless(_) => unreachable!(),
                };
                if wt.surface_dirty {
                    if let Some(surface) = &wt.surface {
                        let size = wt.window.surface_size();
                        if size.width > 0 && size.height > 0 {
                            wt.surface_config.width = size.width;
                            wt.surface_config.height = size.height;
                        }
                        surface.configure(device, &wt.surface_config);
                        wt.surface_dirty = false;
                    }
                }
            }
            match state
                .ctx
                .window_target()
                .surface
                .as_ref()
                .map(|s| s.get_current_texture())
            {
                None => None,
                Some(wgpu::CurrentSurfaceTexture::Success(frame)) => Some(frame),
                Some(wgpu::CurrentSurfaceTexture::Suboptimal(frame)) => {
                    state.ctx.window_target_mut().surface_dirty = true;
                    Some(frame)
                }
                Some(wgpu::CurrentSurfaceTexture::Outdated) => {
                    state.ctx.window_target_mut().surface_dirty = true;
                    frame_retry = true;
                    None
                }
                Some(wgpu::CurrentSurfaceTexture::Lost) => {
                    #[cfg(target_os = "android")]
                    {
                        state.ctx.window_target_mut().surface = None;
                        state.attach_surface()?;
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        state.ctx.window_target_mut().surface_dirty = true;
                    }
                    frame_retry = true;
                    None
                }
                Some(wgpu::CurrentSurfaceTexture::Occluded) => None,
                Some(wgpu::CurrentSurfaceTexture::Timeout) => {
                    frame_retry = true;
                    None
                }
                Some(wgpu::CurrentSurfaceTexture::Validation) => {
                    #[cfg(target_os = "android")]
                    return Err("Android surface validation failed".into());
                    #[cfg(not(target_os = "android"))]
                    {
                        log::warn!("dropped frame: surface validation error");
                        None
                    }
                }
            }
        } else {
            None
        };

        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        let tick_start = Instant::now();
        #[cfg(target_os = "android")]
        state.refresh_mobile_viewport();
        let _ = state.ctx.take_redraw_requested();
        Self::advance(state, cfg, event_loop, acquired.is_some());
        if state.ctx.exit {
            drop(acquired);
            return Ok(());
        }

        if let Some(frame) = acquired {
            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(state.ctx.surface_format),
                ..Default::default()
            });
            state.ctx.with_event_loop(event_loop, |ctx| state.game.frame(ctx, &view));
            state.ctx.window_target().window.pre_present_notify();
            state.ctx.queue.present(frame);
            #[cfg(target_arch = "wasm32")]
            if state.ctx.frame_index == 0 {
                if let (Some(window), Ok(event)) =
                    (web_sys::window(), web_sys::Event::new("chad-ready"))
                {
                    let _ = window.dispatch_event(&event);
                }
            }
            state.ctx.frame_index += 1;
            if !state.shown {
                state.ctx.window_target().window.set_visible(true);
                state.shown = true;
            }
        }

        // Hybrid sleep/spin limiter on desktop; browser rAF / Android Choreographer pace others.
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        if let Some(cap) = cfg.max_fps {
            let target = tick_start + Duration::from_secs_f32(1.0 / cap.max(1) as f32);
            let remaining = target.duration_since(Instant::now());
            let sleep_overhead = Duration::from_micros(500);
            let min_useful_sleep = Duration::from_micros(500);
            let just_go = Duration::from_micros(100);
            if remaining > sleep_overhead + min_useful_sleep {
                std::thread::sleep(remaining - sleep_overhead);
            }
            while target.duration_since(Instant::now()) > just_go {
                std::hint::spin_loop();
            }
        }
        if !state.ctx.exit
            && !state.minimized
            && (matches!(cfg.redraw, RedrawMode::Continuous) || frame_retry)
        {
            state.ctx.request_redraw();
        }
        state.was_idle = !state.ctx.take_redraw_requested();
        Ok(())
    }
}

impl<G: ChadApp + 'static> ApplicationHandler for Runner<G> {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        #[cfg_attr(not(target_os = "android"), allow(unused_variables))]
        if let Some(state) = &mut self.state {
            #[cfg(target_os = "android")]
            if state.ctx.window_target().surface.is_none() {
                if let Err(error) = state.attach_surface() {
                    self.fail(error, event_loop);
                    return;
                }
                state.ctx.with_event_loop(event_loop, |ctx| state.game.resumed(ctx));
                if state.ctx.exit {
                    event_loop.exit();
                } else {
                    state.ctx.request_redraw();
                }
            }
            return;
        }

        #[cfg(target_arch = "wasm32")]
        {
            if self.init_started {
                return;
            }
            self.init_started = true;
        }

        #[allow(unused_mut)]
        let mut attrs = WindowAttributes::default();
        #[cfg(not(target_os = "android"))]
        {
            attrs = attrs
                .with_title(&self.config.title)
                .with_surface_size(crate::winit::dpi::LogicalSize::new(
                    self.config.size.0,
                    self.config.size.1,
                ))
                .with_resizable(self.config.resizable);
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        {
            attrs = attrs.with_visible(false);
            if let Some(icon) = &self.config.icon {
                match crate::winit::icon::RgbaIcon::new(
                    icon.rgba.clone(),
                    icon.width,
                    icon.height,
                ) {
                    Ok(icon) => attrs = attrs.with_window_icon(Some(icon.into())),
                    Err(e) => log::warn!("window icon rejected: {e}"),
                }
            }
        }
        let window: Arc<dyn Window> = match event_loop.create_window(attrs) {
            Ok(w) => Arc::from(w),
            Err(e) => return self.fail(format!("create_window: {e}"), event_loop),
        };
        #[cfg(target_arch = "wasm32")]
        {
            use crate::winit::platform::web::WindowExtWeb;
            let Some(canvas) = window.as_ref().canvas() else {
                return self.fail("window has no canvas".into(), event_loop);
            };
            let _ = canvas.style().set_property("width", "100%");
            let _ = canvas.style().set_property("height", "100%");
            let Some(body) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.body())
            else {
                return self.fail("no document body".into(), event_loop);
            };
            if body.append_child(&canvas).is_err() {
                return self.fail("failed to append canvas to body".into(), event_loop);
            }
        }

        let proxy = event_loop.create_proxy();
        let opts = GpuOptions {
            power_preference: self.config.power_preference,
            features: self.config.device_features,
            limits: self.config.device_limits.clone(),
            present_mode: self.config.initial_present_mode(),
            desired_maximum_frame_latency: self.config.desired_maximum_frame_latency,
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            #[cfg(target_os = "android")]
            let files_dir = event_loop.files_dir().to_path_buf();
            #[cfg(target_os = "android")]
            if let Some(configured) = self.config.crash_log.as_ref() {
                let path = if configured.is_relative() {
                    files_dir.join(configured)
                } else {
                    configured.clone()
                };
                self.crash_log_path = Some(path.clone());
                static HOOK_ONCE: std::sync::Once = std::sync::Once::new();
                HOOK_ONCE.call_once(|| {
                    let prev = std::panic::take_hook();
                    std::panic::set_hook(Box::new(move |info| {
                        let backtrace = std::backtrace::Backtrace::force_capture();
                        let report = format!("{info}\n\nbacktrace:\n{backtrace}\n");
                        log::error!("{report}");
                        let _ = std::fs::write(&path, report);
                        prev(info);
                    }));
                });
            }
            match pollster::block_on(build_ctx(
                opts,
                window,
                proxy,
                #[cfg(target_os = "android")]
                files_dir,
            )) {
                Ok(built) => self.finish_init(built, event_loop),
                Err(e) => self.fail(e, event_loop),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let slot = self.pending_gpu.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = build_ctx(opts, window, proxy.clone()).await;
                slot.set(Some(result));
                proxy.wake_up();
            });
        }
    }

    fn destroy_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if let Some(state) = &mut self.state {
            let Some(surface) = state.ctx.window_target_mut().surface.take() else {
                return;
            };
            drop(surface);
            state.was_idle = true;
            state.ctx.elapsed = (Instant::now() - state.start).as_secs_f32();
            state.ctx.dt = 0.0;
            state.ctx.focused = false;
            state.ctx.with_event_loop(event_loop, |ctx| state.game.suspended(ctx));
            log::info!("surface suspended");
            if state.ctx.exit {
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(state) = &mut self.state else { return };
        state.ctx.elapsed = (Instant::now() - state.start).as_secs_f32();
        match &event {
            WindowEvent::Focused(focused) => {
                state.ctx.focused = *focused;
                #[cfg(target_os = "android")]
                {
                    state.last = Instant::now();
                    state.ctx.dt = 0.0;
                }
            }
            WindowEvent::SurfaceResized(size) => {
                state.minimized = size.width == 0 || size.height == 0;
                if !state.minimized {
                    {
                        #[cfg(target_os = "android")]
                        let device = &state.ctx.device;
                        let wt = match &mut state.ctx.target {
                            CtxTarget::Window(w) => w,
                            #[cfg(not(target_arch = "wasm32"))]
                            CtxTarget::Headless(_) => unreachable!(),
                        };
                        wt.surface_config.width = size.width;
                        wt.surface_config.height = size.height;
                        wt.surface_dirty = true;
                        #[cfg(target_os = "android")]
                        if let Some(surface) = &wt.surface {
                            surface.configure(device, &wt.surface_config);
                            wt.surface_dirty = false;
                        }
                    }
                    #[cfg(target_os = "android")]
                    state.refresh_mobile_viewport();
                    state.ctx.request_redraw();
                }
            }
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                state.ctx.refresh_monitor_period();
            }
            WindowEvent::RedrawRequested => {
                let wt = state.ctx.window_target();
                if wt.surface.is_none() {
                    return;
                }
                let size = wt.window.surface_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                if let Err(e) = Self::tick(state, &self.config, event_loop) {
                    self.fail(e, event_loop);
                    return;
                }
                if state.ctx.exit {
                    event_loop.exit();
                }
                return;
            }
            _ => {}
        }
        state.ctx.with_event_loop(event_loop, |ctx| state.game.event(ctx, &event));
        if state.ctx.exit {
            event_loop.exit();
        }
    }

    fn device_event(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        _device_id: Option<DeviceId>,
        event: DeviceEvent,
    ) {
        let Some(state) = &mut self.state else { return };
        state.ctx.with_event_loop(event_loop, |ctx| state.game.device_event(ctx, &event));
        if state.ctx.exit {
            event_loop.exit();
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_variables))]
    fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
        #[cfg(target_arch = "wasm32")]
        if self.state.is_none() {
            if let Some(result) = self.pending_gpu.take() {
                match result {
                    Ok(built) => self.finish_init(built, event_loop),
                    Err(e) => self.fail(e, event_loop),
                }
            }
            return;
        }
        if let Some(state) = &self.state {
            if state.ctx.window_target().surface.is_some() {
                state.ctx.request_redraw();
            }
        }
    }

    #[cfg(target_os = "android")]
    fn text_input_request(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        _window_id: WindowId,
        session_id: TextInputSessionId,
        request: TextInputRequest,
    ) -> TextInputResponse {
        let Some(state) = &mut self.state else {
            return TextInputResponse::Unsupported;
        };
        let response = state
            .ctx
            .with_event_loop(event_loop, |ctx| state.game.text_input_request(ctx, session_id, request));
        if state.ctx.exit {
            event_loop.exit();
        }
        response
    }

    #[cfg(target_os = "android")]
    fn back_requested(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        _window_id: WindowId,
    ) -> BackResponse {
        let Some(state) = &mut self.state else {
            return BackResponse::SystemDefault;
        };
        let handled = state.ctx.with_event_loop(event_loop, |ctx| state.game.back_requested(ctx));
        if state.ctx.exit {
            event_loop.exit();
        }
        if handled {
            BackResponse::Handled
        } else {
            BackResponse::SystemDefault
        }
    }

    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        {
            let Some(state) = &mut self.state else { return };
            if state.minimized && self.config.update_while_minimized {
                Self::advance(state, &self.config, event_loop, false);
                if state.ctx.exit {
                    event_loop.exit();
                    return;
                }
                let step = match self.config.timestep {
                    Timestep::Fixed { hz, .. } => 1.0 / hz.max(1) as f32,
                    Timestep::Variable => 1.0 / 60.0,
                };
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    std::time::Instant::now() + Duration::from_secs_f32(step),
                ));
                return;
            }
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }
}

pub(crate) fn pace_dt(
    raw_dt: f32,
    max_dt: f32,
    on_demand: bool,
    was_idle: bool,
    vsync_presented: bool,
    known_refresh_period: Option<f32>,
) -> f32 {
    if on_demand && was_idle {
        return known_refresh_period.unwrap_or(1.0 / 60.0).min(max_dt);
    }
    if on_demand
        && vsync_presented
        && let Some(period) = known_refresh_period
    {
        return raw_dt.max(period).min(max_dt);
    }
    raw_dt.clamp(0.0, max_dt)
}

#[cfg(test)]
mod tests {
    use super::pace_dt;
    use crate::{Config, WheelScroll};

    #[test]
    fn default_config_is_double_buffered() {
        assert_eq!(Config::default().desired_maximum_frame_latency, 1);
    }

    #[test]
    fn on_demand_vsync_scroll_is_monotonic_across_all_vsync_phases() {
        for hz in [60.0f32, 144.0] {
            let period = 1.0 / hz;
            for phase_frac in [0.05f32, 0.45, 0.78, 0.95] {
                let mut wheel = WheelScroll::default();
                let mut value = wheel.scroll(0.0, 5000.0, 144.0, false);
                assert_eq!(value, 0.0);

                // Frame 1 wakes from a 2s idle pause; Frame 2 unblocks at VSync #1 after (1 - phase) * period.
                let mut deltas = Vec::new();
                let mut was_idle = true;
                for frame in 0..10 {
                    let raw_dt = if frame == 0 {
                        2.0
                    } else if frame == 1 {
                        (1.0 - phase_frac) * period
                    } else {
                        period
                    };
                    let dt = pace_dt(raw_dt, 0.1, true, was_idle, true, Some(period));
                    was_idle = false;
                    let next = wheel.advance(value, 5000.0, dt, 1.0);
                    deltas.push(next - value);
                    value = next;
                    if !wheel.active() {
                        break;
                    }
                }
                assert!(deltas[0] > 10.0, "frame 1 must move immediately on VSync #1");
                for pair in deltas.windows(2) {
                    assert!(
                        pair[0] >= pair[1] - 0.01,
                        "expected strictly non-increasing velocity curve at {hz}Hz phase={phase_frac}, got {deltas:?}"
                    );
                }
            }
        }
    }
}
