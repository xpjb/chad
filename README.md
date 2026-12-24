# chad

A thin platform layer for games and apps on **winit + wgpu**. Not an engine.

**Desktop · WebGPU · Android (Java UI Looper + Vulkan) · Headless**

> **Re-exports winit `0.31` (via `winit-android-support`) + wgpu `30`** as `chad::winit` / `chad::wgpu` — write against those, don't add your own. See [Versioning](#versioning).

chad owns the part of every winit+wgpu project that is ugly, subtle, and
identical across projects — the event loop, window creation, GPU init
(including the async dance the browser forces), surface lifecycle, and frame
timing — and hands you raw `winit` events and raw `wgpu` types. No wrappers,
no ECS, no scenes, no assets. You implement one trait; everything else is
your code.

Windows desktop and headless contexts default to DX12. Set `WGPU_BACKEND` to
explicitly select another backend. Android remains Vulkan-only, and Web is
unchanged.

```rust
use chad::{wgpu, ChadApp, Config, Ctx};
use chad::winit::event::WindowEvent;

struct Game;

impl ChadApp for Game {
    fn event(&mut self, ctx: &mut Ctx, event: &WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            ctx.exit(); // chad never exits on its own
        }
    }
    fn update(&mut self, ctx: &mut Ctx) {
        // simulation tick; ctx.dt per the configured timestep
    }
    fn frame(&mut self, ctx: &mut Ctx, view: &wgpu::TextureView) {
        // record and submit whatever passes you like into `view`
    }
}

fn main() {
    chad::run(Config::default(), |ctx| {
        // ctx.device / ctx.queue / ctx.surface_format: build your pipelines here
        Ok(Game)
    }).unwrap();
}
```

## Headless driving & visual testing

Windowed and headless runs share the exact same `ChadApp` trait and `Ctx` type —
no separate context type, no app refactoring, and **no display server or Xvfb**.
Use `chad::Headless<G>` on native targets to initialize any app on the real GPU,
feed synthetic `winit` events or mutate app state directly, step frames, and
read back tightly packed RGBA8 pixels:

```rust
let mut app = chad::Headless::new(
    Config { size: (1280, 720), ..Default::default() },
    |ctx| Ok(Game::new(ctx)),
)?;
app.event(&WindowEvent::Focused(true)); // feed real winit events
app.resize(1600, 900);                  // resize target + deliver SurfaceResized
app.step(1.0 / 60.0);                   // run update(s) + frame into offscreen target
let rgba = app.read_rgba8()?;           // tightly packed top-to-bottom RGBA8
```

`app.app` and `app.ctx` are public, so tests can jump straight to any private
screen or state inside a `#[test]` in the app's own crate (zero extra crates or
binaries). `ctx.window()` returns `None` when headless, while `device`, `queue`,
`surface_format`, `size()`, `scale_factor()`, `dt`, `elapsed`, `frame_index`,
and `waker()` (`take_woken()`) work across both modes.

For standalone offscreen rendering without a `ChadApp`, construct `Ctx` directly
with `Ctx::headless(width, height)` (or `Ctx::headless_with_config(&config)`),
render into `ctx.headless_view().unwrap()`, and call `ctx.read_rgba8()`.

Image encoding remains consumer-owned. The examples add a local
`--screenshot <path>` path using `chad::Headless`. Regenerate every committed
example preview with `scripts/update-gallery.ps1` on Windows or
`scripts/update-gallery.sh` on Unix.

## Examples

Run an example with `cargo run --example <name>`. Click a preview to run its Web build:

| # | preview | example / focus |
|---:|---|---|
| 1 | [![Triangle](https://raw.githubusercontent.com/xpjb/chad/master/gallery/triangle.png)](https://xpjb.github.io/chad/triangle/) | [`triangle`](examples/triangle.rs) · [Web](https://xpjb.github.io/chad/triangle/)<br>Smallest complete app |
| 2 | [![Halfpipe](https://raw.githubusercontent.com/xpjb/chad/master/gallery/halfpipe.png)](https://xpjb.github.io/chad/halfpipe/) | [`halfpipe`](examples/halfpipe.rs) · [Web](https://xpjb.github.io/chad/halfpipe/)<br>Fixed 20 Hz updates and render interpolation; Space toggles smoothing |
| 3 | [![Clock](https://raw.githubusercontent.com/xpjb/chad/master/gallery/clock.png)](https://xpjb.github.io/chad/clock/) | [`clock`](examples/clock.rs) · [Web](https://xpjb.github.io/chad/clock/)<br>On-demand redraw with `Waker`, plus a procedural window icon |
| 4 | [![Sprite batch](https://raw.githubusercontent.com/xpjb/chad/master/gallery/sprite_batch.png)](https://xpjb.github.io/chad/sprite_batch/) | [`sprite_batch`](examples/sprite_batch.rs) · [Web](https://xpjb.github.io/chad/sprite_batch/)<br>Generated character texture, dynamic instances, alpha blending, one draw |
| 5 | [![Fractal flight](https://raw.githubusercontent.com/xpjb/chad/master/gallery/fractal_flight.png)](https://xpjb.github.io/chad/fractal_flight/) | [`fractal_flight`](examples/fractal_flight.rs) · [Web](https://xpjb.github.io/chad/fractal_flight/)<br>Advanced Mandelbox raymarching showcase with flight controls and collision |

## Android

Android shares the same `ChadApp`, `Ctx`, `Config`, and `winit 0.31` types as Desktop and Web,
driven by a regular Java `Activity` UI Looper instead of a `NativeActivity` worker thread.

Implement `ChadApp` and export the JNI bridge once from the Android `cdylib`:

```rust,ignore
chad::android_entry!(MyApp, chad::Config::default(), |ctx| MyApp::new(ctx));
```

Package the Java sources from `winit-android`'s `java/org/rustwindowing/winit` and name
`org.rustwindowing.winit.WinitActivity` in the manifest. The Java Activity owns lifecycle, a
`SurfaceView`, Choreographer scheduling, Back dispatch, pointer history/timestamps, keyboard
dispatch, insets, and a real `InputConnection`.

`Ctx::set_text_input` configures focus and IME options using `chad::android::TextInputConfig`;
Android synchronously calls `ChadApp::text_input_request` to read or mutate the application's
document. `Ctx::files_dir()` exposes the Activity's private persistent storage directory.

- `resumed` follows initialization and each surface recreation.
- `suspended` runs after the wgpu surface is dropped and before Java releases its Surface.
- Updates, rendering, input, and text callbacks are serialized on the Java UI thread. They must stay
  short; persistence and other blocking work belong on background workers.
- Window/platform operations are queued by Rust and applied only after the originating JNI callback
  returns, preventing same-thread nested mutable reentry.
- Presentation defaults to `AutoVsync` with a one-frame latency hint.

## What you get

- Window + full wgpu init, blocking on native, async on wasm (browsers forbid
  blocking the main thread; chad runs init as a future and calls your `init`
  when the GPU is ready)
- Surface lifecycle: resize, surface-lost recovery, minimize handling, sRGB
  view formats where the surface is non-sRGB (WebGPU), show-after-first-frame
  (no white flash)
- Unified headless driver (`chad::Headless<G>`) and standalone `Ctx::headless(w, h)` sharing the same `ChadApp` and `Ctx` — synthetic events, deterministic stepping, and RGBA8 readback with no display server or Xvfb
- Frame timing: variable dt or a fix-your-timestep accumulator
  (`Timestep::Fixed`) with interpolation alpha and a death-spiral clamp; dt is
  clamped so debugger pauses don't launch your player through a wall
- Vsync as a `Config` bool with a runtime toggle (`ctx.set_vsync`), or an
  exact `wgpu::PresentMode` if you know what you want
- `DeviceEvent` forwarding (raw mouse deltas — what a mouselook camera needs)
- Continuous or on-demand redraw, optional hybrid sleep/spin frame cap
- A payloadless `Waker` to nudge the loop from other threads (drain your own
  channels in `update`)
- Logging and panic reporting are installed by default: native panics also
  write `crash.log`; Web logs and panics go to the browser console
- `Config` exposes `wgpu` device features and limits, so needing push
  constants doesn't mean forking the runner

## What you don't get (on purpose)

The scope rule: something belongs in chad only if implementing it correctly
requires touching the event loop, window, or surface lifecycle — or is
literally identical in every game. Everything else is your code: input
mapping, audio, assets, networking, ECS, scenes, UI. If chad ever needs to
know what a "game object" is, that's a bug.

## Web

Desktop and Web use the same `ChadApp`. Keep it in `src/lib.rs`, expose one
shared `run`, and add the small browser entry point below.

```toml
# Cargo.toml
[lib]
crate-type = ["cdylib", "rlib"]

[target.'cfg(target_arch = "wasm32")'.dependencies]
wasm-bindgen = "0.2"
```

```rust
pub fn run() -> Result<(), String> {
    chad::run(Config::default(), |ctx| Ok(Game::new(ctx)))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_start() {
    run().unwrap();
}
```

The native `src/main.rs` can call the same function:

```rust
fn main() -> Result<(), String> {
    your_crate::run()
}
```

Install the target and `wasm-bindgen` CLI, then build the library and generate
the browser module. The CLI version must match the `wasm-bindgen` version in
`Cargo.lock`.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.126 --locked
cargo build --lib --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir web/pkg target/wasm32-unknown-unknown/debug/your_crate.wasm
```

Use a minimal `web/index.html`:

```html
<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>My game</title>
<style>
  html, body { margin: 0; width: 100%; height: 100%; overflow: hidden; background: #000; color: #fff; }
  canvas { display: block; }
</style>
<body>
  <script type="module">
    import init from "./pkg/your_crate.js";
    if (!navigator.gpu) {
      document.body.textContent = "This game requires WebGPU.";
    } else {
      init().catch((error) => console.error(error));
    }
  </script>
</body>
```

Serve it over HTTP—for example,
`python -m http.server 8080 --directory web`—and open
`http://localhost:8080`. chad appends its canvas to `<body>` and keeps it at
the body's size; `Config.size` is only the initial backing size. WebGPU/game
initialization continues asynchronously after the module loads. After the
first frame is presented, chad dispatches a `chad-ready` event on `window`;
loading screens can wait for it. Fatal startup errors and panics are reported
to the browser console. WebGPU only; there is no WebGL fallback.

## Versioning

Because `winit` and `wgpu` are re-exported, their major versions are part of
chad's public API: a release that bumps either is a breaking release of chad.
Currently winit 0.31 (via `winit-android-support`) and wgpu 30. Reach them
through `chad::winit` / `chad::wgpu`, never your own dep.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
