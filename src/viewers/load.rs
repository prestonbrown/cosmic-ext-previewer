// SPDX-License-Identifier: GPL-3.0-only

//! Identity and cancellation for work that runs off the UI thread while a
//! viewer shows its loading state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when a load is no longer wanted (the user moved to another file or
/// closed the window); loaders that run an external worker stop it.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Default)]
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Held by the view state of a file that is loading. Dropping the last
/// clone (the state replaced by navigation, or the app closing) cancels the
/// load, the same ownership-based teardown the media viewer uses.
#[derive(Clone, Debug, Default)]
pub struct LoadGuard(Arc<CancelOnDrop>);

impl LoadGuard {
    pub fn token(&self) -> CancelToken {
        (self.0).0.clone()
    }
    /// Whether `token` came from this guard, i.e. belongs to this load and
    /// not an earlier load of the same file.
    pub fn issued(&self, token: &CancelToken) -> bool {
        Arc::ptr_eq(&((self.0).0).0, &token.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_guard_cancels_when_its_last_clone_drops() {
        let guard = LoadGuard::default();
        let token = guard.token();
        let clone = guard.clone();
        drop(guard);
        assert!(!token.is_cancelled(), "a live clone keeps the load wanted");
        drop(clone);
        assert!(token.is_cancelled());
    }
}
