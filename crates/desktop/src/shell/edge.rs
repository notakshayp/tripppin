//! Compositor-owned tiling. Only the little handles in actual gaps have an input surface.
//! Application contents are never scanned for draggable regions.
use super::{
    hypr,
    wm::{Fetch, MIN_TILE, Win, Zone},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seam {
    pub a: String,
    pub b: String,
    pub across: bool,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Seam {
    pub fn same_pair(&self, next: &Self) -> bool {
        // Swapping the tiles changes icon order but leaves the pointer on
        // the same divider. Keep its input surface and hover state alive.
        ((self.a == next.a && self.b == next.b) || (self.a == next.b && self.b == next.a))
            && self.across == next.across
            && self.width == next.width
            && self.height == next.height
    }
}

pub fn tiles(f: &Fetch) -> impl Iterator<Item = &Win> {
    f.wins.iter().filter(|w| w.ws == f.ws && w.ws > 0 && !w.floating && w.size.0 > 0 && w.size.1 > 0)
}

pub fn seams(f: &Fetch) -> Vec<Seam> {
    let mut out = Vec::new();
    if f.wins.iter().any(|w| w.ws == f.ws && w.fullscreen != 0) {
        return out;
    }
    for a in tiles(f) {
        for b in tiles(f) {
            for across in [true, false] {
                let axes = |w: &Win| {
                    if across { (w.at.0, w.at.1, w.size.0, w.size.1) } else { (w.at.1, w.at.0, w.size.1, w.size.0) }
                };
                let (x, y, w, h) = axes(a);
                let (bx, by, _, bh) = axes(b);
                let gap = bx - x - w;
                let lo = y.max(by);
                let hi = (y + h).min(by + bh);
                if !(16..=48).contains(&gap) || hi - lo < 110 {
                    continue;
                }
                let d = gap.min(26);
                let start = x + w + (gap - d) / 2;
                let middle = (lo + hi) / 2 - 28;
                let (sx, sy, sw, sh) = if across { (start, middle, d, 56) } else { (middle, start, 56, d) };
                if sx < f.mon.x
                    || sy < f.mon.y
                    || sx + sw > f.mon.x + f.mon.w as i32
                    || sy + sh > f.mon.y + f.mon.h as i32
                {
                    continue;
                }
                if f.wins.iter().any(|c| {
                    c.ws == f.ws
                        && c.floating
                        && c.at.0 < sx + sw
                        && c.at.1 < sy + sh
                        && c.at.0 + c.size.0 > sx
                        && c.at.1 + c.size.1 > sy
                }) {
                    continue;
                }
                out.push(Seam {
                    a: a.addr.clone(),
                    b: b.addr.clone(),
                    across,
                    x: sx - f.mon.x,
                    y: sy - f.mon.y,
                    width: sw as u32,
                    height: sh as u32,
                });
            }
        }
    }
    out
}

pub fn outer(f: &Fetch, c: (f32, f32)) -> Option<Zone> {
    let m = f.mon;
    let (x, y) = (c.0 - m.x as f32, c.1 - m.y as f32);
    if x < 0. || y < 0. || x > m.w || y > m.h || tiles(f).count() < 2 {
        return None;
    }
    [(x, Zone::Left), (m.w - x, Zone::Right), (y - m.reserved[1], Zone::Up), (m.h - m.reserved[3] - y, Zone::Down)]
        .into_iter()
        .filter(|(v, _)| *v <= 14.)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, z)| z)
}

pub fn can_split(size: (i32, i32), zone: Zone) -> bool {
    match zone {
        Zone::Swap => true,
        Zone::Left | Zone::Right => size.0 as f32 >= MIN_TILE.0 * 2. + 26.,
        Zone::Up | Zone::Down => size.1 as f32 >= MIN_TILE.1 * 2. + 26.,
    }
}

/// Determine the two operations from the actual root split after promotion.
/// Toggling preserves child order, swapping exchanges the two subtrees.
pub fn orient(f: &Fetch, addr: &str, zone: Zone) -> Vec<String> {
    let Some(w) = tiles(f).find(|w| w.addr == addr) else { return vec![] };
    let Some(other) = tiles(f).find(|w| w.addr != addr) else { return vec![] };
    let across = w.at.0 + w.size.0 <= other.at.0 || other.at.0 + other.size.0 <= w.at.0;
    let first = if across { w.at.0 < other.at.0 } else { w.at.1 < other.at.1 };
    let mut cmds = vec![];
    if across != matches!(zone, Zone::Left | Zone::Right) {
        cmds.push("layoutmsg togglesplit".into())
    }
    if first != matches!(zone, Zone::Left | Zone::Up) {
        cmds.push("layoutmsg swapsplit".into())
    }
    cmds
}

/// When there are just two tiles, their existing split is the root.
/// Rotate it in place instead of detaching the source and remapping it.
pub fn pair_drop(f: &Fetch, addr: &str, zone: Zone) -> Option<Vec<String>> {
    if zone == Zone::Swap || tiles(f).count() != 2 || !tiles(f).any(|w| w.addr == addr) {
        return None;
    }
    let mut commands = vec![format!("focuswindow address:{addr}")];
    commands.extend(orient(f, addr, zone));
    Some(commands)
}

pub fn promote(addr: &str, zone: Zone, ws: i64) {
    let Some(f) = super::wm::fetch() else { return };
    if f.ws != ws || !tiles(&f).any(|w| w.addr == addr) || tiles(&f).count() < 2 {
        return;
    }
    hypr::dispatch(&format!("focuswindow address:{addr}"));
    if tiles(&f).count() > 2 {
        hypr::dispatch("layoutmsg movetoroot active")
    }
    if let Some(now) = super::wm::fetch()
        && now.ws == ws
        && now.active.as_deref() == Some(addr)
    {
        super::wm::dispatch_all(&orient(&now, addr, zone));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Fetch {
        let w = |addr: &str, x, y, a, b| Win { addr: addr.into(), at: (x, y), size: (a, b), ws: 1, ..Win::default() };
        Fetch {
            ws: 1,
            mon: super::super::wm::Mon { w: 1920., h: 1080., ..Default::default() },
            wins: vec![w("a", 0, 40, 948, 1040), w("b", 972, 40, 948, 508), w("c", 972, 572, 948, 508)],
            active: None,
        }
    }
    #[test]
    fn nested_seams_and_root_drop() {
        let f = scene();
        let handles = seams(&f);
        assert_eq!(handles.len(), 3);
        assert!(handles.iter().any(|h| h.x == 948 && h.width == 24 && h.a == "a" && h.b == "b"));
        assert_eq!(outer(&f, (1918., 380.)), Some(Zone::Right));
        assert_eq!(outer(&f, (1010., 380.)), None);
        assert_eq!(orient(&f, "a", Zone::Down), ["layoutmsg togglesplit", "layoutmsg swapsplit"]);
        assert!(orient(&f, "a", Zone::Left).is_empty());
        assert!(!can_split((500, 600), Zone::Left));
        assert!(can_split((950, 600), Zone::Left));
    }
    #[test]
    fn swapping_and_resizing_keep_the_same_handle_with_reversed_actions() {
        let mut f = scene();
        f.wins.truncate(2);
        f.wins[1].size.1 = f.wins[0].size.1;
        let original = seams(&f).remove(0);
        f.wins[1].at.0 = 0;
        f.wins[1].size.0 = 1044;
        f.wins[0].at.0 = 1068;
        f.wins[0].size.0 = 852;
        let swapped = seams(&f).remove(0);
        assert!(original.same_pair(&swapped));
        assert_eq!(swapped.x, original.x + 96);
        assert_eq!(swapped.a, original.b);
        assert_eq!(swapped.b, original.a);
        f.wins[1].addr = "other".into();
        assert!(!swapped.same_pair(&seams(&f)[0]));
    }
    #[test]
    fn resized_seams_reuse_the_surface_at_its_new_position() {
        let mut f = scene();
        let before = seams(&f);
        f.wins[0].size.0 += 96;
        for w in &mut f.wins[1..] {
            w.at.0 += 96;
            w.size.0 -= 96;
        }
        let after = seams(&f);
        for old in before.iter().filter(|h| h.across) {
            let moved = after.iter().find(|h| h.same_pair(old)).unwrap();
            assert_eq!(moved.x, old.x + 96);
            assert_eq!(moved.y, old.y);
        }
    }
    #[test]
    fn pairs_rotate_without_an_intermediate_workspace() {
        let mut f = scene();
        assert_eq!(pair_drop(&f, "a", Zone::Down), None);
        f.wins.truncate(2);
        f.wins[1].size.1 = f.wins[0].size.1;
        assert_eq!(pair_drop(&f, "a", Zone::Up).unwrap(), ["focuswindow address:a", "layoutmsg togglesplit"]);
        assert_eq!(
            pair_drop(&f, "b", Zone::Up).unwrap(),
            ["focuswindow address:b", "layoutmsg togglesplit", "layoutmsg swapsplit"]
        );
        assert_eq!(pair_drop(&f, "a", Zone::Swap), None);
        assert_eq!(pair_drop(&f, "missing", Zone::Up), None);
    }
    #[test]
    fn stacked_tiles_reverse_their_icons_and_survive_a_workspace_move() {
        let mut f = scene();
        f.wins[0].ws = 2;
        f.wins[1].size.1 = 516;
        let initial = seams(&f);
        assert_eq!(initial.len(), 1);
        let bar = &initial[0];
        assert!(!bar.across);
        assert_eq!((bar.width, bar.height, bar.y), (56, 16, 556));
        f.wins[1].at.1 = 572;
        f.wins[2].at.1 = 40;
        f.wins[2].size.1 = 516;
        let swapped = seams(&f);
        assert!(bar.same_pair(&swapped[0]));
        assert_eq!((&swapped[0].a, &swapped[0].b), (&bar.b, &bar.a));
        f.ws = 2;
        assert!(seams(&f).is_empty());
        f.ws = 1;
        assert_eq!(seams(&f), swapped);
    }

    #[test]
    fn no_overlap_with_fullscreen_or_tight_gaps() {
        let mut f = scene();
        f.wins[0].fullscreen = 1;
        assert!(seams(&f).is_empty());
        f.wins[0].fullscreen = 0;
        f.wins[0].size.0 = 964;
        assert_eq!(seams(&f).len(), 1)
    }
}
