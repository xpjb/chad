use std::path::PathBuf;

#[derive(Clone, Copy)]
pub enum Timestep {
    /// `update` once per frame, `ctx.dt` = real frame time (clamped to `max_dt`).
    Variable,
    /// Fix-your-timestep accumulator: `update` 0..`max_updates_per_frame` times
    /// per frame at a constant `1/hz` step; `ctx.alpha()` for render interpolation.
    /// `max_updates_per_frame` clamps the accumulator (death-spiral guard).
    Fixed { hz: u32, max_updates_per_frame: u32 },
}

#[derive(Clone, Copy)]
pub enum RedrawMode {
    /// Redraw continuously (games). vsync/`max_fps` set the pace.
    Continuous,
    /// Redraw only on `ctx.request_redraw()` or `Waker::wake()` (tools).
    OnDemand,
}

/// Window icon as raw RGBA8 pixels (no image-decoding dependency here; decode
/// however you like, or embed raw bytes).
pub struct AppIcon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub struct Config {
    pub title: String,
    /// Initial surface size in logical pixels on desktop/web, physical pixels
    /// in headless mode. Ignored on Android.
    pub size: (u32, u32),
    pub resizable: bool,
    pub icon: Option<AppIcon>,

    /// Maps to `PresentMode::AutoVsync` / `AutoNoVsync`. Toggle at runtime via
    /// `ctx.set_vsync`. Ignored if `present_mode` is set.
    pub vsync: bool,
    /// Exact present mode override for those who know what they want.
    pub present_mode: Option<wgpu::PresentMode>,
    /// Desired maximum number of monitor refreshes between acquiring a surface
    /// texture and presenting it. `1` (double-buffered) minimizes input-to-photon
    /// latency; `2` allows CPU/GPU overlap (triple buffering) at +1 frame latency.
    pub desired_maximum_frame_latency: u32,
    /// Hybrid sleep/spin frame limiter on desktop; mostly for vsync-off, menus, and battery.
    pub max_fps: Option<u32>,
    pub timestep: Timestep,
    pub redraw: RedrawMode,
    /// Largest dt the app will observe (debugger pauses, lid closes, stalls). Seconds.
    pub max_dt: f32,

    pub power_preference: wgpu::PowerPreference,
    /// Configurable so an app needing e.g. push constants doesn't fork the runner.
    pub device_features: wgpu::Features,
    pub device_limits: wgpu::Limits,

    /// Crash-log path on desktop and Android (`None` disables the panic hook).
    /// Relative paths resolve against `files_dir` on Android. Ignored on Web.
    pub crash_log: Option<PathBuf>,
    /// Install the default logger: `env_logger` on native/Android, `console_log` on Web.
    pub init_logging: bool,
    /// Keep `update` ticking on a timer while minimized on desktop.
    pub update_while_minimized: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            title: "chad".into(),
            size: (1280, 720),
            resizable: true,
            icon: None,
            vsync: true,
            present_mode: None,
            desired_maximum_frame_latency: 1,
            max_fps: None,
            timestep: Timestep::Variable,
            redraw: RedrawMode::Continuous,
            max_dt: 0.1,
            power_preference: wgpu::PowerPreference::HighPerformance,
            device_features: wgpu::Features::empty(),
            #[cfg(target_os = "android")]
            device_limits: wgpu::Limits::downlevel_defaults(),
            #[cfg(not(target_os = "android"))]
            device_limits: wgpu::Limits::default(),
            crash_log: Some("crash.log".into()),
            init_logging: true,
            update_while_minimized: false,
        }
    }
}

impl Config {
    pub(crate) fn initial_present_mode(&self) -> wgpu::PresentMode {
        self.present_mode.unwrap_or(if self.vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        })
    }
}
