//! A `OnceLock` that can be emptied: for statics filled from files in `game_assets/` that change when
//! the project switches game version (or imports one). `reset_all()` (called by `ViewerApp::reload_all`)
//! makes every cell compute its value again on the next use.
//!
//! A value is handed out as `&'static T`, like `OnceLock`, so callers keep their signatures. The old value
//! is leaked on reset; resets only happen on a version switch, so that is a few MB per switch at most.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Empties every [`ReloadCell`] (lazily: each one notices on its next `get`).
pub fn reset_all() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub struct ReloadCell<T: 'static> {
    slot: RwLock<Option<(u64, &'static T)>>,
}

impl<T: 'static> Default for ReloadCell<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: 'static> ReloadCell<T> {
    pub const fn new() -> Self {
        Self { slot: RwLock::new(None) }
    }

    /// Empties this one only.
    pub fn clear(&self) {
        *self.slot.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn get(&self) -> Option<&'static T> {
        let now = GENERATION.load(Ordering::SeqCst);
        match *self.slot.read().unwrap_or_else(|e| e.into_inner()) {
            Some((g, v)) if g == now => Some(v),
            _ => None,
        }
    }

    /// Stores `value` unless the cell already holds a current one (then gives it back, like `OnceLock::set`).
    pub fn set(&self, value: T) -> Result<(), T> {
        let now = GENERATION.load(Ordering::SeqCst);
        let mut slot = self.slot.write().unwrap_or_else(|e| e.into_inner());
        if matches!(*slot, Some((g, _)) if g == now) {
            return Err(value);
        }
        *slot = Some((now, Box::leak(Box::new(value))));
        Ok(())
    }

    pub fn get_or_init(&self, init: impl FnOnce() -> T) -> &'static T {
        if let Some(v) = self.get() {
            return v;
        }
        let value = init();
        let now = GENERATION.load(Ordering::SeqCst);
        let mut slot = self.slot.write().unwrap_or_else(|e| e.into_inner());
        if let Some((g, v)) = *slot
            && g == now
        {
            return v;
        }
        let v: &'static T = Box::leak(Box::new(value));
        *slot = Some((now, v));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_recomputes() {
        static CELL: ReloadCell<u32> = ReloadCell::new();
        let first = *CELL.get_or_init(|| 1);
        assert_eq!(first, 1);
        assert_eq!(*CELL.get_or_init(|| 2), 1);
        reset_all();
        assert!(CELL.get().is_none());
        assert_eq!(*CELL.get_or_init(|| 3), 3);
        assert!(CELL.set(4).is_err());
    }
}
