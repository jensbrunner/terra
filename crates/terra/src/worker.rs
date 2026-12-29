//! The one way to do something in the background: a thread that is asked, answers, and ends when
//! nobody asks any more.

use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread::JoinHandle,
};

pub struct Worker<Q, A> {
    ask: Sender<Q>,
    /// What it has answered so far.
    pub ready: Receiver<A>,
    thread: JoinHandle<()>,
}

/// Cores of this machine.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
}

impl<Q: Send + 'static, A: Send + 'static> Worker<Q, A> {
    /// Run `job` on a thread of its own. With `threads`, what it computes in parallel is kept to
    /// that many, so the picture stays smooth.
    pub fn start(
        threads: Option<usize>,
        job: impl FnOnce(Receiver<Q>, Sender<A>) + Send + 'static,
    ) -> Self {
        let (ask, asked) = mpsc::channel();
        let (answer, ready) = mpsc::channel();
        let thread = std::thread::spawn(move || match threads {
            Some(threads) => rayon::ThreadPoolBuilder::new()
                .num_threads(threads.max(1))
                .build()
                .expect("start worker threads")
                .install(move || job(asked, answer)),
            None => job(asked, answer),
        });
        Self { ask, ready, thread }
    }

    /// Whether the question was heard.
    pub fn ask(&self, question: Q) -> bool {
        self.ask.send(question).is_ok()
    }

    /// Stop asking, and hand over the thread, which may still be finishing.
    pub fn leave(self) -> JoinHandle<()> {
        self.thread
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_answers_and_ends_when_left() {
        let worker: Worker<u32, u32> = Worker::start(Some(2), |asked, answer| {
            for n in asked {
                let _ = answer.send(n * 2);
            }
        });
        assert!(worker.ask(21));
        assert_eq!(worker.ready.recv(), Ok(42));
        worker.leave().join().expect("ends");
    }
}
