//! AOSP OverScroller spline fling + timestamped velocity estimator,
//! plus canonical desktop/web wheel classification and 1-pole discrete wheel smoothing.

use crate::winit::event::MouseScrollDelta;
use std::{sync::OnceLock, time::Duration};
use web_time::Instant;

/// Classifies discrete mouse-wheel notches vs precision touchpad / high-resolution
/// wheel streams. Returns physical-pixel scroll-offset deltas `(dx, dy, precise)`
/// where positive `dy` scrolls down (increases `scroll_y`) and positive `dx` scrolls right.
#[derive(Default)]
pub struct WheelDecoder {
    precision: Option<Instant>,
}

impl WheelDecoder {
    const PRECISION_WINDOW: Duration = Duration::from_millis(400);

    pub fn decode(
        &mut self,
        delta: &MouseScrollDelta,
        scale: f32,
        dpr: f32,
        now: Instant,
    ) -> (f32, f32, bool) {
        let in_burst = self
            .precision
            .is_some_and(|last| now.saturating_duration_since(last) < Self::PRECISION_WINDOW);
        let fractional = |v: f32| (v - v.round()).abs() > 0.001;
        let (dx, dy, precise) = match *delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let is_precise =
                    fractional(x) || fractional(y) || (x != 0.0 && y != 0.0) || in_burst;
                (-x * 48.0 * scale, -y * 48.0 * scale, is_precise)
            }
            MouseScrollDelta::PixelDelta(p) => {
                let px = -p.x as f32;
                let py = -p.y as f32;
                let is_precise = if cfg!(target_arch = "wasm32") {
                    if in_burst || px.abs() > 0.01 {
                        true
                    } else {
                        let ly = (py / dpr.max(0.5)).abs();
                        let rounded = ly.round() as i32;
                        let looks_like_notch = ly >= 48.0
                            && (ly - ly.round()).abs() < 0.02
                            && (rounded % 10 == 0 || rounded % 12 == 0 || rounded == 53);
                        !looks_like_notch
                    }
                } else {
                    true
                };
                (px, py, is_precise)
            }
            _ => (0.0, 0.0, false),
        };
        if precise {
            self.precision = Some(now);
        }
        (dx, dy, precise)
    }
}

/// One-axis discrete mouse-wheel smoother driven by `ctx.dt`.
///
/// Precision streams pass straight through without synthetic momentum. Discrete wheel
/// notches accumulate onto a target and decay with a crisp 32 ms 1-pole exponential
/// without resetting any clock when additional notches arrive mid-flight.
#[derive(Default, Clone, Copy, Debug)]
pub struct WheelScroll {
    target: Option<f32>,
}

impl WheelScroll {
    const TAU_SECS: f32 = 0.032;

    pub fn active(&self) -> bool {
        self.target.is_some()
    }

    pub fn target(&self) -> Option<f32> {
        self.target
    }

    pub fn stop(&mut self) {
        self.target = None;
    }

    pub fn shift(&mut self, delta: f32, max: f32) {
        if let Some(target) = &mut self.target {
            *target = (*target + delta).clamp(0.0, max.max(0.0));
        }
    }

    pub fn scroll(&mut self, value: f32, max: f32, amount: f32, precise: bool) -> f32 {
        if !amount.is_finite() || amount == 0.0 {
            return value;
        }
        let max = max.max(0.0);
        if precise {
            self.target = None;
            return (value + amount).clamp(0.0, max);
        }
        let current_target = self.target.unwrap_or(value);
        let base = if (current_target - value) * amount < 0.0 {
            value
        } else {
            current_target
        };
        let next_target = (base + amount).clamp(0.0, max);
        self.target = (next_target != value).then_some(next_target);
        value
    }

    pub fn advance(&mut self, value: f32, max: f32, dt: f32, scale: f32) -> f32 {
        let Some(target) = self.target else {
            return value;
        };
        let target = target.clamp(0.0, max.max(0.0));
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let mut next = value + (target - value) * -(-dt / Self::TAU_SECS).exp_m1();
        let settled = (target - next).abs() < 0.25 * scale.max(0.5);
        if settled {
            next = target;
        }
        self.target = (!settled).then_some(target);
        next
    }
}

const FLING_FRICTION: f32 = 0.010;
const FLING_INFLEXION: f32 = 0.35;
const FLING_SAMPLES: usize = 100;

struct SplineFling {
    started: Instant,
    duration: f32,
    distance: f32,
    previous: f32,
}

impl SplineFling {
    fn new(velocity: f32, density: f32, started: Instant) -> Option<Self> {
        let density = density.max(0.5);
        let physical = 9.806_65 * 39.37 * density * 160.0 * 0.84;
        let deceleration_rate = 0.78_f32.ln() / 0.9_f32.ln();
        let deceleration = (FLING_INFLEXION * velocity.abs() / (FLING_FRICTION * physical)).ln();
        let rate_minus_one = deceleration_rate - 1.0;
        let duration = (deceleration / rate_minus_one).exp();
        let distance = FLING_FRICTION
            * physical
            * (deceleration_rate / rate_minus_one * deceleration).exp()
            * velocity.signum();
        (duration.is_finite() && duration > 0.0 && distance.is_finite()).then_some(Self {
            started,
            duration,
            distance,
            previous: 0.0,
        })
    }

    fn step(&mut self, now: Instant) -> (f32, bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let progress = (elapsed / self.duration).clamp(0.0, 1.0);
        let current = spline_position(progress) * self.distance;
        let delta = current - self.previous;
        self.previous = current;
        (delta, progress >= 1.0)
    }
}

/// One-dimensional inertial scrolling estimated from timestamped pointer samples.
pub struct KineticScroll<T> {
    target: Option<T>,
    touch_id: Option<u64>,
    samples: Vec<(Duration, f32)>,
    fling: Option<SplineFling>,
}

impl<T> Default for KineticScroll<T> {
    fn default() -> Self {
        Self {
            target: None,
            touch_id: None,
            samples: Vec::new(),
            fling: None,
        }
    }
}

impl<T: Copy> KineticScroll<T> {
    pub fn begin(&mut self, target: T, touch_id: u64, position: f32, time: Option<Duration>) {
        self.target = Some(target);
        self.touch_id = Some(touch_id);
        self.samples.clear();
        self.fling = None;
        self.sample(touch_id, position, time);
    }

    pub fn sample(&mut self, touch_id: u64, position: f32, time: Option<Duration>) {
        if self.touch_id != Some(touch_id) {
            return;
        }
        let Some(time) = time else { return };
        if let Some(&(last_time, last_pos)) = self.samples.last() {
            if last_time > time {
                return;
            }
            if time.saturating_sub(last_time) > Duration::from_millis(40) {
                self.samples.clear();
                if (position - last_pos).abs() > 0.5 {
                    self.samples.push((last_time, last_pos));
                }
            }
        }
        if self.samples.last().is_some_and(|(last, _)| *last == time) {
            if let Some(last) = self.samples.last_mut() {
                last.1 = position;
            }
        } else {
            self.samples.push((time, position));
        }
        let cutoff = time.saturating_sub(Duration::from_millis(120));
        let keep_from = self
            .samples
            .iter()
            .position(|(sample_time, _)| *sample_time >= cutoff)
            .unwrap_or(self.samples.len().saturating_sub(1));
        if keep_from > 0 {
            self.samples.drain(..keep_from);
        }
    }

    pub fn release(
        &mut self,
        touch_id: u64,
        fling: bool,
        position: f32,
        time: Option<Duration>,
        density: f32,
        now: Instant,
    ) -> bool {
        if self.touch_id != Some(touch_id) || !fling {
            self.cancel();
            return false;
        }
        if let (Some(time), Some(&(last_time, last_pos))) = (time, self.samples.last()) {
            if time.saturating_sub(last_time) > Duration::from_millis(80) {
                self.cancel();
                return false;
            }
            if (position - last_pos).abs() > 0.5 {
                self.sample(touch_id, position, Some(time));
            }
        } else {
            self.sample(touch_id, position, time);
        }
        let Some(finger_velocity) = estimated_velocity(&self.samples) else {
            self.cancel();
            return false;
        };
        let minimum = 50.0 * density.max(0.5);
        let velocity = -finger_velocity;
        if velocity.abs() < minimum {
            self.cancel();
            return false;
        }
        self.fling = SplineFling::new(velocity, density, now);
        self.samples.clear();
        if self.fling.is_none() {
            self.cancel();
            return false;
        }
        true
    }

    pub fn step(&mut self, now: Instant) -> Option<(T, f32)> {
        let target = self.target?;
        let (delta, finished) = self.fling.as_mut()?.step(now);
        if finished {
            self.target = None;
            self.touch_id = None;
            self.fling = None;
        }
        Some((target, delta))
    }

    pub fn cancel(&mut self) {
        self.target = None;
        self.touch_id = None;
        self.samples.clear();
        self.fling = None;
    }

    pub fn is_active(&self) -> bool {
        self.fling.is_some()
    }
}

fn estimated_velocity(samples: &[(Duration, f32)]) -> Option<f32> {
    if samples.len() < 2 {
        return None;
    }
    let origin = samples[0].0;
    let elapsed = samples.last()?.0.checked_sub(origin)?.as_secs_f64();
    if elapsed < 0.008 {
        return None;
    }
    let count = samples.len() as f64;
    let (sum_t, sum_y) = samples.iter().fold((0.0, 0.0), |(sum_t, sum_y), (time, y)| {
        (
            sum_t + time.saturating_sub(origin).as_secs_f64(),
            sum_y + *y as f64,
        )
    });
    let (mean_t, mean_y) = (sum_t / count, sum_y / count);
    let (covariance, variance) = samples.iter().fold(
        (0.0, 0.0),
        |(covariance, variance), (time, y)| {
            let t = time.saturating_sub(origin).as_secs_f64() - mean_t;
            let y = *y as f64 - mean_y;
            (covariance + t * y, variance + t * t)
        },
    );
    (variance > f64::EPSILON)
        .then_some((covariance / variance) as f32)
        .filter(|velocity| velocity.is_finite())
}

fn spline_position(progress: f32) -> f32 {
    static POSITIONS: OnceLock<[f32; FLING_SAMPLES + 1]> = OnceLock::new();
    let positions = POSITIONS.get_or_init(|| {
        let (start_tension, end_tension) = (0.5, 1.0);
        let p1 = start_tension * FLING_INFLEXION;
        let p2 = 1.0 - end_tension * (1.0 - FLING_INFLEXION);
        let mut positions = [0.0; FLING_SAMPLES + 1];
        let mut minimum = 0.0;
        for (index, position) in positions.iter_mut().take(FLING_SAMPLES).enumerate() {
            let alpha = index as f32 / FLING_SAMPLES as f32;
            let mut maximum = 1.0;
            let (x, coefficient) = loop {
                let x = minimum + (maximum - minimum) / 2.0;
                let coefficient = 3.0 * x * (1.0 - x);
                let value = coefficient * ((1.0 - x) * p1 + x * p2) + x * x * x;
                if (value - alpha).abs() < 0.000_01 {
                    break (x, coefficient);
                }
                if value > alpha {
                    maximum = x;
                } else {
                    minimum = x;
                }
            };
            *position = coefficient * ((1.0 - x) * start_tension + x) + x * x * x;
        }
        positions[FLING_SAMPLES] = 1.0;
        positions
    });
    let progress = progress.clamp(0.0, 1.0);
    let scaled = progress * FLING_SAMPLES as f32;
    let index = scaled.floor() as usize;
    if index >= FLING_SAMPLES {
        return 1.0;
    }
    let lower = index as f32 / FLING_SAMPLES as f32;
    let upper = (index + 1) as f32 / FLING_SAMPLES as f32;
    positions[index]
        + (progress - lower) / (upper - lower) * (positions[index + 1] - positions[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamped_samples_start_release_momentum() {
        let started = Instant::now();
        let mut scroll = KineticScroll::default();
        scroll.begin(7, 3, 100.0, Some(Duration::from_millis(1_000)));
        scroll.sample(3, 70.0, Some(Duration::from_millis(1_020)));
        assert!(scroll.release(3, true, 40.0, Some(Duration::from_millis(1_040)), 1.0, started));
        let (target, delta) = scroll.step(started + Duration::from_millis(16)).unwrap();
        assert_eq!(target, 7);
        assert!(delta > 0.0);
        let _ = scroll.step(started + Duration::from_secs(10));
        assert!(!scroll.is_active());
    }

    #[test]
    fn non_scroll_release_discards_timestamped_velocity() {
        let started = Instant::now();
        let mut scroll = KineticScroll::default();
        scroll.begin(7, 3, 100.0, Some(Duration::from_millis(1_000)));
        scroll.sample(3, 40.0, Some(Duration::from_millis(1_040)));
        assert!(!scroll.release(3, false, 40.0, Some(Duration::from_millis(1_040)), 1.0, started));
        assert!(!scroll.is_active());
    }

    #[test]
    fn velocity_regression_uses_historical_sample_times() {
        let samples = [
            (Duration::from_millis(100), 90.0),
            (Duration::from_millis(110), 80.0),
            (Duration::from_millis(120), 70.0),
        ];
        let velocity = estimated_velocity(&samples).unwrap();
        assert!((velocity + 1_000.0).abs() < 0.1);
    }

    #[test]
    fn pause_before_lift_cancels_fling_and_pause_before_flick_resets_stale_samples() {
        let started = Instant::now();
        let mut paused = KineticScroll::default();
        paused.begin(1, 1, 200.0, Some(Duration::from_millis(1_000)));
        paused.sample(1, 100.0, Some(Duration::from_millis(1_020)));
        assert!(!paused.release(1, true, 100.0, Some(Duration::from_millis(1_120)), 1.0, started));

        let mut flick = KineticScroll::default();
        flick.begin(1, 2, 500.0, Some(Duration::from_millis(1_000)));
        flick.sample(2, 500.0, Some(Duration::from_millis(1_060)));
        flick.sample(2, 420.0, Some(Duration::from_millis(1_076)));
        flick.sample(2, 340.0, Some(Duration::from_millis(1_092)));
        assert!(flick.release(2, true, 340.0, Some(Duration::from_millis(1_100)), 1.0, started));
        let (_, delta) = flick.step(started + Duration::from_millis(16)).unwrap();
        assert!(delta > 40.0, "expected strong initial fling delta, got {delta}");
    }

    #[test]
    fn wheel_scroll_accumulates_without_dip_and_interrupts_on_reversal() {
        let mut wheel = WheelScroll::default();
        let mut y = wheel.scroll(500.0, 2000.0, 144.0, false);
        assert_eq!(y, 500.0);
        assert_eq!(wheel.target(), Some(644.0));
        let dt = 1.0 / 60.0;
        let step1 = wheel.advance(y, 2000.0, dt, 1.0) - y;
        y += step1;
        // Adding a second notch mid-flight must accelerate, never dip.
        let y_after_input = wheel.scroll(y, 2000.0, 144.0, false);
        assert_eq!(y_after_input, y);
        assert_eq!(wheel.target(), Some(788.0));
        let step2 = wheel.advance(y, 2000.0, dt, 1.0) - y;
        assert!(step2 > step1, "expected mid-flight second notch to accelerate: step1={step1}, step2={step2}");
        y += step2;
        // Reversal discards old target and aims from current displayed position.
        wheel.scroll(y, 2000.0, -144.0, false);
        assert!((wheel.target().unwrap() - (y - 144.0)).abs() < 0.01);
        for _ in 0..30 {
            y = wheel.advance(y, 2000.0, dt, 1.0);
        }
        assert!(!wheel.active());
    }

    #[test]
    fn wheel_decoder_latches_precision_streams_for_400ms() {
        let mut dec = WheelDecoder::default();
        let t0 = Instant::now();
        let (dx, dy, precise) = dec.decode(&MouseScrollDelta::LineDelta(0.0, -1.0), 1.0, 1.0, t0);
        assert_eq!((dx, dy, precise), (0.0, 48.0, false));
        let (_, _, precise) = dec.decode(&MouseScrollDelta::LineDelta(0.0, -0.25), 1.0, 1.0, t0);
        assert!(precise);
        assert!(dec.decode(&MouseScrollDelta::LineDelta(0.0, -1.0), 1.0, 1.0, t0 + Duration::from_millis(300)).2);
        assert!(!dec.decode(&MouseScrollDelta::LineDelta(0.0, -1.0), 1.0, 1.0, t0 + Duration::from_millis(750)).2);
    }
}
