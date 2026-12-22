//! One limit on the git processes grit runs at the same time, for the whole
//! app. With many repos in the list, checks, fetches and the open repo's
//! reads would otherwise add up to more git than the computer keeps up with.
//!
//! What grit does by itself runs in [`background`] and gets only part of the
//! slots, so what the user asked for does not wait behind it.

use std::cell::Cell;
use std::sync::{Condvar, Mutex};

/// Git processes at the same time, whoever asked for them.
pub const TOTAL: usize = 8;
/// How many of them may be work grit started by itself.
pub const BACKGROUND: usize = 4;
/// Repos fetched at the same time in the background. One less than
/// [`BACKGROUND`], so remotes that do not answer never hold up the checks
/// for local changes.
pub const FETCHES: usize = BACKGROUND - 1;

static GIT: Limit = Limit::new(TOTAL, BACKGROUND);

thread_local! {
    static IN_BACKGROUND: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work`, counting the git it starts on this thread as grit's own
/// rather than the user's.
pub fn background<T>(work: impl FnOnce() -> T) -> T {
    /// Puts the mark back even when `work` panics.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IN_BACKGROUND.set(self.0);
        }
    }
    let _restore = Restore(IN_BACKGROUND.replace(true));
    work()
}

/// Waits until one more git process may run. Keep the slot until it ends,
/// and never ask for a second one while holding it.
pub(crate) fn slot() -> Slot<'static> {
    GIT.slot(IN_BACKGROUND.get())
}

struct Limit {
    total: usize,
    background: usize,
    running: Mutex<Running>,
    changed: Condvar,
}

#[derive(Default)]
struct Running {
    user: usize,
    background: usize,
    /// The user's work that waits for a slot. It goes before grit's own.
    user_waiting: usize,
}

impl Limit {
    const fn new(total: usize, background: usize) -> Self {
        Self {
            total,
            background,
            running: Mutex::new(Running {
                user: 0,
                background: 0,
                user_waiting: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn slot(&self, background: bool) -> Slot<'_> {
        let mut running = self.running.lock().unwrap();
        if background {
            running = self
                .changed
                .wait_while(running, |r| {
                    r.user_waiting > 0
                        || r.background >= self.background
                        || r.user + r.background >= self.total
                })
                .unwrap();
            running.background += 1;
        } else {
            running.user_waiting += 1;
            running = self
                .changed
                .wait_while(running, |r| r.user + r.background >= self.total)
                .unwrap();
            running.user_waiting -= 1;
            running.user += 1;
            // Grit's own work may have waited only for this one to go first.
            self.changed.notify_all();
        }
        drop(running);
        Slot {
            limit: self,
            background,
        }
    }
}

/// Room for one git process, given back when dropped.
pub(crate) struct Slot<'a> {
    limit: &'a Limit,
    background: bool,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut running = self.limit.running.lock().unwrap();
        if self.background {
            running.background -= 1;
        } else {
            running.user -= 1;
        }
        self.limit.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    const SOON: Duration = Duration::from_millis(100);
    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn never_more_than_the_limits_run_at_once() {
        let limit = Limit::new(5, 2);
        let (all, own) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let (most, most_own) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for i in 0..20 {
                let (limit, all, own) = (&limit, &all, &own);
                let (most, most_own) = (&most, &most_own);
                scope.spawn(move || {
                    let background = i % 2 == 0;
                    for _ in 0..10 {
                        let _slot = limit.slot(background);
                        most.fetch_max(all.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        if background {
                            let now = own.fetch_add(1, Ordering::SeqCst) + 1;
                            most_own.fetch_max(now, Ordering::SeqCst);
                        }
                        std::thread::sleep(Duration::from_millis(1));
                        if background {
                            own.fetch_sub(1, Ordering::SeqCst);
                        }
                        all.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert!(most.load(Ordering::SeqCst) <= 5);
        assert!(most_own.load(Ordering::SeqCst) <= 2);
        let end = limit.running.lock().unwrap();
        assert_eq!((end.user, end.background, end.user_waiting), (0, 0, 0));
    }

    #[test]
    fn the_user_does_not_wait_behind_background_work() {
        let limit = Limit::new(3, 2);
        let _own = [limit.slot(true), limit.slot(true)];
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            // More background work has to wait, and the user's does not.
            scope.spawn(|| {
                let slot = limit.slot(true);
                tx.send("background").unwrap();
                drop(slot);
            });
            assert!(rx.recv_timeout(SOON).is_err());
            let user = limit.slot(false);
            drop(user);
            drop(_own);
            assert_eq!(rx.recv_timeout(LONG), Ok("background"));
        });
    }

    #[test]
    fn the_user_goes_first_when_every_slot_is_taken() {
        let limit = Limit::new(1, 1);
        let held = limit.slot(false);
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let (limit, own) = (&limit, tx.clone());
            scope.spawn(move || {
                let _slot = limit.slot(true);
                own.send("background").unwrap();
            });
            assert!(rx.recv_timeout(SOON).is_err());
            scope.spawn(move || {
                let _slot = limit.slot(false);
                tx.send("user").unwrap();
            });
            while limit.running.lock().unwrap().user_waiting == 0 {
                std::thread::yield_now();
            }
            drop(held);
            assert_eq!(rx.recv_timeout(LONG), Ok("user"));
            assert_eq!(rx.recv_timeout(LONG), Ok("background"));
        });
    }

    #[test]
    fn only_work_inside_background_counts_as_grits_own() {
        assert!(!IN_BACKGROUND.get());
        background(|| {
            background(|| assert!(IN_BACKGROUND.get()));
            assert!(IN_BACKGROUND.get());
        });
        assert!(!IN_BACKGROUND.get());
    }
}
