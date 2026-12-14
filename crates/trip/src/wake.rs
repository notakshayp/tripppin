//! A small, local reference matcher for a spoken wake phrase.
//!
//! Templates contain only normalized spectral features. They are deliberately small enough to
//! keep with settings and compare on the audio thread without a model or additional dependency.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

const RATE: usize = 16_000;
const FRAME: usize = 400; // 25 ms
const HOP: usize = 160; // 10 ms
const BANDS: usize = 16;
const MIN_SAMPLES: usize = RATE * 3 / 10;
const MAX_SAMPLES: usize = RATE * 3;
const MAX_TEMPLATES: usize = 8;
const MAX_FRAMES: usize = 300;
const MATCH_LIMIT: f32 = 0.48;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Templates {
    entries: Vec<Vec<[f32; BANDS]>>,
}

/// Build spectral templates from 16 kHz mono recordings, each 0.3 to 3 seconds long.
pub fn train(samples: &[Vec<i16>]) -> Result<Templates> {
    if samples.is_empty() || samples.len() > MAX_TEMPLATES {
        bail!("provide between 1 and {MAX_TEMPLATES} wake phrase recordings");
    }
    let mut entries = Vec::with_capacity(samples.len());
    for pcm in samples {
        if !(MIN_SAMPLES..=MAX_SAMPLES).contains(&pcm.len()) {
            bail!("wake phrase recordings must be 0.3 to 3 seconds at 16 kHz");
        }
        let features = spectral_features(pcm);
        if features.len() < 8 || features.len() > MAX_FRAMES {
            bail!("wake phrase recording has an unsupported duration");
        }
        entries.push(features);
    }
    Ok(Templates { entries })
}

impl Templates {
    /// Return true when the 16 kHz mono input resembles any trained recording.
    pub fn matches(&self, pcm: &[i16]) -> bool {
        if self.entries.is_empty()
            || self.entries.len() > MAX_TEMPLATES
            || !(MIN_SAMPLES..=MAX_SAMPLES).contains(&pcm.len())
        {
            return false;
        }
        let query = spectral_features(pcm);
        if query.len() < 8 || query.len() > MAX_FRAMES {
            return false;
        }
        self.entries.iter().any(|template| {
            !template.is_empty() && template.len() <= MAX_FRAMES && dtw_distance(&query, template) <= MATCH_LIMIT
        })
    }
}

fn spectral_features(pcm: &[i16]) -> Vec<[f32; BANDS]> {
    let count = 1 + (pcm.len() - FRAME) / HOP;
    let mut out = Vec::with_capacity(count);
    let mut spectrum = [0.0f32; FRAME / 2 + 1];
    // Precompute a Hann window and Goertzel coefficients once per utterance.
    let window: [f32; FRAME] =
        std::array::from_fn(|n| (0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / (FRAME - 1) as f32).cos()) / 32768.0);
    let coef: [f32; FRAME / 2 + 1] =
        std::array::from_fn(|k| 2.0 * (std::f32::consts::TAU * k as f32 / FRAME as f32).cos());
    for start in (0..=pcm.len() - FRAME).step_by(HOP) {
        let samples: [f32; FRAME] = std::array::from_fn(|i| pcm[start + i] as f32 * window[i]);
        for (k, value) in spectrum.iter_mut().enumerate() {
            let (mut x, mut y) = (0.0, 0.0);
            for &sample in &samples {
                (x, y) = (sample + coef[k] * x - y, x);
            }
            *value = (x * x + y * y - coef[k] * x * y).max(0.0).sqrt();
        }
        let mut feat = [0.0; BANDS];
        // Log-spaced groups from 80 Hz to Nyquist, with enough bins per group to tolerate pitch
        // and microphone variation. Log energy also keeps loudness changes from dominating DTW.
        for (band, value) in feat.iter_mut().enumerate() {
            let edge = |i: usize| -> usize {
                let hz = 80.0 * (8_000.0f32 / 80.0).powf(i as f32 / BANDS as f32);
                ((hz * FRAME as f32 / RATE as f32).round() as usize).max(1)
            };
            let lo = edge(band).min(FRAME / 2);
            let hi = edge(band + 1).max(lo + 1).min(FRAME / 2 + 1);
            let energy = spectrum[lo..hi].iter().map(|x| x * x).sum::<f32>() / (hi - lo) as f32;
            *value = energy.max(1e-12).ln();
        }
        // Per-frame centering removes microphone gain; scaling keeps the feature range stable.
        let mean = feat.iter().sum::<f32>() / BANDS as f32;
        let variance = feat.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / BANDS as f32;
        let scale = variance.sqrt().max(0.25);
        for value in &mut feat {
            *value = (*value - mean) / scale;
        }
        out.push(feat);
    }
    out
}

fn dtw_distance(a: &[[f32; BANDS]], b: &[[f32; BANDS]]) -> f32 {
    let (n, m) = (a.len(), b.len());
    let inf = f32::INFINITY;
    let mut prev = vec![inf; m + 1];
    let mut curr = vec![inf; m + 1];
    prev[0] = 0.0;
    let width = (m / 5).max(8);
    for i in 1..=n {
        curr.fill(inf);
        let center = (i as f32 * m as f32 / n as f32).round() as usize;
        let lo = center.saturating_sub(width).max(1);
        let hi = (center + width).min(m);
        for j in lo..=hi {
            let cost = a[i - 1].iter().zip(b[j - 1].iter()).map(|(x, y)| (x - y).abs()).sum::<f32>() / BANDS as f32;
            curr[j] = cost + prev[j].min(curr[j - 1]).min(prev[j - 1]);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m] / n.max(m) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_mix(frequencies: &[f32]) -> Vec<i16> {
        (0..RATE)
            .map(|n| {
                let t = n as f32 / RATE as f32;
                let x = frequencies
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (std::f32::consts::TAU * f * t).sin() / (i + 1) as f32)
                    .sum::<f32>()
                    / frequencies.len().max(1) as f32;
                (x * 20_000.0) as i16
            })
            .collect()
    }

    #[test]
    fn recognizes_reference_and_rejects_different_spectrum() {
        let reference = tone_mix(&[180.0, 430.0, 920.0, 2_100.0]);
        let other = tone_mix(&[210.0, 700.0, 1_500.0, 3_700.0]);
        let templates = train(std::slice::from_ref(&reference)).unwrap();
        assert!(templates.matches(&reference));
        assert!(!templates.matches(&other));
    }

    #[test]
    fn enforces_duration_and_sample_count() {
        assert!(train(&[]).is_err());
        assert!(train(&[vec![0; MIN_SAMPLES - 1]]).is_err());
        let templates = train(&[vec![0; RATE]]).unwrap();
        assert!(!templates.matches(&vec![0; MIN_SAMPLES - 1]));
    }
}
