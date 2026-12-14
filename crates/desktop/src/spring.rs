//! Soft springs for everything that moves: a value chases its target with a little give and
//! settles in about 300 ms, so motion feels physical rather than timed.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

static MOTION: AtomicUsize = AtomicUsize::new(0);

/// Updated by the existing appearance watcher in each desktop app.
pub fn set_motion(mode: usize) {
    MOTION.store(mode.min(2), Ordering::Relaxed);
}

pub fn reduced() -> bool {
    MOTION.load(Ordering::Relaxed) != 0
}

/// Stiffness and damping tuned to settle in ~300 ms with a slight, soft overshoot.
const STIFFNESS: f32 = 210.0;
const DAMPING: f32 = 24.0;
/// Close enough to call it still.
const REST: f32 = 0.0015;

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    velocity: f32,
    target: f32,
    last: Option<Instant>,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Spring { value, velocity: 0.0, target: value, last: None, stiffness: STIFFNESS, damping: DAMPING }
    }

    /// A spring described the way Apple does: `response` is roughly its period in seconds,
    /// `damping` the fraction of critical damping (1 = no overshoot).
    pub fn with(value: f32, response: f32, damping: f32) -> Self {
        let k = (std::f32::consts::TAU / response.max(0.05)).powi(2);
        let c = 4.0 * std::f32::consts::PI * damping / response.max(0.05);
        Spring { stiffness: k, damping: c, ..Spring::new(value) }
    }

    /// Jumps to `v` and stays there.
    pub fn set(&mut self, v: f32) {
        (self.value, self.target, self.velocity, self.last) = (v, v, 0.0, None);
    }

    pub fn to(&mut self, target: f32) {
        if (self.target - target).abs() > f32::EPSILON {
            self.target = target;
            self.last = None;
        }
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Whether it still needs frames.
    pub fn moving(&self) -> bool {
        (self.value - self.target).abs() > REST || self.velocity.abs() > REST
    }

    /// Advances to `now` in small fixed steps (stable at any frame rate).
    pub fn tick(&mut self, now: Instant) {
        match MOTION.load(Ordering::Relaxed) {
            2 => {
                self.set(self.target);
                return;
            }
            1 => {
                // Critically damped approach. Do not carry overshoot into quick mode.
                let dt = self.last.map_or(1.0 / 60., |last| now.duration_since(last).as_secs_f32());
                self.last = Some(now);
                self.velocity = 0.;
                self.value += (self.target - self.value) * (1. - (-36. * dt).exp());
                if !self.moving() {
                    self.set(self.target);
                }
                return;
            }
            _ => {}
        }
        let dt = self.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f32()).min(0.1);
        self.last = Some(now);
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let force = self.stiffness * (self.target - self.value) - self.damping * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
            left -= h;
        }
        if !self.moving() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// UIScrollView's rubber band: `x` pixels of input past an edge show as this much movement in
/// a `d`-pixel view. It follows less the further it goes and never reaches `d`.
pub fn rubber(x: f32, d: f32) -> f32 {
    let d = d.max(1.0);
    x.signum() * (1.0 - 1.0 / (x.abs() * 0.55 / d + 1.0)) * d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn settles_in_about_300_ms_with_a_soft_overshoot() {
        let mut s = Spring::new(0.0);
        s.to(1.0);
        let start = Instant::now();
        let mut peak: f32 = 0.0;
        let mut settled_at = None;
        for i in 1..=120 {
            s.tick(start + Duration::from_millis(i * 8));
            peak = peak.max(s.value);
            if settled_at.is_none() && (s.value - 1.0).abs() < 0.02 && i > 5 {
                settled_at = Some(i * 8);
            }
        }
        let t = settled_at.unwrap();
        assert!((180..=420).contains(&t), "settled at {t} ms");
        assert!(peak > 1.0 && peak < 1.12, "overshoot {peak}");
        assert!(!s.moving());
    }

    #[test]
    fn retargeting_mid_flight_keeps_its_speed() {
        let mut s = Spring::with(0.0, 0.42, 0.86);
        s.to(1.0);
        let start = Instant::now();
        for i in 1..=10 {
            s.tick(start + Duration::from_millis(i * 8));
        }
        let (mid, v) = (s.value, s.velocity);
        assert!(mid > 0.1 && mid < 0.95 && v > 0.0);
        // Turned around: it first carries on a little, never jumps.
        s.to(0.0);
        s.tick(start + Duration::from_millis(88));
        assert!(s.value > mid - 0.05, "{} vs {mid}", s.value);
        for i in 12..=200 {
            s.tick(start + Duration::from_millis(i * 8));
        }
        assert!(!s.moving() && s.value == 0.0);
    }

    #[test]
    fn the_rubber_band_gives_less_the_further_it_goes() {
        assert_eq!(rubber(0.0, 800.0), 0.0);
        let (a, b) = (rubber(50.0, 800.0), rubber(400.0, 800.0));
        assert!(a > 20.0 && a < 50.0, "{a}");
        assert!(b < 400.0 * 0.55 && b > a);
        assert!(rubber(1e6, 800.0) < 800.0);
        assert_eq!(rubber(-50.0, 800.0), -a);
    }

    #[test]
    fn critical_damping_never_overshoots() {
        let mut s = Spring::with(1.0, 0.4, 1.0);
        s.to(0.0);
        let start = Instant::now();
        for i in 1..=200 {
            s.tick(start + Duration::from_millis(i * 8));
            assert!(s.value >= -0.001, "{}", s.value);
        }
    }
}
