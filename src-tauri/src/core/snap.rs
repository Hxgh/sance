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
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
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

#[cfg(test)]
mod tests {
    use super::*;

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
