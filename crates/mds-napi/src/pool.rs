//! The process-wide pool of `send`: at most a fixed count of worker threads, made on
//! demand, and a bounded queue of rounds.
//!
//! One `send` call is one job: one round of requests. A worker takes the jobs of the
//! queue in order and ends when the queue is empty, so no thread waits with no work. A
//! job starts its round with its deadline; a round that starts past its deadline sends
//! nothing. Each job is settled exactly once: with the result of its round, with
//! `mds::resource_limit` when the queue is full, or with `mds::internal` when its round
//! panics or no thread can run it.
//!
//! The libuv thread pool of Node does no work for `send`, so a slow request never holds
//! a libuv thread.

use std::collections::VecDeque;
use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use mds::{FetchState, MdsError};
use mds_fetch::Delivery;

/// The most rounds that wait in the queue of the process pool.
pub const MAX_QUEUED_SENDS: usize = 256;

/// The most rounds that one worker thread runs. Then it gives its place to a new thread,
/// so the loop of each thread has a fixed bound.
const ROUNDS_PER_WORKER: usize = MAX_QUEUED_SENDS;

/// The round of a job, with its deadline and the delivery state of each request.
pub type Round = Box<dyn FnOnce(Instant, &[Delivery]) -> Result<FetchState, MdsError> + Send>;

/// The settle of a job: it gets the round result and the delivery state of each request.
pub type Settle = Box<dyn FnOnce(Result<FetchState, MdsError>, Vec<Delivery>) + Send>;

/// The start of a worker thread. The pool takes it in its constructor, so a test can
/// give a start that fails.
pub type Spawn = fn(Box<dyn FnOnce() + Send>) -> io::Result<()>;

/// One round of requests and the settle of its caller.
pub struct Job {
    deadline: Instant,
    delivery: Vec<Delivery>,
    round: Round,
    settle: Settle,
}

impl Job {
    #[must_use]
    pub fn new(deadline: Instant, request_count: usize, round: Round, settle: Settle) -> Self {
        Self {
            deadline,
            delivery: (0..request_count).map(|_| Delivery::default()).collect(),
            round,
            settle,
        }
    }

    /// Run the round and settle the job with its result. Returns `false` when the round
    /// or the settle panicked: the worker then ends.
    fn run(self) -> bool {
        let Job {
            deadline,
            delivery,
            round,
            settle,
        } = self;
        let (result, panicked) =
            match mds::host_panic::catching(AssertUnwindSafe(|| round(deadline, &delivery))) {
                Ok(result) => (result, false),
                Err(_) => (Err(MdsError::Internal), true),
            };
        let settled = mds::host_panic::catching(AssertUnwindSafe(move || settle(result, delivery)));
        !panicked && settled.is_ok()
    }

    /// Settle the job with `error`; its round never runs.
    fn fail(self, error: MdsError) {
        let Job {
            delivery, settle, ..
        } = self;
        let _ = mds::host_panic::catching(AssertUnwindSafe(move || settle(Err(error), delivery)));
    }
}

/// The pool: at most `max_workers` worker threads and at most `max_queued` waiting jobs.
pub struct SendPool {
    max_workers: usize,
    max_queued: usize,
    spawn: Spawn,
    inner: Mutex<Inner>,
}

struct Inner {
    queue: VecDeque<Job>,
    /// The worker threads that run, and the ones that are being started.
    workers: usize,
}

impl SendPool {
    /// A pool with no thread and an empty queue. `spawn` starts each worker thread.
    #[must_use]
    pub const fn new(max_workers: usize, max_queued: usize, spawn: Spawn) -> Self {
        Self {
            max_workers,
            max_queued,
            spawn,
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                workers: 0,
            }),
        }
    }

    /// Queue `job`, and start a worker when fewer than `max_workers` run. A full queue
    /// settles the job with `mds::resource_limit` at once, and its round never runs.
    pub fn submit(&'static self, job: Job) {
        let start = {
            let mut inner = self.lock();
            if inner.queue.len() >= self.max_queued {
                drop(inner);
                job.fail(MdsError::ResourceLimit {
                    message: format!(
                        "the native sender queues at most {} rounds",
                        self.max_queued
                    ),
                });
                return;
            }
            inner.queue.push_back(job);
            let start = inner.workers < self.max_workers;
            if start {
                inner.workers += 1;
            }
            start
        };
        if start {
            self.start_worker();
        }
    }

    /// Start a worker thread for a place that the caller counted. When no thread
    /// starts, the queued jobs wait for a worker that runs; with no worker, each one
    /// fails with `mds::internal`.
    fn start_worker(&'static self) {
        if (self.spawn)(Box::new(move || self.work())).is_ok() {
            return;
        }
        let orphans = {
            let mut inner = self.lock();
            inner.workers = inner.workers.saturating_sub(1);
            if inner.workers == 0 {
                std::mem::take(&mut inner.queue)
            } else {
                VecDeque::new()
            }
        };
        for job in orphans {
            job.fail(MdsError::Internal);
        }
    }

    /// The loop of one worker thread: at most `ROUNDS_PER_WORKER` jobs. A panic ends it.
    fn work(&'static self) {
        for _ in 0..ROUNDS_PER_WORKER {
            let Some(job) = self.next_job() else {
                return;
            };
            if !job.run() {
                break;
            }
        }
        self.retire();
    }

    /// The next job, or `None` when the queue is empty. With `None`, the worker is no
    /// longer counted.
    fn next_job(&self) -> Option<Job> {
        let mut inner = self.lock();
        let job = inner.queue.pop_front();
        if job.is_none() {
            inner.workers = inner.workers.saturating_sub(1);
        }
        job
    }

    /// End a worker that stops before the queue is empty: a new thread takes its place
    /// when jobs wait.
    fn retire(&'static self) {
        let replace = {
            let mut inner = self.lock();
            if inner.queue.is_empty() {
                inner.workers = inner.workers.saturating_sub(1);
                false
            } else {
                true
            }
        };
        if replace {
            self.start_worker();
        }
    }

    /// The state lock. No code panics while it holds the lock, so a poisoned lock holds
    /// a valid state.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The worker count, for the tests.
    #[cfg(test)]
    fn workers(&self) -> usize {
        self.lock().workers
    }
}

/// Start a worker thread named `mds-send`.
///
/// # Errors
///
/// The error of the operating system when it starts no thread.
pub fn spawn_named(work: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    thread::Builder::new()
        .name("mds-send".to_owned())
        .spawn(work)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::{spawn_named, Job, SendPool};
    use mds::{AllowItem, FetchContext, FetchState, MdsError, NetworkPolicy, RunKey, Step};
    use mds_fetch::{send_round_tracked, Delivery, Fetcher};
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::Arc;
    use std::thread::{self, ThreadId};
    use std::time::{Duration, Instant};

    /// The bound of each wait of a test.
    const WAIT: Duration = Duration::from_secs(5);

    /// A pool for one test. The pool lives to the end of the process.
    fn pool(workers: usize, queued: usize) -> &'static SendPool {
        Box::leak(Box::new(SendPool::new(workers, queued, spawn_named)))
    }

    /// A start that never starts a thread.
    fn no_thread(_work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        Err(std::io::Error::other("no thread"))
    }

    /// What a job reports: its round started (with the expired flag), or it settled
    /// (with the code of its error, or `None` for a state).
    #[derive(Debug, PartialEq)]
    enum Event {
        Started(usize, bool),
        Settled(usize, Option<String>),
    }

    /// Job `id` with a deadline `WAIT` from now. Its round reports its start and waits
    /// for `release` when it is given.
    fn job(id: usize, events: &Sender<Event>, release: Option<Receiver<()>>) -> Job {
        job_until(id, Instant::now() + WAIT, events, release)
    }

    fn job_until(
        id: usize,
        deadline: Instant,
        events: &Sender<Event>,
        release: Option<Receiver<()>>,
    ) -> Job {
        let started = events.clone();
        let settled = events.clone();
        Job::new(
            deadline,
            0,
            Box::new(move |deadline, _| {
                started
                    .send(Event::Started(id, Instant::now() >= deadline))
                    .unwrap();
                if let Some(release) = release {
                    release.recv_timeout(WAIT).unwrap();
                }
                Ok(FetchState::new())
            }),
            Box::new(move |result: Result<FetchState, MdsError>, _| {
                let code = result.err().map(|error| error.serialize().code);
                settled.send(Event::Settled(id, code)).unwrap();
            }),
        )
    }

    /// Report the thread that runs a job without a change to the pool.
    fn observe_worker(job: Job, workers: &Sender<ThreadId>) -> Job {
        let workers = workers.clone();
        let Job {
            deadline,
            delivery,
            round,
            settle,
        } = job;
        Job {
            deadline,
            delivery,
            round: Box::new(move |deadline, delivery| {
                workers.send(thread::current().id()).unwrap();
                round(deadline, delivery)
            }),
            settle,
        }
    }

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(WAIT).unwrap()
    }

    /// Wait until the pool counts no worker.
    fn wait_idle(pool: &SendPool) {
        let end = Instant::now() + WAIT;
        while pool.workers() != 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pool.workers(), 0);
    }

    /// TP-117: a job past the capacity of the queue fails with `mds::resource_limit`,
    /// and its round never runs. Control: the jobs under the capacity run in order.
    #[test]
    fn a_full_queue_refuses_a_round_that_then_never_runs() {
        let pool = pool(1, 2);
        let (events, seen) = channel();
        let (release, held) = channel();
        pool.submit(job(1, &events, Some(held)));
        assert_eq!(next(&seen), Event::Started(1, false));
        pool.submit(job(2, &events, None));
        pool.submit(job(3, &events, None));
        pool.submit(job(4, &events, None));
        assert_eq!(
            next(&seen),
            Event::Settled(4, Some("mds::resource_limit".to_owned()))
        );
        release.send(()).unwrap();
        let rest: Vec<Event> = (0..5).map(|_| next(&seen)).collect();
        assert_eq!(
            rest,
            [
                Event::Settled(1, None),
                Event::Started(2, false),
                Event::Settled(2, None),
                Event::Started(3, false),
                Event::Settled(3, None),
            ]
        );
        assert!(seen.recv_timeout(Duration::from_millis(100)).is_err());
        wait_idle(pool);
    }

    /// The queue message, as a binding shows it, names the limit only.
    #[test]
    fn the_queue_message_names_the_limit() {
        let pool = pool(1, 0);
        let (sender, receiver) = channel();
        pool.submit(Job::new(
            Instant::now() + WAIT,
            0,
            Box::new(|_, _| Ok(FetchState::new())),
            Box::new(move |result: Result<FetchState, MdsError>, _| {
                let shown = result.err().map(|error| error.serialize().message);
                sender.send(shown).unwrap();
            }),
        ));
        assert_eq!(
            receiver.recv_timeout(WAIT).unwrap().as_deref(),
            Some("resource limit exceeded: the native sender queues at most 0 rounds")
        );
    }

    /// At most the worker count of rounds run at once: a third round starts only when
    /// one of two held rounds ends. Control: the first two start at once.
    #[test]
    fn at_most_the_worker_count_of_rounds_run_at_once() {
        let pool = pool(2, 8);
        let (events, seen) = channel();
        let (release_one, held_one) = channel();
        let (release_two, held_two) = channel();
        pool.submit(job(1, &events, Some(held_one)));
        pool.submit(job(2, &events, Some(held_two)));
        let mut started = [next(&seen), next(&seen)];
        started.sort_by_key(|event| format!("{event:?}"));
        assert_eq!(
            started,
            [Event::Started(1, false), Event::Started(2, false)]
        );
        pool.submit(job(3, &events, None));
        assert!(
            seen.recv_timeout(Duration::from_millis(200)).is_err(),
            "the third round waits"
        );
        release_one.send(()).unwrap();
        assert_eq!(next(&seen), Event::Settled(1, None));
        assert_eq!(next(&seen), Event::Started(3, false));
        assert_eq!(next(&seen), Event::Settled(3, None));
        release_two.send(()).unwrap();
        assert_eq!(next(&seen), Event::Settled(2, None));
        wait_idle(pool);
    }

    /// A round that starts past its deadline is told so, and its round sends nothing.
    /// Control: a round with time left is not.
    #[test]
    fn a_round_past_its_deadline_starts_expired() {
        let pool = pool(1, 4);
        let (events, seen) = channel();
        pool.submit(job_until(1, Instant::now(), &events, None));
        assert_eq!(next(&seen), Event::Started(1, true));
        assert_eq!(next(&seen), Event::Settled(1, None));
        pool.submit(job(2, &events, None));
        assert_eq!(next(&seen), Event::Started(2, false));
        assert_eq!(next(&seen), Event::Settled(2, None));
        wait_idle(pool);
    }

    /// A round that panics settles with `mds::internal`, its worker ends, and the pool
    /// runs the next round on a new worker.
    #[test]
    fn a_panic_settles_its_round_as_internal_and_the_pool_goes_on() {
        let pool = pool(1, 4);
        let (events, seen) = channel();
        let settled = events.clone();
        pool.submit(Job::new(
            Instant::now() + WAIT,
            0,
            Box::new(|_, _| panic!("a planted panic of the test")),
            Box::new(move |result: Result<FetchState, MdsError>, _| {
                let code = result.err().map(|error| error.serialize().code);
                settled.send(Event::Settled(1, code)).unwrap();
            }),
        ));
        assert_eq!(
            next(&seen),
            Event::Settled(1, Some("mds::internal".to_owned()))
        );
        wait_idle(pool);
        pool.submit(job(2, &events, None));
        assert_eq!(next(&seen), Event::Started(2, false));
        assert_eq!(next(&seen), Event::Settled(2, None));
        wait_idle(pool);
    }

    #[test]
    fn a_replacement_drains_jobs_after_a_panic() {
        let pool = pool(1, 4);
        let (events, seen) = channel();
        let (workers, generations) = channel();
        let (release, held) = channel();
        let Job {
            deadline,
            delivery,
            round,
            settle,
        } = job(1, &events, Some(held));
        let first = Job {
            deadline,
            delivery,
            round: Box::new(move |deadline, delivery| {
                round(deadline, delivery)?;
                panic!("a planted panic of the test");
            }),
            settle,
        };
        pool.submit(observe_worker(first, &workers));
        assert_eq!(next(&seen), Event::Started(1, false));
        let original = generations.recv_timeout(WAIT).unwrap();
        pool.submit(observe_worker(job(2, &events, None), &workers));
        pool.submit(observe_worker(job(3, &events, None), &workers));
        release.send(()).unwrap();

        assert_eq!(
            next(&seen),
            Event::Settled(1, Some("mds::internal".to_owned()))
        );
        for id in 2..=3 {
            assert_eq!(next(&seen), Event::Started(id, false));
            assert_eq!(next(&seen), Event::Settled(id, None));
        }
        let replacement = generations.recv_timeout(WAIT).unwrap();
        assert_ne!(original, replacement);
        assert_eq!(generations.recv_timeout(WAIT).unwrap(), replacement);
        wait_idle(pool);
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn a_worker_is_replaced_after_256_rounds() {
        const FIRST_GENERATION: usize = 256;
        let pool = pool(1, 300);
        let (events, seen) = channel();
        let (workers, generations) = channel();
        let (release, held) = channel();
        pool.submit(observe_worker(job(1, &events, Some(held)), &workers));
        assert_eq!(next(&seen), Event::Started(1, false));
        let original = generations.recv_timeout(WAIT).unwrap();
        for id in 2..=300 {
            pool.submit(observe_worker(job(id, &events, None), &workers));
        }
        release.send(()).unwrap();
        assert_eq!(next(&seen), Event::Settled(1, None));

        let mut replacement = None;
        for id in 2..=300 {
            assert_eq!(next(&seen), Event::Started(id, false));
            assert_eq!(next(&seen), Event::Settled(id, None));
            let worker = generations.recv_timeout(WAIT).unwrap();
            let expected = if id <= FIRST_GENERATION {
                original
            } else {
                assert_ne!(worker, original, "round {id} must run on the replacement");
                *replacement.get_or_insert(worker)
            };
            assert_eq!(worker, expected, "worker for round {id}");
        }
        wait_idle(pool);
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn an_internal_error_preserves_which_requests_started() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let policy = NetworkPolicy::new(vec![AllowItem::parse(&origin).unwrap()]).unwrap();
        let ctx = FetchContext::new(policy.clone(), RunKey::from_bytes([7; 32]));
        let source =
            format!("---\ndata:\n  a: {{url: '{origin}/a'}}\n  b: {{url: '{origin}/b'}}\n---\n");
        let Step::Need(requests) = mds::compile_step_str(
            &source,
            None,
            None,
            mds::CompileOptions::default(),
            &ctx,
            &FetchState::new(),
        )
        .unwrap() else {
            panic!("expected a round");
        };
        assert_eq!(requests.len(), 2);
        let fetcher = Fetcher::new(Arc::new(policy), &[]).unwrap();
        let make_job = || {
            let (settled, result) = channel();
            let requests = requests.clone();
            let fetcher = fetcher.clone().with_deadline(Duration::from_secs(1));
            let job = Job::new(
                Instant::now() + WAIT,
                requests.len(),
                Box::new(move |deadline, delivery| {
                    send_round_tracked(
                        &fetcher,
                        &requests[..1],
                        deadline,
                        FetchState::new(),
                        &delivery[..1],
                    )?;
                    panic!("a planted panic after the first send");
                }),
                Box::new(move |result, delivery| {
                    let flags: Vec<_> = delivery.iter().map(Delivery::may_have_sent).collect();
                    settled
                        .send((result.unwrap_err().serialize().code, flags))
                        .unwrap();
                }),
            );
            (job, result)
        };

        let failing = Box::leak(Box::new(SendPool::new(1, 4, no_thread)));
        let (job, seen) = make_job();
        failing.submit(job);
        assert_eq!(
            seen.recv_timeout(WAIT).unwrap(),
            ("mds::internal".to_owned(), vec![false, false])
        );
        assert_eq!(failing.workers(), 0);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        let working = pool(1, 4);
        let (job, seen) = make_job();
        working.submit(job);
        assert_eq!(
            seen.recv_timeout(WAIT).unwrap(),
            ("mds::internal".to_owned(), vec![true, false])
        );
        let (stream, _) = listener.accept().unwrap();
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut head = [0; 4];
        stream.take(4).read_exact(&mut head).unwrap();
        assert_eq!(&head, b"GET ");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        wait_idle(working);
    }
}
