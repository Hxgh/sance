use crate::core::history::TransformState;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

#[allow(dead_code)]
pub const STAGGER_PX: f64 = 24.0;
pub const MAX_RECENT_CLOSED: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PinRecord {
    pub history_id: String,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub opacity: f64,
    pub click_through: bool,
    pub transform: TransformState,
}

#[allow(dead_code)]
impl PinRecord {
    pub fn new(history_id: String, x: f64, y: f64) -> Self {
        Self {
            history_id,
            x,
            y,
            scale: 1.0,
            opacity: 1.0,
            click_through: false,
            transform: TransformState::default(),
        }
    }
}

#[derive(Default)]
pub struct PinRegistry {
    active: HashMap<String, PinRecord>,
    recently_closed: VecDeque<PinRecord>,
}

#[allow(dead_code)]
impl PinRegistry {
    pub fn active_ids(&self) -> HashSet<String> {
        self.active.keys().cloned().collect()
    }

    pub fn click_through_ids(&self) -> HashSet<String> {
        self.active
            .values()
            .filter(|p| p.click_through)
            .map(|p| p.history_id.clone())
            .collect()
    }

    pub fn next_staggered_origin(&self, base_x: f64, base_y: f64) -> (f64, f64) {
        let mut x = base_x;
        let mut y = base_y;
        for _ in 0..16 {
            let collides = self
                .active
                .values()
                .any(|p| (p.x - x).abs() < 4.0 && (p.y - y).abs() < 4.0);
            if !collides {
                break;
            }
            x += STAGGER_PX;
            y += STAGGER_PX;
        }
        (x, y)
    }

    pub fn insert(&mut self, record: PinRecord) {
        self.active.insert(record.history_id.clone(), record);
    }

    pub fn close(&mut self, history_id: &str) -> Option<PinRecord> {
        let removed = self.active.remove(history_id)?;
        self.recently_closed.push_front(removed.clone());
        while self.recently_closed.len() > MAX_RECENT_CLOSED {
            self.recently_closed.pop_back();
        }
        Some(removed)
    }

    pub fn pop_recently_closed(&mut self) -> Option<PinRecord> {
        let record = self.recently_closed.pop_front()?;
        self.active
            .insert(record.history_id.clone(), record.clone());
        Some(record)
    }

    pub fn set_click_through(&mut self, history_id: &str, enabled: bool) -> bool {
        let Some(pin) = self.active.get_mut(history_id) else {
            return false;
        };
        pin.click_through = enabled;
        true
    }

    pub fn restore_all_interactive(&mut self) -> usize {
        let mut restored = 0usize;
        for pin in self.active.values_mut() {
            if pin.click_through {
                pin.click_through = false;
                restored += 1;
            }
        }
        restored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stagger_avoids_overlapping_pins() {
        let mut reg = PinRegistry::default();
        reg.insert(PinRecord::new("a".to_owned(), 100.0, 100.0));
        assert_eq!(reg.next_staggered_origin(100.0, 100.0), (124.0, 124.0));
        reg.insert(PinRecord::new("b".to_owned(), 124.0, 124.0));
        assert_eq!(reg.next_staggered_origin(100.0, 100.0), (148.0, 148.0));
    }

    #[test]
    fn close_and_restore_preserves_transform_and_position() {
        let mut reg = PinRegistry::default();
        let mut pin = PinRecord::new("a".to_owned(), 320.0, 200.0);
        pin.scale = 1.5;
        pin.transform.rotate_cw();
        reg.insert(pin.clone());

        assert!(reg.close("a").is_some());
        assert!(reg.active_ids().is_empty());

        let restored = reg.pop_recently_closed().expect("restored pin");
        assert_eq!(restored, pin);
        assert!(reg.active_ids().contains("a"));
    }

    #[test]
    fn restore_all_interactive_clears_click_through() {
        let mut reg = PinRegistry::default();
        reg.insert(PinRecord::new("a".to_owned(), 0.0, 0.0));
        assert!(reg.set_click_through("a", true));
        assert_eq!(reg.restore_all_interactive(), 1);
        assert!(reg.click_through_ids().is_empty());
    }
}
