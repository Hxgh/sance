#![allow(dead_code)]

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    pub fn area(&self) -> f64 {
        self.width.max(0.0) * self.height.max(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapLevel {
    Control,
    Edge,
    Window,
    Screen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapCandidate {
    pub level: SnapLevel,
    pub rect: LogicalRect,
    pub source_app: Option<String>,
}

/// Resolves the topmost candidate containing (x, y) given z-ordered rects (front-to-back).
pub fn hit_test_z_order(candidates: &[SnapCandidate], x: f64, y: f64) -> Option<&SnapCandidate> {
    candidates.iter().find(|c| c.rect.contains(x, y))
}

use super::frame::{FrozenDesktop, Raster};

/// A zero-size rect represents a drag endpoint. When translating a selection,
/// snap either edge by converting both targets into possible origins.
pub fn snap_drag(
    desktop: &FrozenDesktop,
    moving: LogicalRect,
    latches: &mut [Option<f64>; 2],
) -> (f64, f64) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut add = |r: LogicalRect, front: &[SnapCandidate]| {
        let right = r.x + r.width;
        let bottom = r.y + r.height;
        let mid = |a: f64, b: f64, lo: f64, hi: f64| {
            ((a.max(lo) + b.min(hi)) / 2.).clamp(lo + 0.5, hi - 0.5)
        };
        let x = mid(moving.x, moving.x + moving.width, r.x, right);
        let y = mid(moving.y, moving.y + moving.height, r.y, bottom);
        if moving.y <= bottom + 10. && moving.y + moving.height >= r.y - 10. {
            for (edge, inside) in [(r.x, r.x + 0.5), (right, right - 0.5)] {
                if !front.iter().any(|candidate| {
                    candidate.rect.x <= inside
                        && inside < candidate.rect.x + candidate.rect.width
                        && candidate.rect.y <= y
                        && y < candidate.rect.y + candidate.rect.height
                }) {
                    xs.extend([edge, edge - moving.width]);
                }
            }
        }
        if moving.x <= right + 10. && moving.x + moving.width >= r.x - 10. {
            for (edge, inside) in [(r.y, r.y + 0.5), (bottom, bottom - 0.5)] {
                if !front.iter().any(|candidate| {
                    candidate.rect.x <= x
                        && x < candidate.rect.x + candidate.rect.width
                        && candidate.rect.y <= inside
                        && inside < candidate.rect.y + candidate.rect.height
                }) {
                    ys.extend([edge, edge - moving.height]);
                }
            }
        }
    };
    for (i, c) in desktop.candidates.iter().enumerate() {
        add(c.rect, &desktop.candidates[..i]);
    }
    for f in &desktop.frames {
        add(f.bounds, &[]);
    }
    (
        apply_drag_edge_snap(moving.x, &xs, &mut latches[0]),
        apply_drag_edge_snap(moving.y, &ys, &mut latches[1]),
    )
}

/// Snap a single logical drag coordinate; keep a separate latch for each axis.
pub fn apply_drag_edge_snap(value: f64, edges: &[f64], latch: &mut Option<f64>) -> f64 {
    if let Some(edge) = *latch
        && edges.contains(&edge)
        && (edge - value).abs() <= 10.
    {
        return edge;
    }
    *latch = edges
        .iter()
        .copied()
        .filter(|e| (e - value).abs() <= 6.)
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
    latch.unwrap_or(value)
}

fn peaks(projection: &[u32], cursor: usize) -> (Vec<usize>, Vec<usize>) {
    let mut list: Vec<_> = (1..projection.len() - 1)
        .filter(|&i| {
            let range = i.saturating_sub(3)..=(i + 3).min(projection.len() - 1);
            projection[i] >= 5 * 60
                && range.into_iter().all(|j| {
                    projection[j] < projection[i] || (projection[j] == projection[i] && j >= i)
                })
        })
        .collect();
    list.sort_by_key(|&i| std::cmp::Reverse(projection[i]));
    let (mut before, mut after): (Vec<_>, Vec<_>) = list.into_iter().partition(|&i| i <= cursor);
    before.truncate(8);
    after.truncate(8);
    (before, after)
}

/// Bounds and result are (x, y, width, height) in raster pixels.
pub fn detect_edge_rect(
    raster: &Raster,
    (cx, cy): (u32, u32),
    (x, y, w, h): (u32, u32, u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let x0 = x.max(cx.saturating_sub(384));
    let y0 = y.max(cy.saturating_sub(384));
    let x1 = raster
        .width
        .min(x.saturating_add(w))
        .min(cx.saturating_add(385));
    let y1 = raster
        .height
        .min(y.saturating_add(h))
        .min(cy.saturating_add(385));
    if cx < x0 || cx >= x1 || cy < y0 || cy >= y1 || x1 - x0 < 14 || y1 - y0 < 14 {
        return None;
    }
    let roi = raster.crop_rect(x0, y0, x1 - x0, y1 - y0)?;
    let w = roi.width as usize;
    let h = roi.height as usize;
    let lum = roi.to_luma();
    let mut cols = vec![0; w];
    let mut rows = vec![0; h];
    let mut edges = vec![0u8; w * h];
    for (y, row) in rows.iter_mut().enumerate().take(h - 1).skip(1) {
        for (x, col) in cols.iter_mut().enumerate().take(w - 1).skip(1) {
            let i = y * w + x;
            let diff = |a: usize, b: usize| lum[a] as i32 - lum[b] as i32;
            let d1 = diff(i + w + 1, i - w - 1);
            let d2 = diff(i - w + 1, i + w - 1);
            let gx = (d1 + d2 + 2 * diff(i + 1, i - 1)).unsigned_abs();
            let gy = (d1 - d2 + 2 * diff(i + w, i - w)).unsigned_abs();
            if gx >= 60 && gx >= gy {
                *col += gx;
                edges[i] |= 1
            }
            if gy >= 60 && gy >= gx {
                *row += gy;
                edges[i] |= 2
            }
        }
    }
    let (left, right) = peaks(&cols, (cx - x0) as usize);
    let (top, bottom) = peaks(&rows, (cy - y0) as usize);
    // A step produces two adjacent Sobel responses. Return the boundary between them.
    let boundary = |p: &[u32], i: usize| i + usize::from(p[i + 1] > p[i - 1]);
    let mut best = None;
    let mut area = usize::MAX;
    for l in left {
        for &r in &right {
            if r - l < 12 {
                continue;
            }
            for &t in &top {
                for &b in &bottom {
                    if b - t < 12 || (b - t) * (r - l) >= area {
                        continue;
                    }
                    let vertical = |x: usize| {
                        (t..b).filter(|y| edges[y * w + x] & 1 != 0).count() * 100 >= 75 * (b - t)
                    };
                    let horizontal = |y: usize| {
                        (l..r).filter(|x| edges[y * w + x] & 2 != 0).count() * 100 >= 75 * (r - l)
                    };
                    if vertical(l) && vertical(r) && horizontal(t) && horizontal(b) {
                        let (l, r, t, b) = (
                            boundary(&cols, l),
                            boundary(&cols, r),
                            boundary(&rows, t),
                            boundary(&rows, b),
                        );
                        if r - l < 12
                            || b - t < 12
                            || l > (cx - x0) as usize
                            || t > (cy - y0) as usize
                        {
                            continue;
                        }
                        area = (b - t) * (r - l);
                        best = Some((x0 + l as u32, y0 + t as u32, (r - l) as u32, (b - t) as u32));
                    }
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_only_near_visible_segments_and_align_either_side() {
        let window = |x, y| SnapCandidate {
            level: SnapLevel::Window,
            rect: LogicalRect {
                x,
                y,
                width: 100.,
                height: 100.,
            },
            source_app: None,
        };
        let desktop = FrozenDesktop {
            session: 1,
            frames: vec![],
            candidates: vec![window(-50., 0.), window(0., 50.)],
        };
        let snap = |x, y, width| {
            snap_drag(
                &desktop,
                LogicalRect {
                    x,
                    y,
                    width,
                    height: 0.,
                },
                &mut [None, None],
            )
        };
        assert_eq!(snap(3., 70., 0.), (3., 70.)); // covered
        assert_eq!(snap(3., 125., 0.), (0., 125.));
        assert_eq!(snap(3., 190., 0.), (3., 190.)); // distant
        assert_eq!(snap(-54., 4., 0.), (-50., 0.));
        assert_eq!(snap(77., 125., 20.), (80., 125.));
        assert!(!desktop.candidates[0].rect.contains(50., 80.));
    }

    #[test]
    fn sobel_and_hysteresis() {
        let img = image::RgbaImage::from_fn(220, 160, |x, y| {
            image::Rgba(
                [if (30..190).contains(&x) && (20..120).contains(&y) {
                    200
                } else {
                    20
                }; 4],
            )
        });
        let r = Raster::from_rgba(220, 160, img.into_raw()).unwrap();
        let (x, y, w, h) = detect_edge_rect(&r, (90, 75), (0, 0, 220, 160)).unwrap();
        assert!(x.abs_diff(30) <= 1 && y.abs_diff(20) <= 1);
        assert_eq!((w, h), (160, 100));
        assert!(detect_edge_rect(&r, (90, 75), (60, 60, 100, 90)).is_none());
        let mut state = None;
        for (value, expected) in [(7., 7.), (6., 0.), (10., 0.), (11., 11.), (8., 8.)] {
            assert_eq!(apply_drag_edge_snap(value, &[0.], &mut state), expected)
        }
    }
    #[test]
    fn z_order_prefers_frontmost_window() {
        let front = SnapCandidate {
            level: SnapLevel::Window,
            rect: LogicalRect {
                x: 100.0,
                y: 100.0,
                width: 300.0,
                height: 200.0,
            },
            source_app: Some("Figma".to_owned()),
        };
        let back = SnapCandidate {
            level: SnapLevel::Screen,
            rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 1440.0,
                height: 900.0,
            },
            source_app: None,
        };
        let candidates = [front.clone(), back];
        let hit = hit_test_z_order(&candidates, 150.0, 150.0).expect("hit");
        assert_eq!(hit.level, SnapLevel::Window);
        assert_eq!(hit.source_app.as_deref(), Some("Figma"));
    }
}
