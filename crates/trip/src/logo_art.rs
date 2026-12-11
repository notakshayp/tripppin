//! `trip logo --art`: the mark drawn in characters, full screen. A field of drifting glyphs; the
//! spark condenses out of it first (growing, never turning), then the ring draws itself round from
//! its left end with a bright head, the field thins away, and the finished mark idles: it breathes,
//! and every few seconds plays one of a few shows at random. Any key, click or mouse movement ends it.

use crate::logo::{BOX, RING, along, in_spark, ring_at};
use crossterm::{cursor, event, execute, queue, style, terminal};
use std::io::{self, Write};
use std::time::{Duration, Instant};

const NOISE: &[char] = &['0', '1', '<', '>', '/', '\\', '|', '{', '}', '[', ']', '#', '%', '&', '*', '+', '=', '?'];
const RAMP: &[char] = &[' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];
type Rgb = (f64, f64, f64);

/// The colours of one run: the screen, the mark's ink, faint field glyphs, the accent and its tint.
#[derive(Clone, Copy)]
struct Theme {
    bg: Rgb,
    ink: Rgb,
    dim: Rgb,
    green: Rgb,
    glow: Rgb,
}

fn rgb(hex: u32) -> Rgb {
    (f64::from(hex >> 16 & 255), f64::from(hex >> 8 & 255), f64::from(hex & 255))
}

impl Theme {
    /// From Settings -> Appearance (`appearance.json`): light or dark, and the signal colour.
    fn load() -> Theme {
        let v = std::fs::read_to_string(crate::paths::config_dir().join("appearance.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .unwrap_or_default();
        let light = v["mode"].as_str() == Some("light");
        let signal = v["signal"].as_u64().map_or(0, |i| (i as usize).min(crate::idle::SIGNALS.len() - 1));
        Theme::new(light, signal)
    }

    fn new(light: bool, signal: usize) -> Theme {
        let mut accent = crate::idle::SIGNALS[signal].1;
        // Bone vanishes on paper: the desktop uses near-black there too.
        if light && signal == 4 {
            accent = 0x121212;
        }
        // On paper a bright accent washes out: deepen it (spark green becomes about #1f6b45).
        let green = if light { mix(rgb(accent), (0.0, 0.0, 0.0), 0.55) } else { rgb(accent) };
        let (bg, ink, dim) = if light {
            (rgb(0xe6e3dc), rgb(0x121212), rgb(0x5f5c56))
        } else {
            (rgb(0x101010), rgb(0xe8e4dc), rgb(0x8f8c85))
        };
        // The tint moves away from the page: lighter on dark, deeper on paper.
        let glow = mix(green, if light { (0.0, 0.0, 0.0) } else { (255.0, 255.0, 255.0) }, 0.55);
        // Field glyphs are faint: pull the dim colour well into the background.
        Theme { bg, ink, dim: mix(bg, dim, 0.45), green, glow }
    }
}

// Timeline, in seconds.
const SPARK_IN: (f64, f64) = (0.5, 1.5);
const RING_IN: (f64, f64) = (1.3, 2.9);
const FIELD_OUT: (f64, f64) = (2.6, 3.6);
const IDLE: f64 = 3.4;

fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn span(t: f64, (a, b): (f64, f64)) -> f64 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// A cheap, stable hash: the same cell and tick always give the same number.
fn hash(a: u32, b: u32, c: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

/// What one cell of the mark holds: ring and spark coverage (0 to 1), and for the ring, how far
/// round it is (0 at the left end, 1 at the right).
#[derive(Clone, Copy, Default)]
struct Cell {
    ring: f64,
    spark: f64,
    at: f64,
}

/// Samples the finished mark into `cols` × `rows` cells, each `asp` times as tall as it is wide.
fn sample(cols: usize, rows: usize, asp: f64, spark_scale: f64) -> Vec<Cell> {
    let (bx, by, bw, bh) = BOX;
    let pad = 22.0;
    let (bx, by, bw, bh) = (bx - pad, by - pad, bw + 2.0 * pad, bh + 2.0 * pad);
    // Fit the box, keeping the mark's shape: a cell is 1 unit wide and `asp` tall.
    let unit = (bw / cols as f64).max(bh / (rows as f64 * asp));
    let (ox, oy) = (bx + bw / 2.0 - cols as f64 * unit / 2.0, by + bh / 2.0 - rows as f64 * unit * asp / 2.0);
    const SX: usize = 3;
    const SY: usize = 5;
    let n = (SX * SY) as f64;
    let (cx, cy, _, _) = RING;
    let mut out = vec![Cell::default(); cols * rows];
    for r in 0..rows {
        for c in 0..cols {
            let (mut ring, mut spark, mut at) = (0.0, 0.0, 0.0);
            for sy in 0..SY {
                for sx in 0..SX {
                    let x = ox + (c as f64 + (sx as f64 + 0.5) / SX as f64) * unit;
                    let y = oy + (r as f64 + (sy as f64 + 0.5) / SY as f64) * unit * asp;
                    if in_spark(x, y, spark_scale, 0.0) {
                        spark += 1.0;
                    } else if ring_at(x, y, 1.0).is_some() {
                        ring += 1.0;
                        at = along((x - cx).atan2(-(y - cy)).to_degrees());
                    }
                }
            }
            out[r * cols + c] = Cell { ring: ring / n, spark: spark / n, at };
        }
    }
    out
}

/// Where the spark sits, in cells.
fn centre(spark: &[Cell], cols: usize) -> (f64, f64) {
    let (mut x, mut y, mut n) = (0.0, 0.0, 0.0);
    for (i, c) in spark.iter().enumerate().filter(|(_, c)| c.spark > 0.5) {
        x += (i % cols) as f64 * c.spark;
        y += (i / cols) as f64 * c.spark;
        n += c.spark;
    }
    if n > 0.0 { (x / n, y / n) } else { (cols as f64 / 2.0, 0.0) }
}

fn ramp(cover: f64) -> char {
    RAMP[((cover.clamp(0.0, 1.0) * (RAMP.len() - 1) as f64).round() as usize).min(RAMP.len() - 1)]
}

/// The idle shows, one at a time in random order: a light runs round the ring, a ripple leaves
/// the spark, the mark scrambles and resettles, the spark flares, or a light rain falls behind.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Show {
    Sweep,
    Ripple,
    Scramble,
    Flare,
    Rain,
}
const SHOWS: [Show; 5] = [Show::Sweep, Show::Ripple, Show::Scramble, Show::Flare, Show::Rain];
/// Each show lasts this long, then the mark rests (breathing) before the next.
const SHOW_SECS: f64 = 2.6;
const CYCLE_SECS: f64 = 5.0;

/// Which show runs in idle cycle `n` (never the same twice in a row), and how far through it is (0 to 1, or more while resting).
fn show_at(idle: f64, seed: u32) -> (Show, f64) {
    let n = (idle / CYCLE_SECS) as u32;
    // Each show steps on from the last by 1 to 4 places, so it always changes.
    let mut k = (hash(seed, 0, 99) as usize) % SHOWS.len();
    for i in 1..=n {
        k = (k + 1 + (hash(seed, i, 99) as usize) % (SHOWS.len() - 1)) % SHOWS.len();
    }
    (SHOWS[k], (idle - n as f64 * CYCLE_SECS) / SHOW_SECS)
}

#[allow(non_snake_case)]
/// One frame at `t` seconds, as (glyph, colour) per cell. `asp` is a cell's height over its width.
fn frame(
    t: f64,
    (cols, rows, asp): (usize, usize, f64),
    mark: &[Cell],
    th: Theme,
    sparks: &[Vec<Cell>],
    seed: u32,
) -> Vec<(char, Rgb)> {
    let Theme { ink: INK, dim: DIM, green: GREEN, glow: GLOW, .. } = th;
    let tick = (t * 14.0) as u32;
    let field = 1.0 - span(t, FIELD_OUT);
    let field_in = span(t, (0.0, 0.5));
    let grow = ease(span(t, SPARK_IN));
    let spark = &sparks[((grow * (sparks.len() - 1) as f64).round() as usize).min(sparks.len() - 1)];
    let drawn = ease(span(t, RING_IN));
    let idle = (t - IDLE).max(0.0);
    let (show, u) = if t >= IDLE { show_at(idle, seed) } else { (Show::Sweep, 2.0) };
    let on = (0.0..1.0).contains(&u);
    let breath = 0.5 + 0.5 * (idle * std::f64::consts::TAU / 3.2).sin();
    let (scx, scy) = centre(&sparks[sparks.len() - 1], cols);
    let far = ((cols as f64).powi(2) + (rows as f64 * asp).powi(2)).sqrt();
    (0..rows * cols)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            let m = mark[i];
            let s = spark[i].spark;
            // Distance from the spark in cell widths, and the shows' light on this cell.
            let d = ((c as f64 - scx).powi(2) + ((r as f64 - scy) * asp).powi(2)).sqrt();
            let wave = |front: f64, width: f64| (1.0 - ((d - front).abs() / width)).clamp(0.0, 1.0);
            let mr = rows as f64 * asp * 0.5; // about the mark's reach from the spark
            let scramble = on && show == Show::Scramble && wave(u * mr * 1.5, 5.0) > 0.0;
            let ripple = if on && show == Show::Ripple { wave(u * far * 0.55, 2.5) * (1.0 - u * 0.7) } else { 0.0 };
            if s > 0.05 {
                let noisy = (grow < 1.0 && hash(c as u32, r as u32, tick).is_multiple_of(3)) || scramble;
                let glyph = if noisy {
                    NOISE[(hash(r as u32, c as u32, tick) as usize) % NOISE.len()]
                } else {
                    ramp(0.35 + 0.65 * s)
                };
                let flare = if on && show == Show::Flare { (1.0 - (u * 2.0 - 1.0).abs()) * 0.8 } else { 0.0 };
                let lit = if t >= IDLE { 0.25 * breath } else { 0.0 };
                return (glyph, mix(GREEN, GLOW, lit + flare + (1.0 - grow) * 0.5 + ripple));
            }
            if m.ring > 0.05 && m.at <= drawn {
                let behind = drawn - m.at;
                let head = if drawn < 1.0 { (1.0 - behind / 0.12).clamp(0.0, 1.0) } else { 0.0 };
                let swept = if on && show == Show::Sweep {
                    (1.0 - ((m.at - (u * 1.3 - 0.15)).abs() / 0.1)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let glyph = if (head > 0.6 && hash(c as u32, r as u32, tick).is_multiple_of(2)) || scramble {
                    NOISE[(hash(c as u32, r as u32, tick + 7) as usize) % NOISE.len()]
                } else if swept > 0.4 {
                    '@'
                } else {
                    ramp(0.3 + 0.7 * m.ring)
                };
                let rest = if t >= IDLE { 0.82 + 0.18 * breath } else { 1.0 };
                let base = mix(INK, GREEN, head.max(swept).max(ripple * 0.8));
                let col = mix(
                    (base.0 * rest, base.1 * rest, base.2 * rest),
                    GLOW,
                    swept * 0.6 + if scramble { 0.4 } else { 0.0 },
                );
                return (glyph, col);
            }
            // Empty space: the opening field, then whatever the idle show draws there.
            if on {
                match show {
                    Show::Ripple if ripple > 0.25 => {
                        return (if ripple > 0.7 { 'o' } else { '·' }, mix(DIM, GREEN, ripple));
                    }
                    Show::Flare => {
                        let reach = (1.0 - (u * 2.0 - 1.0).abs()) * cols as f64 * 0.22;
                        let (dx, dy) = ((c as f64 - scx).abs(), (r as f64 - scy).abs() * asp);
                        if dy < 0.6 && dx < reach {
                            return ('─', mix(GREEN, DIM, dx / reach.max(1.0)));
                        }
                        if dx < 0.6 && dy < reach * 0.6 {
                            return ('│', mix(GREEN, DIM, dy / (reach * 0.6).max(1.0)));
                        }
                    }
                    Show::Rain => {
                        // A few columns of falling glyphs, sparse and dim.
                        if hash(c as u32, seed, 5).is_multiple_of(9) {
                            let speed = 10.0 + (hash(c as u32, 3, seed) % 8) as f64;
                            let head = (u * (rows as f64 + 12.0) * speed / 12.0) % (rows as f64 + 12.0);
                            let k = head - r as f64;
                            if (0.0..8.0).contains(&k) {
                                let g = NOISE[(hash(c as u32, r as u32, tick) as usize) % NOISE.len()];
                                return (g, mix(GREEN, DIM, k / 8.0 + u * 0.4));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let near = (1.0 - d / far * 2.2).clamp(0.0, 1.0);
            let drift = (r as u32).wrapping_add(tick / 3);
            let h = hash(c as u32, drift, tick / 2);
            let keep = field * field_in * (0.03 + 0.12 * near);
            if (h % 1000) as f64 / 1000.0 < keep {
                (NOISE[(h as usize >> 8) % NOISE.len()], mix(DIM, GREEN, near * 0.3 * field))
            } else {
                (' ', DIM)
            }
        })
        .collect()
}

/// Runs the animation full screen until a key is pressed (or `secs` pass, when given).
pub fn run(secs: Option<f64>) -> io::Result<()> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(
        out,
        terminal::EnterAlternateScreen,
        event::EnableMouseCapture,
        cursor::Hide,
        terminal::Clear(terminal::ClearType::All)
    )?;
    let th = Theme::load();
    let start = Instant::now();
    let result = (|| -> io::Result<()> {
        let mut size = (0, 0);
        let mut asp = 2.0;
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.subsec_nanos());
        let (mut mark, mut sparks) = (Vec::new(), Vec::new());
        loop {
            // The window may still be growing to full screen: follow its size.
            let now = terminal::size()?;
            if now != size {
                size = now;
                let (cols, rows) = (now.0 as usize, now.1 as usize);
                asp = terminal::window_size()
                    .ok()
                    .filter(|w| w.width > 0 && w.height > 0)
                    .map_or(2.0, |w| (w.height as f64 / rows as f64) / (w.width as f64 / cols as f64));
                mark = sample(cols, rows, asp, 1.0);
                sparks = (0..=24).map(|k| sample(cols, rows, asp, k as f64 / 24.0)).collect();
                execute!(out, terminal::Clear(terminal::ClearType::All))?;
            }
            let (cols, rows) = (size.0 as usize, size.1 as usize);
            let t = start.elapsed().as_secs_f64();
            if secs.is_some_and(|s| t >= s) {
                return Ok(());
            }
            let cells = frame(t, (cols, rows, asp), &mark, th, &sparks, seed);
            for r in 0..rows {
                queue!(out, cursor::MoveTo(0, r as u16))?;
                let mut last = None;
                let mut last_bg = None;
                for c in 0..cols {
                    let (g, (cr, cg, cb)) = cells[r * cols + c];
                    let rgb = (cr as u8, cg as u8, cb as u8);
                    if last_bg != Some(th.bg) {
                        let (br, bg, bb) = th.bg;
                        queue!(
                            out,
                            style::SetBackgroundColor(style::Color::Rgb { r: br as u8, g: bg as u8, b: bb as u8 })
                        )?;
                        last_bg = Some(th.bg);
                    }
                    if g != ' ' && last != Some(rgb) {
                        queue!(out, style::SetForegroundColor(style::Color::Rgb { r: rgb.0, g: rgb.1, b: rgb.2 }))?;
                        last = Some(rgb);
                    }
                    queue!(out, style::Print(g))?;
                }
            }
            out.flush()?;
            if event::poll(Duration::from_millis(33))? {
                // Any key, click, scroll or mouse movement ends it; a resize just redraws.
                if let event::Event::Key(_) | event::Event::Mouse(_) = event::read()? {
                    return Ok(());
                }
            }
        }
    })();
    execute!(out, style::ResetColor, event::DisableMouseCapture, cursor::Show, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_has_a_spark_and_a_ring() {
        let m = sample(60, 36, 2.0, 1.0);
        assert!(m.iter().any(|c| c.spark > 0.5));
        assert!(m.iter().any(|c| c.ring > 0.5));
        // The spark is drawn before the ring: at the end of its grow-in, no ring yet.
        let sparks: Vec<Vec<Cell>> = (0..=4).map(|k| sample(60, 36, 2.0, k as f64 / 4.0)).collect();
        let f = frame(SPARK_IN.0 + 0.2, (60, 36, 2.0), &m, Theme::new(false, 1), &sparks, 1);
        assert!(f.iter().zip(&m).filter(|(_, c)| c.ring > 0.5).all(|((g, _), _)| *g == ' ' || NOISE.contains(g)));
    }

    #[test]
    fn idle_shows_vary_and_never_repeat_back_to_back() {
        let picks: Vec<Show> = (0..40).map(|n| show_at(n as f64 * CYCLE_SECS + 0.1, 12345).0).collect();
        assert!(picks.windows(2).all(|w| w[0] != w[1]));
        assert!(SHOWS.iter().all(|s| picks.contains(s)));
    }
}
