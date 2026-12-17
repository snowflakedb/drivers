use super::column::{Column, build_columns};
use super::result::{CoreResultSet, StatementResult};
use crate::error::{BridgeError, async_to_js};
use crate::rows::{RowOptions, StreamState};
use crate::session::Session;
use crate::session_params::KnownSessionParameters;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use sf_core::utils::sync::MutexRecoverExt;
use std::sync::{Arc, Mutex};

#[napi(object, object_from_js = false)]
pub struct RowStreamMetadata {
    pub query_id: String,
    pub columns: Vec<Column>,
}

#[derive(Clone)]
struct OpenStream {
    stream: Arc<StreamState>,
    session_params: Arc<KnownSessionParameters>,
    result_set: Arc<CoreResultSet>,
}

impl OpenStream {
    fn metadata(&self, rename_duplicates: bool) -> RowStreamMetadata {
        RowStreamMetadata {
            query_id: self.result_set.descriptor.query_id.clone(),
            columns: build_columns(&self.result_set.descriptor.columns, rename_duplicates),
        }
    }
}

enum State {
    Unopened,
    Open(OpenStream),
    Closed,
}

#[napi]
pub struct RowStream {
    result: StatementResult,
    session: Session,
    state: Arc<Mutex<State>>,
}

impl RowStream {
    pub(super) fn new(result: StatementResult, session: Session) -> Self {
        Self {
            result,
            session,
            state: Arc::new(Mutex::new(State::Unopened)),
        }
    }
}

#[napi]
impl RowStream {
    /// Opens the stream and returns its query ID and column metadata, or `null`
    /// if there is no result set or the stream is closed.
    #[napi]
    pub fn open(
        &self,
        env: &Env,
        rename_duplicates: bool,
    ) -> Result<AsyncBlock<Option<RowStreamMetadata>>> {
        let result = self.result.clone();
        let state = Arc::clone(&self.state);
        async_to_js(env, Some(self.session.clone()), async move {
            let metadata = ensure_open(&state, &result)
                .await?
                .map(|open| open.metadata(rename_duplicates));
            Ok::<_, BridgeError>(metadata)
        })
    }

    /// Loads the next non-empty batch. Returns `false` when the result set is
    /// exhausted or the stream is closed.
    #[napi]
    pub fn fetch_next_batch(&self, env: &Env, row_options: RowOptions) -> Result<AsyncBlock<bool>> {
        let state = Arc::clone(&self.state);
        async_to_js(env, Some(self.session.clone()), async move {
            let open_stream = match &*state.lock_recover() {
                State::Open(open) => open.clone(),
                State::Closed => return Ok(false),
                State::Unopened => {
                    return Err(BridgeError::Message(
                        "row stream must be opened before fetching batches".to_string(),
                    ));
                }
            };
            open_stream
                .stream
                .fetch_next_batch(&open_stream.session_params, &row_options)
                .await
        })
    }

    /// Returns the next row of the loaded batch, or `null` when the batch is
    /// drained or the stream is not open.
    #[napi]
    pub fn get_next_row<'env>(
        &self,
        env: &'env Env,
        on_precision_loss: Option<Function<'env, u32, ()>>,
    ) -> Result<Option<Array<'env>>> {
        let stream = match &*self.state.lock_recover() {
            State::Open(open) => Arc::clone(&open.stream),
            State::Unopened | State::Closed => return Ok(None),
        };
        stream.next_row(env, &self.session, on_precision_loss)
    }

    /// Returns all remaining rows of the loaded batch, or `[]` when none remain
    /// or the stream is not open.
    #[napi(ts_return_type = "unknown[][]")]
    pub fn drain_batch<'env>(
        &self,
        env: &'env Env,
        on_precision_loss: Option<Function<'env, u32, ()>>,
    ) -> Result<Array<'env>> {
        let stream = match &*self.state.lock_recover() {
            State::Open(open) => Arc::clone(&open.stream),
            State::Unopened | State::Closed => return env.create_array(0),
        };
        stream.drain_batch(env, &self.session, on_precision_loss)
    }

    /// Releases the underlying stream. Subsequent reads return `null` / `[]` / `false`.
    #[napi]
    pub fn close(&self) -> Result<()> {
        *self.state.lock_recover() = State::Closed;
        Ok(())
    }
}

async fn ensure_open(
    state: &Mutex<State>,
    result: &StatementResult,
) -> std::result::Result<Option<OpenStream>, BridgeError> {
    match &*state.lock_recover() {
        State::Closed => return Ok(None),
        State::Open(open) => return Ok(Some(open.clone())),
        State::Unopened => {}
    }

    let Some(query_result) = result.ready().await?.query_result() else {
        return Ok(None);
    };
    let result_set = query_result.current();
    let Some(stream) = result_set.open_stream().await? else {
        return Ok(None);
    };
    let opened = OpenStream {
        stream: Arc::new(stream),
        session_params: Arc::clone(&query_result.session_params),
        result_set,
    };

    // `close()` or a concurrent open can change `state` while awaiting above;
    // in that case `opened` is dropped and the newer state wins.
    let mut guard = state.lock_recover();
    match &*guard {
        State::Closed => Ok(None),
        State::Open(existing) => Ok(Some(existing.clone())),
        State::Unopened => {
            *guard = State::Open(opened.clone());
            Ok(Some(opened))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BRIDGE;
    use crate::statement::result::ResultValue;
    use arrow::array::{Int32Array, RecordBatch};
    use arrow::datatypes::{DataType, Field, Schema};
    use sf_core::apis::database_driver_v1::ExecuteQueryResult;
    use sf_core::handle_manager::Handle;
    use std::collections::HashMap;

    async fn ready_query_result(conn: Handle) -> StatementResult {
        let mut metadata = HashMap::new();
        metadata.insert("logicalType".to_string(), "FIXED".to_string());
        metadata.insert("scale".to_string(), "0".to_string());
        let schema = Arc::new(Schema::new(vec![
            Field::new("N", DataType::Int32, false).with_metadata(metadata),
        ]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(Int32Array::from(vec![1]))]).unwrap();
        let info = BRIDGE
            .driver
            .register_arrow_batch_as_result_set(&batch, reqwest::Client::new())
            .unwrap();
        let value = ResultValue::from_execute_result(
            ExecuteQueryResult::Single {
                info,
                request_id: None,
            },
            conn,
        )
        .await
        .unwrap();
        StatementResult::from_ready(Ok(value))
    }

    #[tokio::test]
    async fn ensure_open_opens_once_and_reuses_the_same_stream() {
        let conn = BRIDGE.driver.connection_new();
        let result = ready_query_result(conn).await;
        let state = Mutex::new(State::Unopened);

        let first = ensure_open(&state, &result)
            .await
            .unwrap()
            .expect("first open should succeed");
        let second = ensure_open(&state, &result)
            .await
            .unwrap()
            .expect("second open should reuse stream");

        assert!(Arc::ptr_eq(&first.stream, &second.stream));
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn ensure_open_returns_none_when_closed() {
        let conn = BRIDGE.driver.connection_new();
        let result = ready_query_result(conn).await;
        let state = Mutex::new(State::Closed);

        assert!(ensure_open(&state, &result).await.unwrap().is_none());
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn closing_after_open_prevents_reopening() {
        let conn = BRIDGE.driver.connection_new();
        let result = ready_query_result(conn).await;
        let state = Mutex::new(State::Unopened);

        let opened = ensure_open(&state, &result)
            .await
            .unwrap()
            .expect("stream should open");
        let weak = Arc::downgrade(&opened.stream);
        drop(opened);

        *state.lock_recover() = State::Closed;

        assert!(weak.upgrade().is_none());
        assert!(ensure_open(&state, &result).await.unwrap().is_none());
        BRIDGE.driver.connection_release(conn).unwrap();
    }

    #[tokio::test]
    async fn ensure_open_returns_none_for_async_submitted_result() {
        let result = StatementResult::from_ready(Ok(ResultValue::AsyncSubmitted {
            query_id: "01234567-89ab-cdef-0123-456789abcdef".to_string(),
        }));
        let state = Mutex::new(State::Unopened);

        assert!(ensure_open(&state, &result).await.unwrap().is_none());
    }
}
