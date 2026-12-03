// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub caps: bool,
    pub ctrl: bool,
    pub alt: bool,
}
impl Modifiers {
    pub fn uppercase(&self) -> bool {
        self.shift ^ self.caps
    }
    pub fn clear_latches(&mut self) -> bool {
        let changed = self.shift || self.ctrl || self.alt;
        self.shift = false;
        self.ctrl = false;
        self.alt = false;
        changed
    }
    pub fn chord(&self, keys: &[u32]) -> Vec<u32> {
        let mut chord = Vec::new();
        for (enabled, key) in [(self.ctrl, 29), (self.alt, 56), (self.shift, 42)] {
            if enabled && !keys.contains(&key) {
                chord.push(key);
            }
        }
        chord.extend_from_slice(keys);
        chord
    }
}

pub fn repeatable(action: &str) -> bool {
    matches!(
        action,
        "key:14" | "key:103" | "key:105" | "key:106" | "key:108"
    )
}

pub struct Repeat {
    pub node: String,
    pub interaction: String,
    pub chord: Vec<u32>,
    pub fired: bool,
    next: Instant,
}
impl Repeat {
    pub fn new(node: String, interaction: String, chord: Vec<u32>, now: Instant) -> Self {
        Self {
            node,
            interaction,
            chord,
            fired: false,
            next: now + Duration::from_millis(380),
        }
    }
    pub fn due(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + Duration::from_millis(55);
        self.fired = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_are_consumed_once_without_duplicating_shift() {
        let mut keys = Modifiers {
            shift: true,
            caps: true,
            ctrl: true,
            alt: true,
        };
        assert_eq!(keys.chord(&[42, 2]), [29, 56, 42, 2]);
        keys.clear_latches();
        assert_eq!(keys.chord(&[30]), [30]);
        assert!(keys.uppercase());
    }

    #[test]
    fn repeat_observes_initial_delay_and_never_catches_up_in_a_burst() {
        let start = Instant::now();
        let mut repeat = Repeat::new("key-left".into(), "1".into(), vec![105], start);
        assert!(!repeat.due(start + Duration::from_millis(379)));
        assert!(repeat.due(start + Duration::from_millis(380)));
        let later = start + Duration::from_secs(1);
        assert!(repeat.due(later));
        assert!(!repeat.due(later + Duration::from_millis(54)));
        assert!(repeat.due(later + Duration::from_millis(55)));
        assert!(repeat.fired);
        assert!(!repeatable("key:28"));
    }
}
