//! Soft springs for everything that moves: a value chases its target with a little give and
//! settles in about 300 ms, so motion feels physical rather than timed.

use std::time::Instant;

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
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Spring { value, velocity: 0.0, target: value, last: None }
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
        let dt = self.last.map_or(1.0 / 60.0, |l| now.duration_since(l).as_secs_f32()).min(0.1);
        self.last = Some(now);
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let force = STIFFNESS * (self.target - self.value) - DAMPING * self.velocity;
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
}
