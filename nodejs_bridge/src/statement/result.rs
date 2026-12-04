use crate::BRIDGE;
use crate::error::{BridgeError, ToJsError};
use crate::rows::StreamState;
use crate::session::Session;
use crate::session_params::KnownSessionParameters;
use napi::bindgen_prelude::spawn;
use napi::tokio::sync::{Mutex as AsyncMutex, Notify, OnceCell};
use sf_core::apis::database_driver_v1::{
    AsyncArrowBatchFetcher, ExecuteQueryResult, ResultSetDescriptor, ResultSetInfo,
};
use sf_core::handle_manager::Handle;
use sf_core::utils::sync::MutexRecoverExt;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// A write-once cell holding the result value, readable synchronously once
/// filled. `.get()` is a non-blocking sync read: `None` until resolved, then
/// `Some(Ok)` on success or `Some(Err)` on failure.
///
/// The value is stored in a [`OnceCell`] and set by the background task
/// spawned in [`Self::from_future`]. A [`Notify`] wakes any tasks parked in
/// [`Self::ready`] the moment the cell is filled.
#[derive(Clone)]
pub(super) struct StatementResult {
    cell: Arc<OnceCell<Result<ResultValue, BridgeError>>>,
    ready: Arc<Notify>,
}

pub(crate) enum ResultValue {
    QueryResult(Box<QueryResult>),
    AsyncSubmitted { query_id: String },
}

pub(crate) struct QueryResult {
    current: Mutex<Arc<CoreResultSet>>,
    pub(crate) session_params: Arc<KnownSessionParameters>,
    multi: Option<MultiStatementCursor>,
    conn_handle: Handle,
}

/// `next_result` replaces it as a whole, so a reader never sees a half-updated result
pub(crate) struct CoreResultSet {
    handle: Mutex<Option<Handle>>,
    pub(crate) descriptor: ResultSetDescriptor,
    pub(crate) stream_state: Arc<StreamState>,
}

struct MultiStatementCursor {
    query_ids: Vec<String>,
    index: AtomicUsize,
    advancing_mutex: AsyncMutex<()>,
}

impl StatementResult {
    pub(super) fn from_future(
        session: Session,
        future: impl Future<Output = Result<ResultValue, BridgeError>> + Send + 'static,
    ) -> Self {
        let cell = Arc::new(OnceCell::new());
        let ready = Arc::new(Notify::new());

        spawn({
            let cell = Arc::clone(&cell);
            let ready = Arc::clone(&ready);
            async move {
                let result = future.await;
                if let Some((exception_type, error_source)) =
                    result.as_ref().err().and_then(ToJsError::telemetry)
                {
                    session.record_wrapper_error(exception_type, error_source);
                }
                let _ = cell.set(result);
                ready.notify_waiters();
            }
        });

        Self { cell, ready }
    }

    pub(super) async fn ready(&self) -> Result<&ResultValue, BridgeError> {
        loop {
            let notified = self.ready.notified();
            if let Some(result) = self.cell.get() {
                return result
                    .as_ref()
                    .map_err(|e| BridgeError::Reported(Arc::new(e.clone())));
            }
            notified.await;
        }
    }

    pub(super) fn get(&self) -> Option<Result<&ResultValue, BridgeError>> {
        self.cell.get().map(|result| {
            result
                .as_ref()
                .map_err(|e| BridgeError::Reported(Arc::new(e.clone())))
        })
    }
}

impl ResultValue {
    pub(crate) async fn from_execute_result(
        result: ExecuteQueryResult,
        conn_handle: Handle,
    ) -> Result<Self, BridgeError> {
        let query_result = QueryResult::from_execute_result(result, conn_handle).await?;
        Ok(Self::QueryResult(Box::new(query_result)))
    }

    pub(crate) fn query_id(&self) -> String {
        match self {
            Self::QueryResult(query_result) => query_result.query_id(),
            Self::AsyncSubmitted { query_id } => query_id.clone(),
        }
    }

    pub(crate) fn query_result(&self) -> Option<&QueryResult> {
        match self {
            Self::QueryResult(query_result) => Some(query_result),
            Self::AsyncSubmitted { .. } => None,
        }
    }
}

impl CoreResultSet {
    fn new(info: ResultSetInfo, stream: AsyncArrowBatchFetcher) -> Self {
        Self {
            handle: Mutex::new(Some(info.handle)),
            stream_state: Arc::new(StreamState::new(stream, &info.descriptor.columns)),
            descriptor: info.descriptor,
        }
    }

    async fn open(info: ResultSetInfo) -> Result<Self, BridgeError> {
        let handle = info.handle;
        let stream = BRIDGE
            .driver
            .result_set_get_async_stream(handle)
            .await
            .inspect_err(|_| {
                let _ = BRIDGE.driver.result_set_release(handle);
            })?;
        Ok(Self::new(info, stream))
    }

    fn release(&self) {
        if let Some(handle) = self.handle.lock_recover().take() {
            let _ = BRIDGE.driver.result_set_release(handle);
        }
    }
}

impl Drop for CoreResultSet {
    fn drop(&mut self) {
        self.release();
    }
}

impl QueryResult {
    async fn from_execute_result(
        result: ExecuteQueryResult,
        conn_handle: Handle,
    ) -> Result<Self, BridgeError> {
        let (info, multi) = match result {
            ExecuteQueryResult::Single { info, .. } => (info, None),
            ExecuteQueryResult::Multi { query_ids, .. } => {
                let first_query_id = query_ids.first().cloned().ok_or_else(|| {
                    BridgeError::Message(
                        "multi-statement result contained no child query IDs".to_string(),
                    )
                })?;
                (
                    result_set_info(conn_handle, &first_query_id).await?,
                    Some(MultiStatementCursor::new(query_ids)),
                )
            }
        };
        let (session_params, stream) = async {
            let session_params = KnownSessionParameters::from_connection(conn_handle).await?;
            let stream = BRIDGE
                .driver
                .result_set_get_async_stream(info.handle)
                .await?;
            Ok::<_, BridgeError>((session_params, stream))
        }
        .await
        .inspect_err(|_| {
            let _ = BRIDGE.driver.result_set_release(info.handle);
        })?;
        Ok(Self {
            current: Mutex::new(Arc::new(CoreResultSet::new(info, stream))),
            session_params: Arc::new(session_params),
            multi,
            conn_handle,
        })
    }

    pub(crate) fn current(&self) -> Arc<CoreResultSet> {
        Arc::clone(&self.current.lock_recover())
    }

    pub(crate) fn query_id(&self) -> String {
        match &self.multi {
            Some(multi) => multi.current_query_id().to_owned(),
            None => self.current().descriptor.query_id.clone(),
        }
    }

    pub(crate) fn has_next(&self) -> bool {
        self.multi
            .as_ref()
            .is_some_and(MultiStatementCursor::has_next)
    }

    pub(crate) fn multi_statement_index(&self) -> Option<u32> {
        self.multi
            .as_ref()
            .and_then(|multi| u32::try_from(multi.current_index()).ok())
    }

    pub(crate) fn close(&self) {
        self.current().release();
    }

    /// advances the cursor and query ID before fetching
    /// `cancel()` during the fetch targets the next child statement
    pub(crate) async fn next_result(&self) -> Result<bool, BridgeError> {
        let Some(multi) = &self.multi else {
            return Ok(false);
        };
        let _advancing = multi.advancing_mutex.lock().await;
        let Some(query_id) = multi.advance() else {
            return Ok(false);
        };
        let info = result_set_info(self.conn_handle, &query_id).await?;
        self.install(CoreResultSet::open(info).await?);
        Ok(true)
    }

    fn install(&self, next: CoreResultSet) {
        let previous = std::mem::replace(&mut *self.current.lock_recover(), Arc::new(next));
        previous.release();
    }
}

impl MultiStatementCursor {
    fn new(query_ids: Vec<String>) -> Self {
        Self {
            query_ids,
            index: AtomicUsize::new(0),
            advancing_mutex: AsyncMutex::new(()),
        }
    }

    fn current_index(&self) -> usize {
        self.index.load(Ordering::Acquire)
    }

    fn has_next(&self) -> bool {
        self.current_index() + 1 < self.query_ids.len()
    }

    fn current_query_id(&self) -> &str {
        &self.query_ids[self.current_index()]
    }

    fn advance(&self) -> Option<String> {
        if !self.has_next() {
            return None;
        }
        let index = self.index.fetch_add(1, Ordering::AcqRel) + 1;
        Some(self.query_ids[index].clone())
    }
}

async fn result_set_info(
    conn_handle: Handle,
    query_id: &str,
) -> Result<ResultSetInfo, BridgeError> {
    match BRIDGE
        .driver
        .connection_get_query_result(None, conn_handle, query_id.to_owned())
        .await?
    {
        ExecuteQueryResult::Single { info, .. } => Ok(info),
        ExecuteQueryResult::Multi { .. } => Err(BridgeError::Message(
            "nested multi-statement result is not supported".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Int32Array, RecordBatch};
    use arrow::datatypes::{DataType, Field, Schema};

    fn result_set() -> ResultSetInfo {
        let schema = Arc::new(Schema::new(vec![Field::new("N", DataType::Int32, false)]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(Int32Array::from(vec![1]))]).unwrap();
        BRIDGE
            .driver
            .register_arrow_batch_as_result_set(&batch, reqwest::Client::new())
            .unwrap()
    }

    fn single(info: ResultSetInfo) -> ExecuteQueryResult {
        ExecuteQueryResult::Single {
            info,
            request_id: None,
        }
    }

    fn is_released(handle: Handle) -> bool {
        BRIDGE.driver.result_set_release(handle).is_err()
    }

    async fn open_query_result(conn: Handle) -> (QueryResult, Handle) {
        let info = result_set();
        let handle = info.handle;
        let Ok(query_result) = QueryResult::from_execute_result(single(info), conn).await else {
            panic!("query result should open");
        };
        (query_result, handle)
    }

    async fn open_result_set() -> (CoreResultSet, Handle) {
        let info = result_set();
        let handle = info.handle;
        let Ok(current) = CoreResultSet::open(info).await else {
            panic!("result set should open");
        };
        (current, handle)
    }

    #[tokio::test]
    async fn drop_releases_the_result_set() {
        let conn = BRIDGE.driver.connection_new();
        let (query_result, handle) = open_query_result(conn).await;

        drop(query_result);

        assert!(is_released(handle));
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn close_releases_the_result_set() {
        let conn = BRIDGE.driver.connection_new();
        let (query_result, handle) = open_query_result(conn).await;

        query_result.close();

        assert!(is_released(handle));
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn close_twice_then_drop_is_a_no_op() {
        let conn = BRIDGE.driver.connection_new();
        let (query_result, handle) = open_query_result(conn).await;
        query_result.close();
        let unrelated = result_set();

        query_result.close();
        drop(query_result);

        assert!(is_released(handle));
        assert!(!is_released(unrelated.handle));
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn open_failure_releases_the_result_set() {
        let conn = BRIDGE.driver.connection_new();
        BRIDGE.driver.connection_release(conn).unwrap();
        let info = result_set();
        let handle = info.handle;

        assert!(
            QueryResult::from_execute_result(single(info), conn)
                .await
                .is_err()
        );

        assert!(is_released(handle));
    }

    #[tokio::test]
    async fn install_swaps_the_current_result_and_releases_the_previous_one() {
        let conn = BRIDGE.driver.connection_new();
        let (query_result, first) = open_query_result(conn).await;
        let (next, second) = open_result_set().await;

        query_result.install(next);

        assert!(is_released(first));
        assert!(!is_released(second));
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn a_reader_keeps_its_result_after_the_swap() {
        let conn = BRIDGE.driver.connection_new();
        let (query_result, _) = open_query_result(conn).await;
        let held = query_result.current();

        let (next, _) = open_result_set().await;
        query_result.install(next);

        assert!(!Arc::ptr_eq(&held, &query_result.current()));
        assert_eq!(Arc::strong_count(&held), 1);
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[test]
    fn cursor_advances_the_query_id_before_any_fetch() {
        let cursor = MultiStatementCursor::new(vec!["a".to_string(), "b".to_string()]);

        assert_eq!(cursor.current_index(), 0);
        assert_eq!(cursor.current_query_id(), "a");
        assert_eq!(cursor.advance().as_deref(), Some("b"));
        assert_eq!(cursor.current_index(), 1);
        assert_eq!(cursor.current_query_id(), "b");
        assert!(!cursor.has_next());
        assert_eq!(cursor.advance(), None);
    }
}
