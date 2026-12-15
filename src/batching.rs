//! Bounded request collection. The model keeps each request's numeric layout.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};

use crate::diagnostics::Fault;
use crate::domain::SystemOneRequest;
use crate::service::RuntimeUnavailable;

pub const MAX_BATCH: usize = 8;
pub const QUEUE_CAPACITY: usize = 32;
pub const COLLECT_WINDOW: Duration = Duration::from_millis(2);
const START_DEADLINE: Duration = Duration::from_secs(1);
// The worker uses at most 180 seconds, including pipe writes. Leave one second
// for its failure report before the caller's wait expires.
const RESULT_DEADLINE: Duration = Duration::from_secs(181);

enum Event {
    Started,
    Finished(Result<Value, (Fault, String)>),
}

struct Job {
    request: SystemOneRequest,
    reply: mpsc::Sender<Event>,
    cancelled: Arc<AtomicBool>,
    queued_at: Instant,
    expires: Instant,
}

#[derive(Default)]
pub struct Metrics {
    requests: AtomicUsize,
    batches: AtomicUsize,
    largest: AtomicUsize,
    unique: AtomicUsize,
    queue_wait_us: AtomicU64,
    queue_wait_max_us: AtomicU64,
    queue_started: AtomicUsize,
    expired: AtomicUsize,
    rejected: AtomicUsize,
}

impl Metrics {
    pub fn snapshot(&self) -> Value {
        json!({"mode":"independent-graphs", "max_requests":MAX_BATCH,
            "queue_capacity":QUEUE_CAPACITY, "collect_window_ms":COLLECT_WINDOW.as_millis(),
            "row_pass_token_budget":16384, "queued_start_deadline_ms":START_DEADLINE.as_millis(),
            "requests":self.requests.load(Ordering::Relaxed), "batches":self.batches.load(Ordering::Relaxed),
            "largest_batch":self.largest.load(Ordering::Relaxed), "unique_executions":self.unique.load(Ordering::Relaxed),
            "queue_wait": {"boundary":"accepted queue submission to worker batch start; includes collection window",
                "started":self.queue_started.load(Ordering::Relaxed),
                "total_us":self.queue_wait_us.load(Ordering::Relaxed),
                "max_us":self.queue_wait_max_us.load(Ordering::Relaxed),
                "expired_before_start":self.expired.load(Ordering::Relaxed),
                "full_or_stopped":self.rejected.load(Ordering::Relaxed)}})
    }
    pub fn add_unique(&self, count: usize) {
        self.unique.fetch_add(count, Ordering::Relaxed);
    }
}

pub struct BatchQueue {
    sender: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
    pub metrics: Arc<Metrics>,
}

impl BatchQueue {
    pub fn new<F>(mut execute: F, metrics: Arc<Metrics>) -> Self
    where
        F: FnMut(Vec<SystemOneRequest>) -> Result<Vec<Value>> + Send + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let counters = metrics.clone();
        let thread = std::thread::spawn(move || run(receiver, &mut execute, counters));
        Self {
            sender: Some(sender),
            thread: Some(thread),
            metrics,
        }
    }

    pub fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub fn submit(&self, request: &SystemOneRequest) -> Result<Value> {
        self.submit_with_deadlines(request, START_DEADLINE, RESULT_DEADLINE)
    }

    fn submit_with_deadlines(
        &self,
        request: &SystemOneRequest,
        start: Duration,
        result: Duration,
    ) -> Result<Value> {
        let (reply, receive) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let queued_at = Instant::now();
        self.sender
            .as_ref()
            .expect("active queue")
            .try_send(Job {
                request: request.clone(),
                reply,
                cancelled: cancelled.clone(),
                queued_at,
                expires: queued_at + start,
            })
            .map_err(|error| {
                self.metrics.rejected.fetch_add(1, Ordering::Relaxed);
                match error {
                    mpsc::TrySendError::Full(_) => RuntimeUnavailable::error(
                        Fault::RequestBusy,
                        "Kev request queue is full; retry the request",
                    ),
                    mpsc::TrySendError::Disconnected(_) => RuntimeUnavailable::error(
                        Fault::ServiceDegraded,
                        "Kev request queue stopped; restart with decfit up",
                    ),
                }
            })?;
        let event = receive.recv_timeout(start).map_err(|error| {
            cancelled.store(true, Ordering::Release);
            match error {
                mpsc::RecvTimeoutError::Timeout => RuntimeUnavailable::error(
                    Fault::QueueTimeout,
                    "Kev queued request did not start before its deadline; retry the request",
                ),
                mpsc::RecvTimeoutError::Disconnected => RuntimeUnavailable::error(
                    Fault::ServiceDegraded,
                    "Kev request queue disconnected",
                ),
            }
        })?;
        let value = match event {
            Event::Started => receive.recv_timeout(result).map_err(|error| {
                cancelled.store(true, Ordering::Release);
                match error {
                    mpsc::RecvTimeoutError::Timeout => RuntimeUnavailable::error(
                        Fault::RequestTimeout,
                        "Kev batched request exceeded its result deadline",
                    ),
                    mpsc::RecvTimeoutError::Disconnected => RuntimeUnavailable::error(
                        Fault::ServiceDegraded,
                        "Kev batch worker disconnected",
                    ),
                }
            })?,
            finished => finished,
        };
        match value {
            Event::Finished(Ok(value)) => Ok(value),
            Event::Finished(Err((fault, error))) => Err(RuntimeUnavailable::error(fault, error)),
            Event::Started => Err(RuntimeUnavailable::error(
                Fault::ServiceDegraded,
                "Kev queue returned an invalid event",
            )),
        }
    }
}

fn run<F>(receive: Receiver<Job>, execute: &mut F, metrics: Arc<Metrics>)
where
    F: FnMut(Vec<SystemOneRequest>) -> Result<Vec<Value>>,
{
    while let Ok(first) = receive.recv() {
        let deadline = Instant::now() + COLLECT_WINDOW;
        let mut jobs = vec![first];
        while jobs.len() < MAX_BATCH {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            match receive.recv_timeout(wait) {
                Ok(job) => jobs.push(job),
                Err(_) => break,
            }
        }
        jobs.retain(|job| {
            if job.cancelled.load(Ordering::Acquire) || Instant::now() >= job.expires {
                metrics.expired.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            if job.reply.send(Event::Started).is_err() {
                return false;
            }
            let wait_us = job.queued_at.elapsed().as_micros().min(u64::MAX as u128) as u64;
            metrics.queue_wait_us.fetch_add(wait_us, Ordering::Relaxed);
            metrics
                .queue_wait_max_us
                .fetch_max(wait_us, Ordering::Relaxed);
            metrics.queue_started.fetch_add(1, Ordering::Relaxed);
            true
        });
        if jobs.is_empty() {
            continue;
        }
        metrics.requests.fetch_add(jobs.len(), Ordering::Relaxed);
        metrics.batches.fetch_add(1, Ordering::Relaxed);
        metrics.largest.fetch_max(jobs.len(), Ordering::Relaxed);
        let requests = jobs.iter().map(|job| job.request.clone()).collect();
        match execute(requests) {
            Ok(values) if values.len() == jobs.len() => {
                for (job, value) in jobs.into_iter().zip(values) {
                    let _ = job.reply.send(Event::Finished(Ok(value)));
                }
            }
            result => {
                let error = match result {
                    Err(error) => (
                        error
                            .downcast_ref::<Fault>()
                            .copied()
                            .unwrap_or(Fault::Unknown),
                        format!("Kev batch execution failed: {error:#}"),
                    ),
                    Ok(_) => (
                        Fault::ServiceDegraded,
                        "Kev batch returned the wrong result count".to_owned(),
                    ),
                };
                for job in jobs {
                    let _ = job.reply.send(Event::Finished(Err(error.clone())));
                }
            }
        }
    }
}

impl Drop for BatchQueue {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
