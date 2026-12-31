use std::collections::VecDeque;
use std::io;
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
    /// Starts the threads. They stop when the last clone is dropped.
    ///
    /// # Errors
    ///
    /// If the system refuses to start this many threads.
    pub fn new(threads: NonZero<usize>) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        // After an error, dropping this stops the threads that did start.
        let mut started = Threads {
            jobs: Some(jobs),
            handles: Vec::new(),
        };
        for _ in 0..threads.get() {
            let queue = Arc::clone(&queue);
            let thread = thread::Builder::new().name("crab-worker".into());
            started.handles.push(thread.spawn(move || {
                // The lock is released before the job runs.
                let next = || queue.lock().unwrap().recv();
                while let Ok(job) = next() {
                    job();
                }
            })?);
        }
        Ok(Self(Arc::new(started)))
    }

    /// A pool with one thread for each processor that this program may use.
    pub fn with_all_processors() -> io::Result<Self> {
        Self::new(thread::available_parallelism().unwrap_or(NonZero::<usize>::MIN))
    }

    /// The number of threads.
    #[must_use]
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

/// The most samples of all channels together that jobs may hold at the same time. They take 384 MiB.
/// Ordinary audio stays far below this, but a tiny file can claim many frames of the largest size.
const MAX_WAITING_SAMPLES: usize = 1 << 27;

/// Results in the order in which their jobs were added, whatever order they finish in.
pub struct OrderedResults<T> {
    pool: Option<ThreadPool>,
    /// With the number of samples that each of them holds.
    results: VecDeque<(usize, Pending<T>)>,
    samples: usize,
    /// Jobs only start as long as this exists.
    wanted: Arc<()>,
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
            samples: 0,
            wanted: Arc::default(),
        }
    }

    /// Whether enough jobs are waiting to keep all threads busy.
    ///
    /// Callers must take a result before they add more, which bounds the memory in use.
    pub fn is_full(&self) -> bool {
        // Some threads are slower than others, and the oldest result may be on one of those.
        // Two jobs for each thread were not faster, but took more memory.
        let threads = self.pool.as_ref().map(ThreadPool::threads);
        let limit = threads.map_or(1, |threads| (3 * threads).div_ceil(2));
        self.results.len() >= limit || self.samples >= MAX_WAITING_SAMPLES
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    /// `samples` is the number of samples of all channels together that the job works on.
    pub fn add(&mut self, samples: usize, job: impl FnOnce() -> T + Send + 'static) {
        let result = match &self.pool {
            None => Pending::Ready(job()),
            Some(pool) => {
                let (sender, receiver) = mpsc::sync_channel(1);
                let wanted = Arc::downgrade(&self.wanted);
                pool.start(Box::new(move || {
                    if wanted.strong_count() == 0 {
                        return;
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    // Nobody waits for the result if the file was closed early.
                    let _ = sender.send(result);
                }));
                Pending::Running(receiver)
            }
        };
        self.samples += samples;
        self.results.push_back((samples, result));
    }

    pub fn add_ready(&mut self, result: T) {
        self.results.push_back((0, Pending::Ready(result)));
    }

    /// Waits for the oldest result.
    pub fn next(&mut self) -> Option<T> {
        let (samples, result) = self.results.pop_front()?;
        self.samples -= samples;
        Some(match result {
            Pending::Ready(result) => result,
            Pending::Running(receiver) => receiver
                .recv()
                .expect("every job sends a result")
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        })
    }

    /// Forgets all results, and the jobs that did not start yet.
    pub fn clear(&mut self) {
        self.results.clear();
        self.samples = 0;
        self.wanted = Arc::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn pool(threads: usize) -> ThreadPool {
        ThreadPool::new(NonZero::new(threads).unwrap()).unwrap()
    }

    #[test]
    fn results_keep_their_order() {
        let mut results = OrderedResults::new(Some(pool(4)));
        for i in 0..50 {
            results.add(1, move || {
                thread::sleep(Duration::from_millis(50 - i));
                i
            });
        }
        assert!((0..50).all(|i| results.next() == Some(i)));
        assert_eq!(results.next(), None);
    }

    #[test]
    fn large_jobs_limit_the_number_that_waits() {
        let mut results = OrderedResults::new(Some(pool(4)));
        for _ in 0..3 {
            assert!(!results.is_full());
            results.add(MAX_WAITING_SAMPLES / 3 + 1, || ());
        }
        assert!(results.is_full());
        results.next();
        assert!(!results.is_full());
    }

    #[test]
    fn cleared_jobs_do_not_start() {
        let mut results = OrderedResults::new(Some(pool(1)));
        let (release, wait) = mpsc::channel::<()>();
        let (start, started) = mpsc::channel();
        results.add(1, move || {
            start.send(()).unwrap();
            let _ = wait.recv();
        });
        started.recv().unwrap();
        let cleared = Arc::new(AtomicBool::new(false));
        let has_run = Arc::clone(&cleared);
        results.add(1, move || has_run.store(true, Ordering::Relaxed));
        results.clear();
        release.send(()).unwrap();
        // The only thread gets to this one last.
        results.add(1, || ());
        assert_eq!(results.next(), Some(()));
        assert!(!cleared.load(Ordering::Relaxed));
    }

    #[test]
    fn a_panic_reaches_the_caller_and_the_pool_survives() {
        let pool = pool(1);
        let mut results = OrderedResults::new(Some(pool.clone()));
        results.add(1, || panic!("expected by this test"));
        results.add(1, || 7);
        let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| results.next()));
        assert!(first.is_err());
        assert_eq!(results.next(), Some(7));
    }
}
