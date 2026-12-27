use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

type Job = Box<dyn FnOnce() + Send>;

/// Threads that encode and decode frames.
///
/// Clones share the same threads, so one pool can serve many files at once.
#[derive(Clone, Debug)]
pub struct ThreadPool(Arc<Threads>);

#[derive(Debug)]
struct Threads {
    /// `None` only while the pool shuts down.
    jobs: Option<Sender<Job>>,
    handles: Vec<JoinHandle<()>>,
}

impl ThreadPool {
    pub fn new(threads: NonZero<usize>) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        let handles = (0..threads.get())
            .map(|_| {
                let queue = Arc::clone(&queue);
                thread::spawn(move || {
                    // The lock is released before the job runs.
                    let next = || queue.lock().unwrap().recv();
                    while let Ok(job) = next() {
                        job();
                    }
                })
            })
            .collect();
        Self(Arc::new(Threads {
            jobs: Some(jobs),
            handles,
        }))
    }

    /// A pool with one thread for each processor that this program may use.
    pub fn with_all_processors() -> Self {
        Self::new(thread::available_parallelism().unwrap_or(NonZero::<usize>::MIN))
    }

    pub fn threads(&self) -> usize {
        self.0.handles.len()
    }

    fn start(&self, job: Job) {
        let jobs = self.0.jobs.as_ref().expect("the pool is in use");
        jobs.send(job).expect("the threads run as long as the pool");
    }
}

impl Drop for Threads {
    fn drop(&mut self) {
        self.jobs = None;
        for handle in self.handles.drain(..) {
            // A job that panicked was already reported to whoever waited for its result.
            let _ = handle.join();
        }
    }
}

/// Results in the order in which their jobs were added, whatever order they finish in.
pub struct OrderedResults<T> {
    pool: Option<ThreadPool>,
    results: VecDeque<Pending<T>>,
}

enum Pending<T> {
    Ready(T),
    Running(Receiver<thread::Result<T>>),
}

impl<T: Send + 'static> OrderedResults<T> {
    /// Without a pool, jobs run immediately on the calling thread.
    pub fn new(pool: Option<ThreadPool>) -> Self {
        Self {
            pool,
            results: VecDeque::new(),
        }
    }

    /// Whether enough jobs are waiting to keep all threads busy.
    ///
    /// Callers must take a result before they add more, which bounds the memory in use.
    pub fn is_full(&self) -> bool {
        // Some threads are slower than others, and the oldest result may be on one of those.
        let limit = self.pool.as_ref().map_or(1, |pool| 2 * pool.threads());
        self.results.len() >= limit
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    pub fn add(&mut self, job: impl FnOnce() -> T + Send + 'static) {
        self.results.push_back(match &self.pool {
            None => Pending::Ready(job()),
            Some(pool) => {
                let (sender, receiver) = mpsc::sync_channel(1);
                pool.start(Box::new(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    // Nobody waits for the result if the file was closed early.
                    let _ = sender.send(result);
                }));
                Pending::Running(receiver)
            }
        });
    }

    pub fn add_ready(&mut self, result: T) {
        self.results.push_back(Pending::Ready(result));
    }

    /// Waits for the oldest result.
    pub fn next(&mut self) -> Option<T> {
        Some(match self.results.pop_front()? {
            Pending::Ready(result) => result,
            Pending::Running(receiver) => receiver
                .recv()
                .expect("every job sends a result")
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        })
    }

    pub fn clear(&mut self) {
        self.results.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pool(threads: usize) -> ThreadPool {
        ThreadPool::new(NonZero::new(threads).unwrap())
    }

    #[test]
    fn results_keep_their_order() {
        let mut results = OrderedResults::new(Some(pool(4)));
        for i in 0..50 {
            results.add(move || {
                thread::sleep(Duration::from_millis(50 - i));
                i
            });
        }
        assert!((0..50).all(|i| results.next() == Some(i)));
        assert_eq!(results.next(), None);
    }

    #[test]
    fn a_panic_reaches_the_caller_and_the_pool_survives() {
        let pool = pool(1);
        let mut results = OrderedResults::new(Some(pool.clone()));
        results.add(|| panic!("expected by this test"));
        results.add(|| 7);
        let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| results.next()));
        assert!(first.is_err());
        assert_eq!(results.next(), Some(7));
    }
}
