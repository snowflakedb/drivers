use std::ffi::CString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};
use std::thread::ThreadId;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::mpsc;
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

use crate::logging::{CLogCallback, NormalizedEvent, WIRE_LEVEL_WARN, normalize_event};

pub const DEFAULT_ASYNC_QUEUE_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const DRAIN_THREAD_NAME: &str = "sf-log-drain";

type LogCallback = Box<dyn Fn(NormalizedEvent) + Send>;

fn to_c_string(text: String) -> CString {
    CString::new(text).unwrap_or_else(|err| {
        let mut bytes = err.into_vec();
        for byte in &mut bytes {
            if *byte == 0 {
                *byte = b'?';
            }
        }
        CString::new(bytes).unwrap_or_default()
    })
}

enum DrainMsg {
    Event(NormalizedEvent),
    Flush(std::sync::mpsc::SyncSender<()>),
}

struct QueueCounters {
    queued_bytes: usize,
    dropped: u64,
}

struct SharedState {
    counters: Mutex<QueueCounters>,
    max_bytes: usize,
    high_water_bytes: usize,
    low_water_bytes: usize,
}

impl SharedState {
    fn new(max_bytes: usize) -> Self {
        let max_bytes = max_bytes.max(1);
        Self {
            counters: Mutex::new(QueueCounters {
                queued_bytes: 0,
                dropped: 0,
            }),
            max_bytes,
            high_water_bytes: max_bytes - max_bytes / 5,
            low_water_bytes: max_bytes / 2,
        }
    }

    fn try_reserve_bytes(&self, bytes: usize, level: u32) -> bool {
        let limit = if level <= WIRE_LEVEL_WARN {
            self.max_bytes
        } else {
            self.high_water_bytes
        };
        let mut counters = self.counters.lock();
        match counters.queued_bytes.checked_add(bytes) {
            Some(next) if next <= limit => {
                counters.queued_bytes = next;
                true
            }
            _ => {
                counters.dropped = counters.dropped.saturating_add(1);
                false
            }
        }
    }

    fn release_and_take_dropped(&self, bytes: usize) -> u64 {
        let mut counters = self.counters.lock();
        counters.queued_bytes = counters.queued_bytes.saturating_sub(bytes);
        if counters.queued_bytes <= self.low_water_bytes {
            std::mem::take(&mut counters.dropped)
        } else {
            0
        }
    }

    fn take_dropped(&self) -> u64 {
        std::mem::take(&mut self.counters.lock().dropped)
    }
}

struct PendingWorker {
    rx: mpsc::UnboundedReceiver<DrainMsg>,
    callback: LogCallback,
    shared: Arc<SharedState>,
}

impl PendingWorker {
    fn run(mut self) {
        while let Some(msg) = self.rx.blocking_recv() {
            match msg {
                DrainMsg::Event(event) => {
                    let dropped = self.shared.release_and_take_dropped(event.approx_bytes());
                    deliver_isolated(&self.callback, event);
                    emit_drop_summary(&self.callback, dropped);
                }
                DrainMsg::Flush(reply) => {
                    emit_drop_summary(&self.callback, self.shared.take_dropped());
                    let _ = reply.send(());
                }
            }
        }
        emit_drop_summary(&self.callback, self.shared.take_dropped());
    }
}

struct AsyncLogWorker {
    thread_id: OnceLock<ThreadId>,
    pending: Mutex<Option<PendingWorker>>,
}

impl AsyncLogWorker {
    fn new(
        rx: mpsc::UnboundedReceiver<DrainMsg>,
        callback: LogCallback,
        shared: Arc<SharedState>,
    ) -> Self {
        Self {
            thread_id: OnceLock::new(),
            pending: Mutex::new(Some(PendingWorker {
                rx,
                callback,
                shared,
            })),
        }
    }

    fn is_current_thread(&self) -> bool {
        self.thread_id
            .get()
            .is_some_and(|&id| id == std::thread::current().id())
    }

    fn is_started(&self) -> bool {
        self.thread_id.get().is_some()
    }

    fn ensure_started(&self) {
        if self.is_started() {
            return;
        }
        let spawn_err = {
            let mut pending = self.pending.lock();
            let Some(worker) = pending.take() else {
                return;
            };
            match std::thread::Builder::new()
                .name(DRAIN_THREAD_NAME.to_owned())
                .spawn(move || worker.run())
            {
                Ok(handle) => {
                    let _ = self.thread_id.set(handle.thread().id());
                    None
                }
                Err(err) => Some(err),
            }
        };
        if let Some(err) = spawn_err {
            crate::log_foreign_error!(err, "sf_core failed to spawn async log drain thread");
        }
    }
}

struct AsyncLogSink {
    tx: mpsc::UnboundedSender<DrainMsg>,
    shared: Arc<SharedState>,
    worker: AsyncLogWorker,
}

impl AsyncLogSink {
    fn new(callback: LogCallback, max_bytes: usize) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(SharedState::new(max_bytes));
        let worker = AsyncLogWorker::new(rx, callback, Arc::clone(&shared));
        Arc::new(Self { tx, shared, worker })
    }

    fn enqueue_with(&self, build: impl FnOnce() -> NormalizedEvent) {
        if self.worker.is_current_thread() || self.tx.is_closed() {
            return;
        }
        self.worker.ensure_started();
        if self.tx.is_closed() {
            return;
        }
        let event = build();
        if self
            .shared
            .try_reserve_bytes(event.approx_bytes(), event.level)
        {
            let _ = self.tx.send(DrainMsg::Event(event));
        }
    }

    fn flush(&self, timeout: Duration) -> bool {
        if self.worker.is_current_thread() || self.tx.is_closed() {
            return false;
        }
        if !self.worker.is_started() {
            return true;
        }
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        if self.tx.send(DrainMsg::Flush(reply_tx)).is_err() {
            return false;
        }
        reply_rx.recv_timeout(timeout).is_ok()
    }
}

fn emit_drop_summary(callback: &LogCallback, count: u64) {
    if count == 0 {
        return;
    }
    deliver_isolated(
        callback,
        NormalizedEvent {
            level: WIRE_LEVEL_WARN,
            message: format!("Dropped {count} log event(s) due to log queue overflow"),
            file: String::new(),
            line: 0,
            function: String::new(),
            logger_name: String::new(),
        },
    );
}

fn deliver_isolated(callback: &LogCallback, event: NormalizedEvent) {
    let _ = catch_unwind(AssertUnwindSafe(|| callback(event)));
}

#[derive(Clone)]
pub struct LogFlushHandle {
    sink: Arc<AsyncLogSink>,
}

impl LogFlushHandle {
    /// Point-in-time barrier that waits up to `timeout` for previously queued events to be
    /// delivered. Does not stop or join the detached drain thread.
    pub fn flush(&self, timeout: Duration) -> bool {
        self.sink.flush(timeout)
    }
}

/// Delivers normalized tracing events to a wrapper callback on a single background thread.
///
/// The drain thread spawns lazily on the first emitted event and runs detached; dropping the layer
/// and all [`LogFlushHandle`] clones closes the channel without blocking on final drain or
/// callback drop, so wrappers with runtime-bound callbacks own teardown guards. Callers are
/// responsible for multi-process safety and cannot use an instance across `fork()` once an event
/// has been emitted. Same-thread re-entrant logs from the drain thread are suppressed; logs
/// emitted from other threads (including async runtime workers) re-enter the bounded queue.
pub struct AsyncCallbackLayer {
    sink: Arc<AsyncLogSink>,
}

impl AsyncCallbackLayer {
    pub fn new(callback: impl Fn(NormalizedEvent) + Send + 'static) -> (Self, LogFlushHandle) {
        Self::with_max_bytes(callback, DEFAULT_ASYNC_QUEUE_MAX_BYTES)
    }

    pub fn with_max_bytes(
        callback: impl Fn(NormalizedEvent) + Send + 'static,
        max_bytes: usize,
    ) -> (Self, LogFlushHandle) {
        let sink = AsyncLogSink::new(Box::new(callback), max_bytes);
        let flush_handle = LogFlushHandle {
            sink: Arc::clone(&sink),
        };
        (Self { sink }, flush_handle)
    }

    pub fn from_c(callback: CLogCallback) -> (Self, LogFlushHandle) {
        Self::new(move |fields| {
            let [message, filename, function, logger_name] = [
                fields.message,
                fields.file,
                fields.function,
                fields.logger_name,
            ]
            .map(to_c_string);
            // SAFETY: all four CStrings remain alive on the stack for the duration of the FFI call,
            // and the caller of `from_c` provides a callback valid to invoke on the drain thread.
            unsafe {
                callback(
                    fields.level,
                    message.as_ptr(),
                    filename.as_ptr(),
                    fields.line,
                    function.as_ptr(),
                    logger_name.as_ptr(),
                );
            }
        })
    }
}

impl<S: Subscriber> Layer<S> for AsyncCallbackLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        self.sink.enqueue_with(|| normalize_event(event));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::ThreadId;
    use std::time::Duration;

    use tracing_subscriber::layer::SubscriberExt;

    use super::{AsyncCallbackLayer, LogFlushHandle, SharedState, to_c_string};
    use crate::logging::NormalizedEvent;

    const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

    struct ClearOnDrop<T>(Arc<Mutex<Option<T>>>);

    impl<T> Drop for ClearOnDrop<T> {
        fn drop(&mut self) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }

    fn with_layer(layer: AsyncCallbackLayer, f: impl FnOnce()) {
        let _callsite_interest = crate::logging::per_thread_callsite_interest();
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), f);
    }

    fn gated_callback(
        delivered: &Arc<Mutex<Vec<String>>>,
    ) -> (
        impl Fn(NormalizedEvent) + Send + Sync + 'static,
        mpsc::Sender<()>,
        mpsc::Receiver<()>,
    ) {
        let (gate_tx, gate_rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::channel();
        let gate_rx = Mutex::new(Some(gate_rx));
        let seen = Arc::clone(delivered);
        let cb = move |event: NormalizedEvent| {
            if let Some(rx) = gate_rx.lock().unwrap().take() {
                let _ = started_tx.send(());
                let _ = rx.recv();
            }
            seen.lock().unwrap().push(event.message);
        };
        (cb, gate_tx, started_rx)
    }

    fn measure_event_bytes(payload_len: usize) -> usize {
        let measured = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&measured);
        let (layer, flush) = AsyncCallbackLayer::new(move |event| {
            *slot.lock().unwrap() = Some(event.approx_bytes());
        });
        with_layer(layer, || {
            tracing::info!("{}", "m".repeat(payload_len));
        });
        assert!(flush.flush(FLUSH_TIMEOUT));
        measured.lock().unwrap().expect("measured event")
    }

    #[test]
    fn delivers_events_in_fifo_order_off_emitting_thread() {
        let events = Arc::new(Mutex::new(Vec::<(String, ThreadId)>::new()));
        let seen = Arc::clone(&events);
        let (layer, flush) = AsyncCallbackLayer::new(move |event| {
            seen.lock()
                .unwrap()
                .push((event.message, std::thread::current().id()));
        });

        let producer_tid = std::thread::current().id();
        with_layer(layer, || {
            for i in 0..20 {
                tracing::info!("msg-{i}");
            }
        });

        assert!(flush.flush(FLUSH_TIMEOUT));
        let delivered = events.lock().unwrap();
        let messages: Vec<&str> = delivered.iter().map(|(msg, _)| msg.as_str()).collect();
        let expected: Vec<String> = (0..20).map(|i| format!("msg-{i}")).collect();
        assert_eq!(messages, expected);
        assert!(delivered.iter().all(|(_, tid)| *tid != producer_tid));
    }

    #[test]
    fn flush_succeeds_immediately_when_no_events_were_emitted() {
        let (layer, flush) = AsyncCallbackLayer::new(|_| {});
        assert!(flush.flush(FLUSH_TIMEOUT));
        assert!(!layer.sink.worker.is_started());
        assert!(layer.sink.worker.pending.lock().is_some());
    }

    #[test]
    fn isolates_panicking_callback_and_continues_delivering() {
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&delivered);
        let (layer, flush) = AsyncCallbackLayer::new(move |event| {
            assert_ne!(event.message, "boom");
            seen.lock().unwrap().push(event.message);
        });

        with_layer(layer, || {
            tracing::info!("before");
            tracing::info!("boom");
            tracing::info!("after");
        });

        assert!(flush.flush(FLUSH_TIMEOUT));
        assert_eq!(delivered.lock().unwrap().as_slice(), &["before", "after"]);
    }

    #[test]
    fn reentrant_flush_from_callback_returns_false_without_deadlocking() {
        let handle_slot: Arc<Mutex<Option<LogFlushHandle>>> = Arc::default();
        let _clear = ClearOnDrop(Arc::clone(&handle_slot));
        let inner_result = Arc::new(Mutex::new(None));

        let slot_for_cb = Arc::clone(&handle_slot);
        let result_for_cb = Arc::clone(&inner_result);
        let (layer, flush) = AsyncCallbackLayer::new(move |_event| {
            let res = slot_for_cb
                .lock()
                .unwrap()
                .as_ref()
                .expect("flush handle set before emit")
                .flush(FLUSH_TIMEOUT);
            *result_for_cb.lock().unwrap() = Some(res);
        });
        *handle_slot.lock().unwrap() = Some(flush.clone());

        with_layer(layer, || tracing::info!("trigger"));

        assert!(flush.flush(FLUSH_TIMEOUT));
        assert_eq!(*inner_result.lock().unwrap(), Some(false));
    }

    #[test]
    fn dropping_handles_shuts_down_drain_thread_and_releases_callback() {
        struct DropSignal(mpsc::Sender<()>);
        impl Drop for DropSignal {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }

        let (tx, rx) = mpsc::channel();
        let signal = DropSignal(tx);
        let (layer, flush) = AsyncCallbackLayer::new(move |_event| {
            let _keep_alive = &signal;
        });

        with_layer(layer, || tracing::info!("start drain thread"));
        assert!(flush.flush(FLUSH_TIMEOUT));
        drop(flush);

        rx.recv_timeout(FLUSH_TIMEOUT)
            .expect("drain thread should exit and drop callback once all handles are dropped");
    }

    #[test]
    fn worker_is_spawned_lazily_on_first_event() {
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&delivered);
        let (layer, flush) = AsyncCallbackLayer::new(move |event| {
            seen.lock().unwrap().push(event.message);
        });

        assert!(!layer.sink.worker.is_started());
        assert!(layer.sink.worker.pending.lock().is_some());

        let sink = Arc::clone(&layer.sink);
        with_layer(layer, || tracing::info!("first_event"));

        assert!(sink.worker.is_started());
        assert!(sink.worker.pending.lock().is_none());
        assert!(flush.flush(FLUSH_TIMEOUT));
        assert_eq!(delivered.lock().unwrap().as_slice(), &["first_event"]);
    }

    #[test]
    fn enforces_byte_budget_with_priority_shedding_and_reports_drops() {
        let unit = measure_event_bytes(100) + 4;
        let max_bytes = unit * 10;
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let (cb, gate_tx, started_rx) = gated_callback(&delivered);
        let (layer, flush) = AsyncCallbackLayer::with_max_bytes(cb, max_bytes);

        with_layer(layer, || {
            tracing::info!("seed");
            started_rx.recv_timeout(FLUSH_TIMEOUT).unwrap();

            for i in 0..8 {
                tracing::info!("info_{i:02}_{}", "i".repeat(92));
            }
            tracing::info!("shed_info_{}", "x".repeat(90));
            tracing::debug!("shed_debug_{}", "d".repeat(89));
            tracing::warn!("kept_warn_{}", "w".repeat(90));
            tracing::error!("kept_error_{}", "e".repeat(89));
            tracing::error!("dropped_over_max_{}", "z".repeat(83));
        });

        gate_tx.send(()).unwrap();
        assert!(flush.flush(FLUSH_TIMEOUT));

        let messages = delivered.lock().unwrap();
        assert!(messages.iter().any(|m| m.starts_with("info_07_")));
        assert!(!messages.iter().any(|m| m.starts_with("shed_info_")));
        assert!(!messages.iter().any(|m| m.starts_with("shed_debug_")));
        assert!(messages.iter().any(|m| m.starts_with("kept_warn_")));
        assert!(messages.iter().any(|m| m.starts_with("kept_error_")));
        assert!(!messages.iter().any(|m| m.starts_with("dropped_over_max_")));
        assert!(
            messages
                .iter()
                .any(|m| m == "Dropped 3 log event(s) due to log queue overflow")
        );
    }

    #[test]
    fn flush_times_out_while_blocked_at_full_budget_then_succeeds_on_drain() {
        let unit = measure_event_bytes(200) + 4;
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let (cb, gate_tx, started_rx) = gated_callback(&delivered);
        let (layer, flush) = AsyncCallbackLayer::with_max_bytes(cb, unit);

        with_layer(layer, || {
            tracing::error!("seed");
            started_rx.recv_timeout(FLUSH_TIMEOUT).unwrap();
            tracing::error!("fills_{}", "a".repeat(194));
            tracing::error!("overflow_{}", "b".repeat(191));
        });

        assert!(!flush.flush(Duration::from_millis(50)));
        gate_tx.send(()).unwrap();
        assert!(flush.flush(FLUSH_TIMEOUT));

        let messages = delivered.lock().unwrap();
        assert!(messages.iter().any(|m| m.starts_with("fills_")));
        assert!(!messages.iter().any(|m| m.starts_with("overflow_")));
    }

    #[test]
    fn coalesces_drop_summaries_until_backlog_falls_below_low_water() {
        let state = SharedState::new(1000);
        for _ in 0..8 {
            assert!(state.try_reserve_bytes(100, 2));
        }
        assert!(!state.try_reserve_bytes(100, 2));
        assert!(!state.try_reserve_bytes(100, 2));

        assert_eq!(state.release_and_take_dropped(100), 0);
        assert_eq!(state.release_and_take_dropped(100), 0);
        assert_eq!(state.release_and_take_dropped(100), 2);
        assert_eq!(state.release_and_take_dropped(100), 0);
    }

    #[test]
    fn flush_reports_drops_for_oversized_events() {
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&delivered);
        let (layer, flush) = AsyncCallbackLayer::with_max_bytes(
            move |event| seen.lock().unwrap().push(event.message),
            16,
        );

        with_layer(layer, || {
            tracing::error!("oversized_message_exceeding_budget");
        });

        assert!(flush.flush(FLUSH_TIMEOUT));
        assert_eq!(
            delivered.lock().unwrap().as_slice(),
            &["Dropped 1 log event(s) due to log queue overflow"]
        );
    }

    #[test]
    fn to_c_string_replaces_interior_nul_bytes_instead_of_dropping_message() {
        assert_eq!(
            to_c_string("select '\0' from t".to_owned()),
            c"select '?' from t".to_owned()
        );
        assert_eq!(to_c_string("a\0\0b\0".to_owned()), c"a??b?".to_owned());
        assert_eq!(to_c_string(String::new()), c"".to_owned());
        assert_eq!(to_c_string("plain".to_owned()), c"plain".to_owned());
    }
}
