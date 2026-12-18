# Query execution

Sync and async query paths, result fetch, retries and 503s, and request/query
correlation. Part of the [troubleshooting deep-dive](../index.md); the
[Troubleshooting Runbook](../../troubleshooting-runbook.md) **Query fails / wrong
result** and **Slow / intermittent** rows route here.

---

## Execution paths

```
statement_execute_query()                 sf_core/src/apis/database_driver_v1/statement.rs
  ├─ sync  ── execute_sync_query()         sf_core/src/rest/snowflake/mod.rs
  │            POST /queries/v1/query-request (asyncExec=false), blocks for the body
  └─ async ── submit_statement_async()     sf_core/src/rest/snowflake/async_exec.rs
               POST /queries/v1/query-request (asyncExec=true)
               inline short-poll: 5ms, 10ms, 20ms, 40ms
               then exponential backoff on GET /queries/{query_id}/result
```

### Request / query correlation

Every submission emits an INFO log line tagged with a **`requestId`** (a UUID the
driver generates) and, once the server assigns it, the **`queryId`**. Both are
safe to log (router
[§1.4](../../troubleshooting-runbook.md#14-secret-redaction)) and are the primary
keys for correlating a driver-side failure with a server-side query. Capture the
`queryId` first for any "query failed / wrong result" investigation.

> `sequenceId` in the request body is a fixed constant, **not** a per-query
> counter or an idempotency key you can influence. Replay/dedup safety comes from
> the stable `requestId` (see [Retries](#retries--503s)), not from `sequenceId`.

---

## Result fetch

The result format is chosen by the **server response**, not a request parameter
(`sf_core/src/chunks/`):

| Response field | Format | Parser |
|---|---|---|
| `rowsetBase64` | Arrow IPC | `sf_core/src/chunks/arrow_parser.rs` |
| `rowset` | JSON (2-D string array) | `sf_core/src/chunks/json_parser.rs` |

Both produce an Arrow `RecordBatch` stream for the wrapper. The first chunk is
inline in the query response; additional chunks are presigned URLs downloaded in
parallel (up to `CLIENT_PREFETCH_THREADS`). Chunks are gzip-compressed
(`Content-Encoding`, else magic-byte `\x1f\x8b` detection).

| Setting | Default | Effect |
|---|---|---|
| `CLIENT_PREFETCH_THREADS` | 4 | Concurrent chunk downloads; a statement-level override affects only that statement's readers and is client-only, never forwarded to GS |
| `CLIENT_MEMORY_LIMIT` | 1536 (MB) | In-flight chunk memory budget; back-pressures prefetch when exceeded |
| `CLIENT_RESULT_QUEUE_SIZE` | *unset* (no batch handoff limit) | Connection-, session-, or statement-level limit on decoded batches handed to a reader but not yet read; a chunk with more batches is delivered alone. Up to twice `CLIENT_PREFETCH_THREADS` further chunks may already be downloaded and decoded (bounded by `CLIENT_MEMORY_LIMIT`). Client-only, never forwarded to GS |
| `MULTI_STATEMENT_COUNT` | *unset* (statement parameter) | Expected statement count for multi-statement |

Prefetch settings resolve in this order (highest precedence first): statement
overrides, server session values, post-connect session overrides, resolved
connection settings, defaults. `CLIENT_RESULT_QUEUE_SIZE` is never echoed by the
server, so its session overrides take precedence over connection settings.
Explicit login `session_parameters` maps also honor the registry's forwarding
flags: client-only values such as `CLIENT_RESULT_QUEUE_SIZE` and
`CLIENT_MEMORY_LIMIT` are validated and stored as client settings, not sent to
GS or copied into the server-session cache. `CLIENT_PREFETCH_THREADS` is still
forwarded at login; only its statement override is client-only.
Post-connect bulk session-parameter updates likewise validate client-only
values and store them as session overrides, leaving the server-session cache
for real or unknown server parameters. Later session-option writes can replace
those client-only overrides.
Query-ID reads reuse the prefetch snapshot captured by a statement override
after applying the submission response's session parameters, including its
memory limit, chunk read timeout, and chunk download retry policy. Each
connection retains the 1024 most
recently used snapshots; query IDs without a retained snapshot use the
connection's current settings.

---

## How query retries and timeouts work

Snowflake holds the query `POST /queries/v1/query-request` and result
`GET /queries/{query_id}/result` requests for up to about 45 seconds and sends no
bytes in that time. It then answers with the result, or with code `333334`
("still running"), after which the driver polls. A retry carries the same
`requestId`, so Snowflake attaches it to the query that is already running; the
query runs once, and the retry also gets no bytes until the next 45-second answer
or until the query ends.

| Setting | Default | What it limits |
|---|---|---|
| Query response inactivity | 60 s | The wait for response headers and each gap between body reads during query submission and result polling. JDBC sets this through `HTTP_CLIENT_SOCKET_TIMEOUT`. |
| `retry_timeout` | 300 s for other HTTP requests | Total time of one HTTP attempt, including the response body. An explicit value also limits query submission and result polling attempts. `0` disables this limit. |
| Retry window (internal `retry_window`, not a documented option) | 300 s; Python: none | For query submission, statement polls, and login it limits when attempts may **start**; an attempt that starts keeps its full per-attempt limits. Results fetched by query ID and metadata query polls use `request_timeout` (120 s) as that start window instead; an explicit shorter `retry_window` still applies. For other HTTP calls it is a hard limit on the whole request, capped by `request_timeout` (120 s). A `request_timeout` above 300 s extends the default window. A statement deadline replaces the default submission window; see the window rules below. |
| `retry_max_attempts` | 16 per 300 s of window; without a window, unlimited for statement submission and login, 16 otherwise | Attempts, including the first. An explicit positive value always wins; `0` or less keeps the default. |
| `query_timeout` | `0` (no limit) | The whole statement execution: submission, every poll, and session refresh. On expiry the driver aborts the query and reports the timeout (`HYT00`) once the abort answers, or after `cleanup_wait` (5 s) at most. The error's `cancellation_abort_outcome` is `ABORTED`, `NOT_RUNNING`, or `NOT_CONFIRMED` (the query may still be running), as for a cancellation. A cancel after the deadline still reports the timeout and sends no second abort. It does not cover results fetched by query ID or metadata queries. |
| `login_timeout` | 120 s; ODBC 300 s | The whole login, including all of its retries. `0` = no limit. ODBC sets it through `LOGIN_TIMEOUT` or `SQL_ATTR_LOGIN_TIMEOUT`, and Node.js through `retryTimeout`. |
| `connect_timeout` | 60 s | Name lookup, TCP connect, and TLS handshake of one attempt. |

Backoff between attempts starts at 1 s, doubles up to 60 s, and varies each delay
by ±50%. A `Retry-After` header can lengthen a delay but not shorten it. When the
next delay does not fit in the window, a query, result, or login request makes a
last attempt at a random point in the second half of the remaining window; other
HTTP calls fail at once. Once Snowflake has accepted a
statement, its polls retry without a window or attempt limit while a
`query_timeout`, a statement timeout, or a cancellable handle applies. Result
chunks, PUT/GET, and logout keep their own retry settings.

**Retry window rules.**

- **A statement deadline replaces only the default window.** A statement with
  `query_timeout` or a statement timeout (JDBC `queryTimeout` or
  `Statement.setQueryTimeout`, ODBC `SQL_ATTR_QUERY_TIMEOUT`, Python
  `execute(timeout=…)`) has no default submission window and no default attempt
  limit; that deadline ends the retries and aborts the query.
- **An explicit `retry_window` only shortens retries.** When a connection sets
  `retry_window`, it still limits when submission attempts may start even if a
  longer statement deadline applies, so whichever stops first ends the
  submission. `retry_window=0` removes the window.
- **Python has no default window**, as in the legacy Python connector. Unless
  `retry_max_attempts` is set, statement submission, including `execute_async()`,
  retries until it succeeds or `query_timeout`, the statement timeout, or
  cancellation stops it, and login retries until `login_timeout`. Results fetched
  by query ID (`query_result()`, `get_results_from_sfqid()`, multi-statement
  child results) and metadata queries remain limited by `request_timeout`, which
  `network_timeout` also sets.

**Why timeouts below 45 s break long queries.** A short `retry_timeout` or
JDBC `HTTP_CLIENT_SOCKET_TIMEOUT` can end every attempt before
Snowflake's first answer, so the driver never receives a byte. It keeps retrying
until the 300-second window closes and then fails with
`deadline exceeded after … last status transport error`, while the query keeps
running in Snowflake. Python, which has no default window, keeps retrying until
`query_timeout`, the statement timeout, or cancellation instead.

**Wrapper names.** Python, JDBC, and ODBC accept the canonical names above, in
seconds. Node.js accepts only its own option names. Legacy options map as follows:

| Wrapper | Option | Core setting |
|---|---|---|
| Python | `socket_timeout` | `connect_timeout` and `retry_timeout`; only `connect_timeout` after [snowflakedb/drivers#4093](https://github.com/snowflakedb/drivers/pull/4093) |
| Python | `network_timeout` | `query_timeout` and `request_timeout` |
| Node.js | `timeout` (ms) | `retry_timeout` |
| Node.js | `retryTimeout` (s) | `login_timeout` |
| Node.js | `retryMaxAttempts`, `queryTimeout` | Not available until [snowflakedb/drivers#3974](https://github.com/snowflakedb/drivers/pull/3974) |
| JDBC | `HTTP_CLIENT_SOCKET_TIMEOUT` (ms) | Query response inactivity timeout (0 disables) |
| JDBC | `HTTP_CLIENT_CONNECTION_TIMEOUT` (ms) | `connect_timeout` |
| JDBC | `networkTimeout` (ms) | `request_timeout` |
| ODBC | `MaxHttpRetries` | `retry_max_attempts` |

**Recipes.**

- **Long-running queries:** leave `retry_timeout` unset, or set it to 60 or more.
  Use `query_timeout` for a hard client-side limit, or
  `STATEMENT_TIMEOUT_IN_SECONDS` to limit the query in Snowflake.
- **Fail fast on a dead host:** lower `connect_timeout` (for example `10`) so each
  attempt fails quickly; lower `login_timeout` to shorten the whole login. Leave `retry_timeout` unset to let active query responses continue.

---

## Retries & 503s

**Entry: logs contain `HTTP status error: 503`, `max attempts (N) reached`,
`deadline exceeded`, or `retry-after … exceeds remaining budget`.**

The retried statuses are 408, 429, 307, 308, any 5xx, and any code listed in
`retry_extra_status_codes` (`sf_core/src/http/retry.rs`). The query
`POST /queries/v1/query-request` opts into POST retries, so 503s on submission are
retried.

**Dedup safety.** A query POST reuses one stable `requestId` UUID across all retry
attempts; attempts ≥ 2 carry `retryCount` and, by default, `retryReason` (the HTTP
status code that triggered the retry, e.g. `retryReason=503`). The server uses
`requestId` to detect replays — if the first attempt reached Snowflake before the
503, the retry joins the already-running query instead of launching a duplicate.
Set `include_retry_reason` to `false` to suppress the `retryReason` parameter;
`retryCount` is always sent regardless of this setting. Both parameters apply only
to query-request retries — login and other non-query endpoints carry neither.

**Default retry policy** (`sf_core/src/config/retry.rs`), configurable per
connection:

| Behavior | Default | Setting |
|---|---|---|
| Max attempts (incl. first) | 16 per 300 s of retry window | `retry_max_attempts` |
| Retry window | 300 s; Python: none | Internal `retry_window`, not a documented option |
| Backoff base | 1000 ms | `retry_backoff_base_ms` |
| Backoff factor | 2× | `retry_backoff_factor` |
| Backoff cap | 60 000 ms | `retry_backoff_cap_ms` |
| Jitter | symmetric (±50%) | `retry_backoff_jitter` |
| Extra retried status codes | *none* | `retry_extra_status_codes` |
| Query submission and poll inactivity | 60 s | JDBC `HTTP_CLIENT_SOCKET_TIMEOUT` |
| Per-attempt HTTP timeout | 300 s for other HTTP requests (`0` disables) | `retry_timeout` |
| Include retry reason | true | `include_retry_reason` |

The query inactivity timeout restarts after each body read. An explicit
`retry_timeout` also caps the total time of the attempt. Result chunks and
PUT/GET keep a 250 ms base, 16 000 ms cap, decorrelated jitter, and 6 attempts.
See [How query retries and timeouts work](#how-query-retries-and-timeouts-work)
for the retry window and operation deadlines.

| Operation | Overall budget |
|---|---|
| Login | `login_timeout` (120 s; ODBC 300 s) |
| Statement execution | `query_timeout`, or the statement timeout plus 60 s, and an explicit `retry_window` if shorter. Without a deadline, submission uses the 300 s window and polls are unbounded; Python submission has no window and retries until it succeeds or is cancelled |
| Result fetched by query ID, metadata query | `request_timeout` (120 s) for starting attempts, or an explicit shorter `retry_window` |
| Other HTTP calls (heartbeat, session close, …) | `request_timeout` (120 s) |
| PUT/GET file transfer | 600 s, and at most `put_get_max_attempts` (6) attempts |

**Exhaustion variants** (wrapped in `RestError::HttpRetry`): `max attempts (N)
reached; last status …` (all attempts used); `deadline exceeded after …` (the
operation budget ran out); `retry-after … exceeds remaining budget`.

**`Retry-After` back-pressure.** A 503 carrying `Retry-After: <seconds>` makes the
driver wait at least that long, or longer when the computed backoff is longer. If the wait exceeds the
remaining budget it fails with `retry-after … exceeds remaining budget` — correct
behavior; the root cause is server-side throttling. Reduce submission rate at the
application layer.

**Retry-storm amplification.** The driver has no built-in concurrency limiter. N
concurrent queries each retrying up to `retry_max_attempts` can hit the service
with up to `N × retry_max_attempts` requests. `requestId` + `retryCount` prevents
double-execution but does not reduce request *volume*. Rate-limit or pool
connections at the application layer.

### RestError taxonomy (`sf_core/src/rest/snowflake/mod.rs`)

Query and session HTTP failures share one error type. Variants that matter
when diagnosing a failed statement:

| Variant | Meaning | Retryable? |
|---|---|---|
| `HttpRetry` / `Communication` | Retryable HTTP exhausted, or a single-attempt transport failure | Already retried — no |
| `QueryFailed` | Server error in the query-response body (GS code + SQLSTATE) | Depends on the Snowflake error code |
| `SessionExpired` | 390xxx session-token expiry | Yes — refresh then one retry ([authentication.md](authentication.md#session-expiry--renewal)) |
| `AsyncPollResultNotFound` | GS `612` on async poll (PUT/GET has no async result) | First poll: driver retries as sync. Later: no |
| `OperationTimeout` | Login or statement-poll deadline | No |
| `MasterTokenTerminal` | GS `390113` / `390114` / `390115`: the master token can never be renewed | No — reconnect ([authentication.md](authentication.md#session-expiry--renewal)) |

`QueryFailed` carries a Snowflake error code: `390xxx` auth/session; `612`
async-poll-not-found (handled automatically, below); `002xxx` SQL compilation
(**not** retryable — more attempts won't help).

**Idempotency:** poll `GET`, file `GET`/`PUT`, heartbeat, and token-refresh are
all safe to retry. `POST /queries/v1/query-request` is retry-safe via `requestId`
dedup. Do **not** blindly retry `POST /session/v1/login-request` on 401 — fix the
credentials first ([authentication.md](authentication.md)).

---

## Troubleshooting

### Symptom: query hangs, no response

1. Confirm which path (look for `asyncExec=true`); for async, watch the
   `GET /queries/{id}/result` poll loop.
2. Check timeouts — the CRL-fetch client has its own timeout (`crl_http_timeout`);
   query calls are bounded by `query_timeout` (0 = unbounded), not `request_timeout`.
3. The query may be queued server-side — check the warehouse state.
4. DEBUG logging shows poll intervals and response codes.

**Resolution:** cancel the statement through the wrapper's cancel API (the core sends
`POST /queries/v1/abort-request` for the `requestId`), cancel from a fresh session
with `SYSTEM$CANCEL_QUERY`, or drop the statement handle.

### Symptom: a legitimately long-running query (not hung)

A query that is genuinely doing work — not queued, not hung — is a different case
from the hang above.

- **Prefer submit-and-poll over one long blocking call.** A synchronous execute
  holds a single HTTP request open for the entire run, exposing it to the client
  request timeout and to any proxy / load-balancer idle timeout. The async path
  (submit with `asyncExec=true`, then poll `GET /queries/{query_id}/result` — see
  [Execution paths](#execution-paths)) returns a `queryId` up front and polls, so
  no single request is held open for the duration. Whether that path is automatic
  or an explicit call depends on the wrapper's API.
- **`retry_timeout` limits one attempt.** An explicit limit below about 45 s
  can end each attempt before Snowflake answers. The driver can exhaust its
  retries while the query keeps running in Snowflake.
  [How query retries and timeouts work](#how-query-retries-and-timeouts-work)
- **`query_timeout` bounds the client-side wait and aborts the query.** Use
  `STATEMENT_TIMEOUT_IN_SECONDS` to cap server-side runtime. To stop a query
  in flight, [cancel it](#symptom-query-hangs-no-response).
  [Authentication](authentication.md)

### Symptom: error 612 (`AsyncPollResultNotFound`)

After an `asyncExec=true` submit, the first poll can return 612 before the result
is written; the driver falls back to the sync path automatically. If 612 reaches
the caller, the fallback itself failed — check the sync-path error and network
reliability in the logs.

### Symptom: multi-statement returns the wrong number of child results

Child query IDs come from the response `resultIds`
(`sf_core/src/apis/database_driver_v1/multistatement.rs`). Confirm
`MULTI_STATEMENT_COUNT` matches the number of `;`-separated statements, and that
the wrapper iterates every child ID (otherwise child results are silently
dropped).

### Symptom: bind-stage upload fails before the query runs

Large bindings are uploaded as CSV to an internal bind stage before the query is
sent (`sf_core/src/stage_binding.rs`); failures surface as **stage** errors — see
[stage-cloud-storage.md](stage-cloud-storage.md).

### Symptom: OOM on a large result set

Reduce `CLIENT_MEMORY_LIMIT` (earlier back-pressure) and/or
`CLIENT_PREFETCH_THREADS`; stream-consume rather than buffering the whole result.
If the result set actually *fits* in memory but is merely **slow**, that is a
throughput problem, not OOM — see the next symptom, where the same two knobs move
in the **opposite** direction.

### Symptom: slow (not memory-bound) large result set

A large result set that downloads slowly but does **not** exhaust memory is
throughput-bound on chunk fetch. Additional chunks are presigned URLs pulled in
parallel up to `CLIENT_PREFETCH_THREADS` (default 4), so the fix is the reverse of
the OOM case:

- **Raise `CLIENT_PREFETCH_THREADS`** so more chunks download concurrently.
- Give `CLIENT_MEMORY_LIMIT` **headroom** — it back-pressures prefetch when
  exceeded (see [Result fetch](#result-fetch)), so if it is set too low it can
  throttle downloads even after you raise the thread count; raising threads
  without memory headroom has little effect.
- Confirm the bottleneck is fetch, not the warehouse: a query still *running*
  server-side is a different problem (see "query hangs, no response" above).

### Symptom: chunk download fails mid-result

A presigned chunk URL expired before download (result fetch slower than the URL
lifetime) or a transient network error. Re-run the query; look for chunk-download
errors with the URL and HTTP status in DEBUG logs.

### Symptom: Arrow IPC parse error / result type mismatch

Two different failures wear this label:

- **Parse error** — the parser rejected a chunk as invalid Arrow IPC (or invalid
  gzip). This is almost always a **truncated or corrupted chunk**, the same class
  as "chunk download fails mid-result" above: a partial download, or a proxy /
  transcoding layer that rewrote the compressed stream (see
  [proxy-tls.md](crl-tls/proxy-tls.md)). Re-run; in DEBUG logs find the specific
  chunk URL, its HTTP status, and byte size.
- **Type mismatch** — parsing succeeded but a column's Arrow type is not what the
  application expected. Type mapping happens in the wrapper, not the core, so this
  is a wrapper-layer concern — e.g. Arrow→pandas in
  [python.md](../wrappers/python.md). The core delivers the `RecordBatch` stream
  described in [Result fetch](#result-fetch) unchanged.

If you encounter such an issue, report it to us please, as it might be a driver bug.

### Symptom: rows disappear after re-executing the same statement

A statement handle **can** be re-executed without closing it, but doing so while a
prior result set is only partially read **discards** the unread rows: the new
execution cancels the pending result set. Fully consume (or explicitly close) a
result set before calling execute again on the same handle. Using a handle after
it has been freed yields an `InvalidArgument` error ("Statement handle not found") — the wrapper owns handle
lifetime; there is no reference counting on the core side.

### Symptom: the same DML appears to run twice / duplicate side effects

The driver's own retries do **not** double-execute: every retry of a
`POST /queries/v1/query-request` reuses one stable `requestId`, and the server
joins the retry to the already-running query instead of launching a second one
(see [Retries & 503s](#retries--503s)). Duplicates almost always come from a retry
the driver did *not* make:

- **The application caught an error and re-submitted.** A fresh submission carries a
  new `requestId`, so the server does not dedup it against the first. If the first
  attempt had already committed server-side (for example the connection dropped
  *after* the commit but before the response arrived), the re-submit applies the
  DML a second time.
- **A statement handle was re-executed** after a transient failure, for the same
  reason.

Make the DML **idempotent** so a re-submit is harmless — for example `MERGE` keyed
on a business key (the canonical upsert), `INSERT … SELECT … WHERE NOT EXISTS (…)`,
`CREATE … IF NOT EXISTS`, or a conditional `UPDATE … WHERE`. Note Snowflake does
**not** enforce `PRIMARY KEY` / `UNIQUE` constraints, so they will not stop a
duplicate insert on their own. Correlate with the server using the `queryId` (see
[Request / query correlation](#request--query-correlation)): two distinct
`queryId`s for what should be one operation confirms a duplicate submission.
