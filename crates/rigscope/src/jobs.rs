//! Work off the UI thread. The window never waits for anything.
use eframe::egui::Context;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JobState {
    Running,
    Done,
    /// The thread ended without returning: it panicked.
    Crashed,
}

/// A thread that sends `T`s back. Dropping the job asks it to stop.
pub struct Job<T> {
    rx: mpsc::Receiver<Option<T>>,
    pub cancel: Arc<AtomicBool>,
    pub started: Instant,
    state: JobState,
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(ctx: &Context, f: impl FnOnce(&dyn Fn(T), &AtomicBool) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (flag, ctx) = (cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let send = |v: T| {
                let _ = tx.send(Some(v));
                ctx.request_repaint();
            };
            if catch_unwind(AssertUnwindSafe(|| f(&send, &flag))).is_ok() {
                let _ = tx.send(None);
            }
            drop(tx);
            ctx.request_repaint();
        });
        Self {
            rx,
            cancel,
            started: Instant::now(),
            state: JobState::Running,
        }
    }

    pub fn drain(&mut self) -> Vec<T> {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(Some(v)) => out.push(v),
                Ok(None) => self.state = JobState::Done,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.state == JobState::Running {
                        self.state = JobState::Crashed;
                    }
                    break;
                }
            }
        }
        out
    }

    pub fn state(&self) -> JobState {
        self.state
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Sleep that ends early when cancelled.
pub fn pause(cancel: &AtomicBool, for_how_long: std::time::Duration) {
    let end = Instant::now() + for_how_long;
    while !cancel.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(50)));
    }
}
