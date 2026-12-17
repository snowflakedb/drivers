use super::column_reader::{ColumnReader, RowDecodeError};
use super::row_options::RowOptions;
use crate::error::{BridgeError, ToJsError};
use crate::session::Session;
use crate::session_params::KnownSessionParameters;
use arrow::array::RecordBatch;
use napi::bindgen_prelude::{Array as JsArray, Env, Function};
use sf_core::apis::database_driver_v1::{AsyncArrowBatchFetcher, ColumnMetadata};
use std::sync::Mutex;
use tokio::sync::Mutex as AsyncMutex;

/// Parks one query result's current batch so `next_row` / `drain_batch` can decode JS values
/// on the main thread while `fetch_next_batch` awaits the next batch off it.
pub(crate) struct StreamState {
    fetcher: AsyncMutex<AsyncArrowBatchFetcher>,
    batch: Mutex<Option<CurrentBatch>>,
    column_types: Vec<String>,
}

impl StreamState {
    pub(crate) fn new(fetcher: AsyncArrowBatchFetcher, columns: &[ColumnMetadata]) -> Self {
        Self {
            fetcher: AsyncMutex::new(fetcher),
            batch: Mutex::new(None),
            column_types: columns.iter().map(|column| column.r#type.clone()).collect(),
        }
    }

    /// Pulls the next non-empty batch and installs it, returning `false` once
    /// the stream is drained.
    ///
    /// Skipping zero-row batches ensures a `true` return always has at least
    /// one row. `createRowStream` relies on this because it ends the stream if
    /// the first row after `true` is `null`.
    pub(crate) async fn fetch_next_batch(
        &self,
        session_params: &KnownSessionParameters,
        row_options: &RowOptions,
    ) -> Result<bool, BridgeError> {
        let prepared = {
            let mut fetcher = self.fetcher.lock().await;

            if self.rows_remaining().is_some_and(|remaining| remaining > 0) {
                return Ok(true);
            }

            loop {
                match fetcher.next_batch().await? {
                    Some(batch) if batch.num_rows() > 0 => {
                        break Some(CurrentBatch::from_batch(
                            &batch,
                            &self.column_types,
                            session_params,
                            row_options,
                        )?);
                    }
                    Some(_) => {}
                    None => break None,
                }
            }
        };

        let mut batch = self.batch.lock().unwrap();
        *batch = prepared;
        Ok(batch.is_some())
    }

    pub(crate) fn next_row<'env>(
        &self,
        env: &'env Env,
        session: &Session,
        on_precision_loss: Option<Function<'env, u32, ()>>,
    ) -> napi::Result<Option<JsArray<'env>>> {
        match self.batch.lock().unwrap().as_mut() {
            Some(batch) => batch.next_row(env, session, on_precision_loss.as_ref()),
            None => Ok(None),
        }
    }

    pub(crate) fn drain_batch<'env>(
        &self,
        env: &'env Env,
        session: &Session,
        on_precision_loss: Option<Function<'env, u32, ()>>,
    ) -> napi::Result<JsArray<'env>> {
        let Some(mut batch) = self.batch.lock().unwrap().take() else {
            return env.create_array(0);
        };
        batch.drain(env, session, on_precision_loss.as_ref())
    }

    fn rows_remaining(&self) -> Option<usize> {
        self.batch
            .lock()
            .unwrap()
            .as_ref()
            .map(CurrentBatch::rows_remaining)
    }
}

/// The batch currently being drained, plus a cursor into it. The
/// `row_index < num_rows` bound is enforced solely by [`next_row`](Self::next_row),
/// so the cursor can never point past the batch.
struct CurrentBatch {
    column_readers: Vec<ColumnReader>,
    num_rows: usize,
    row_index: usize,
}

impl CurrentBatch {
    fn from_batch(
        batch: &RecordBatch,
        column_types: &[String],
        session_params: &KnownSessionParameters,
        row_options: &RowOptions,
    ) -> Result<Self, RowDecodeError> {
        let column_readers = batch
            .schema()
            .fields()
            .iter()
            .enumerate()
            .map(|(index, field)| {
                ColumnReader::for_field(
                    index,
                    field,
                    column_types.get(index).map_or("", String::as_str),
                    batch.column(index),
                    session_params,
                    row_options,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            column_readers,
            num_rows: batch.num_rows(),
            row_index: 0,
        })
    }

    fn next_row<'env>(
        &mut self,
        env: &'env Env,
        session: &Session,
        on_precision_loss: Option<&Function<'env, u32, ()>>,
    ) -> napi::Result<Option<JsArray<'env>>> {
        if self.row_index >= self.num_rows {
            return Ok(None);
        }
        let mut row = env.create_array(self.column_readers.len() as u32)?;
        for (index, reader) in self.column_readers.iter().enumerate() {
            let cell = reader
                .read(self.row_index)
                .map_err(|e| BridgeError::from(e).to_js_error(*env, Some(session)))?;
            if let Some(callback) = on_precision_loss
                && reader.loses_precision(&cell)
            {
                callback.call(index as u32)?;
            }
            row.set(index as u32, cell)?;
        }
        self.row_index += 1;
        Ok(Some(row))
    }

    fn drain<'env>(
        &mut self,
        env: &'env Env,
        session: &Session,
        on_precision_loss: Option<&Function<'env, u32, ()>>,
    ) -> napi::Result<JsArray<'env>> {
        let remaining = self.rows_remaining();
        let mut rows = env.create_array(remaining as u32)?;
        let mut out = 0u32;
        while let Some(row) = self.next_row(env, session, on_precision_loss)? {
            rows.set(out, row)?;
            out += 1;
        }
        Ok(rows)
    }

    fn rows_remaining(&self) -> usize {
        self.num_rows - self.row_index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::BooleanArray;
    use arrow::datatypes::{DataType, Field, Schema};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn boolean_field() -> Field {
        let mut metadata = HashMap::new();
        metadata.insert("logicalType".to_string(), "BOOLEAN".to_string());
        Field::new("B", DataType::Boolean, false).with_metadata(metadata)
    }

    /// BOOLEAN columns ignore the format; `fetch_next_batch` still requires
    /// `KnownSessionParameters` to build the resident batch's column readers.
    fn session_params() -> KnownSessionParameters {
        KnownSessionParameters::defaults()
    }

    fn boolean_batch(schema: &Arc<Schema>, values: Vec<bool>) -> RecordBatch {
        RecordBatch::try_new(schema.clone(), vec![Arc::new(BooleanArray::from(values))]).unwrap()
    }

    fn state_over(schema: Arc<Schema>, batches: Vec<RecordBatch>) -> StreamState {
        StreamState::new(AsyncArrowBatchFetcher::from_batches(schema, batches), &[])
    }

    async fn fetch(state: &StreamState, params: &KnownSessionParameters) -> bool {
        state
            .fetch_next_batch(params, &RowOptions::default())
            .await
            .unwrap_or_else(|_| panic!("fetch_next_batch should succeed"))
    }

    #[tokio::test]
    async fn fetch_next_batch_skips_zero_row_batches() {
        let schema = Arc::new(Schema::new(vec![boolean_field()]));
        let state = state_over(
            schema.clone(),
            vec![
                boolean_batch(&schema, vec![]),
                boolean_batch(&schema, vec![]),
                boolean_batch(&schema, vec![true]),
            ],
        );

        assert!(fetch(&state, &session_params()).await);
        assert_eq!(
            state.rows_remaining(),
            Some(1),
            "the two empty batches should have been skipped past, not installed"
        );
    }

    /// A duplicate fetch -- two `read()` calls racing on the JS side, say --
    /// must not pull a second batch over the top of an undrained one, which
    /// would silently drop every row still resident.
    #[tokio::test]
    async fn fetch_next_batch_is_idempotent_while_rows_are_still_resident() {
        let schema = Arc::new(Schema::new(vec![boolean_field()]));
        let state = state_over(
            schema.clone(),
            vec![
                boolean_batch(&schema, vec![true, true]),
                boolean_batch(&schema, vec![false]),
            ],
        );
        let params = session_params();

        assert!(fetch(&state, &params).await);
        assert_eq!(state.rows_remaining(), Some(2));

        assert!(
            fetch(&state, &params).await,
            "a redundant fetch should report the resident batch, not the stream state"
        );
        assert_eq!(
            state.rows_remaining(),
            Some(2),
            "the resident batch's undecoded rows should survive a redundant fetch"
        );
    }

    #[tokio::test]
    async fn fetch_next_batch_reports_exhaustion_when_every_batch_is_empty() {
        let schema = Arc::new(Schema::new(vec![boolean_field()]));
        let state = state_over(schema.clone(), vec![boolean_batch(&schema, vec![])]);

        assert!(
            !fetch(&state, &session_params()).await,
            "a stream of only empty batches should be reported as exhausted"
        );
    }
}
