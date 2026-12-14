//! What a window that shows a document and the thread that reads it tell
//! each other. Without GPUI.
//!
//! A document that is long is not read whole before it shows. A thread of
//! its own holds the reader, and whatever is made of what it reads, between
//! two steps: it reads a little, gives the window what came of it, and
//! waits here until the window asks for more. The window asks as it paints,
//! takes what there is when it looks, and never waits but for the start of
//! a document. Letting go of the document ends the thread at the next thing
//! it does.
//!
//! `Ask` is what the window wants (so many pages, the slides around these)
//! and `Goods` what the thread made that the window has not taken yet.
//! `paper` and `slides` each say what theirs are.

use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
struct Told<Ask, Goods> {
    ask: Ask,
    goods: Goods,
    /// Something was given that the window has not taken.
    news: bool,
    /// There is something to show.
    begun: bool,
    /// There is nothing to show and will be nothing, and why where that is
    /// known.
    failed: Option<Option<&'static str>>,
    /// The thread is gone.
    over: bool,
}

#[derive(Default)]
pub struct Feed<Ask, Goods> {
    told: Mutex<Told<Ask, Goods>>,
    changed: Condvar,
    /// Nobody looks at the document any more.
    pub stop: AtomicBool,
}

/// What the start of a document came to.
pub enum First {
    /// There is something of it to show.
    Ready,
    /// There is nothing in it.
    Nothing,
    Failed(&'static str),
    Stopped,
}

impl<Ask, Goods> Feed<Ask, Goods> {
    fn told(&self) -> MutexGuard<'_, Told<Ask, Goods>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // The side of the window.

    /// Waits for the start of the document, for as long as `stop` allows.
    pub fn first(&self, stop: &AtomicBool) -> First {
        let mut told = self.told();
        loop {
            if let Some(failed) = told.failed {
                return failed.map_or(First::Nothing, First::Failed);
            }
            if told.begun {
                return First::Ready;
            }
            if stop.load(Ordering::Relaxed) {
                drop(told);
                self.leave();
                return First::Stopped;
            }
            told = self
                .changed
                .wait_timeout(told, Duration::from_millis(40))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Changes what is asked for. `ask` says whether there is something in
    /// it for the thread to do, which wakes it.
    pub fn ask(&self, ask: impl FnOnce(&mut Ask) -> bool) {
        let mut told = self.told();
        if ask(&mut told.ask) {
            self.changed.notify_all();
        }
    }

    /// What was given since the last look, as `take` picks it up, which is
    /// also told whether the thread is gone. `None` when nothing was given.
    pub fn take<T>(&self, take: impl FnOnce(&mut Goods, bool) -> T) -> Option<T> {
        let mut told = self.told();
        if !std::mem::take(&mut told.news) {
            return None;
        }
        let over = told.over;
        Some(take(&mut told.goods, over))
    }

    /// Lets the document go: its thread ends at the next thing it does.
    pub fn leave(&self) {
        let _told = self.told();
        self.stop.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    // The side of the thread.

    /// Waits until `ready` finds something to do in what is asked for.
    /// `None` when the window let go.
    pub fn wait<T>(&self, mut ready: impl FnMut(&mut Ask) -> Option<T>) -> Option<T> {
        let mut told = self.told();
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(found) = ready(&mut told.ask) {
                return Some(found);
            }
            told = self
                .changed
                .wait(told)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Adds to what the window has to take. `give` says whether there is
    /// now something of the document to show.
    pub fn give(&self, give: impl FnOnce(&mut Goods) -> bool) {
        let mut told = self.told();
        if give(&mut told.goods) {
            told.begun = true;
        }
        told.news = true;
        self.changed.notify_all();
    }

    /// Says there is nothing to show, and why where that is known.
    pub fn fail(&self, reason: Option<&'static str>) {
        let mut told = self.told();
        if !told.begun && told.failed.is_none() {
            told.failed = Some(reason);
        }
        self.changed.notify_all();
    }

    /// Says nothing more will come, whatever state that leaves: called
    /// when the thread ends, so that no window waits for one that is gone.
    pub fn end(&self) {
        let mut told = self.told();
        told.over = true;
        if told.begun {
            told.news = true;
        } else {
            told.failed.get_or_insert(None);
        }
        self.changed.notify_all();
    }
}

/// The hold a window has on a document that a thread reads for it.
/// Dropping it lets the document go.
#[derive(Default)]
pub struct Asked<Ask, Goods>(pub Arc<Feed<Ask, Goods>>);

impl<Ask, Goods> Drop for Asked<Ask, Goods> {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// Ends a feed when it goes, however the thread that made it ends: nobody
/// is left waiting for it.
pub struct Ends<'a, Ask, Goods>(pub &'a Feed<Ask, Goods>);

impl<Ask, Goods> Drop for Ends<'_, Ask, Goods> {
    fn drop(&mut self) {
        self.0.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Counted = Feed<usize, Vec<usize>>;

    #[test]
    fn a_thread_gives_what_is_asked_for_and_ends_when_let_go() {
        let feed = Counted::default();
        let never = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ends = Ends(&feed);
                let mut done = 0;
                while let Some(wanted) = feed.wait(|wanted| (*wanted > done).then_some(*wanted)) {
                    feed.give(|numbers| {
                        numbers.extend(done..wanted);
                        true
                    });
                    done = wanted;
                }
            });
            feed.ask(|wanted| {
                *wanted = 3;
                true
            });
            assert!(matches!(feed.first(&never), First::Ready));
            let taken = feed.take(|numbers, over| (std::mem::take(numbers), over));
            assert_eq!(taken, Some((vec![0, 1, 2], false)));
            assert!(feed.take(|_, _| ()).is_none());
            feed.leave();
        });
        // The end of the thread is news.
        assert_eq!(feed.take(|_, over| over), Some(true));
    }

    #[test]
    fn a_start_that_never_comes_says_why() {
        let never = AtomicBool::new(false);
        let empty = Counted::default();
        empty.end();
        assert!(matches!(empty.first(&never), First::Nothing));
        let broken = Counted::default();
        broken.fail(Some("broken"));
        broken.fail(Some("again"));
        assert!(matches!(broken.first(&never), First::Failed("broken")));
        // What has begun cannot fail any more.
        let begun = Counted::default();
        begun.give(|_| true);
        begun.fail(Some("late"));
        assert!(matches!(begun.first(&never), First::Ready));
        let slow = Counted::default();
        assert!(matches!(slow.first(&AtomicBool::new(true)), First::Stopped));
        assert!(slow.stop.load(Ordering::Relaxed));
    }
}
