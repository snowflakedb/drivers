# Token cache host callbacks (sf_core C ABI)

> Contract for `sf_core_token_cache_configure`, which lets a host that loads the
> sf_core shared library choose the process token cache or supply its own
> storage through C callbacks.
>
> Implementation: [`sf_core/src/token_cache/c_api.rs`](../../sf_core/src/token_cache/c_api.rs).
> Cache keys follow [`token-cache-key-format.md`](./token-cache-key-format.md).
> Platform storage is covered in
> [`token-cache-platform-security.md`](./token-cache-platform-security.md).

## Entry point

```c
typedef uint32_t (*sf_core_token_cache_get)(void *user_data,
                                            const uint8_t *key, size_t key_len,
                                            uint8_t **out_buf, size_t *out_len);
typedef uint32_t (*sf_core_token_cache_save)(void *user_data,
                                             const uint8_t *key, size_t key_len,
                                             const uint8_t *token, size_t token_len);
typedef uint32_t (*sf_core_token_cache_remove)(void *user_data,
                                               const uint8_t *key, size_t key_len);
typedef void (*sf_core_token_cache_free)(uint8_t *buf, size_t len);
typedef void (*sf_core_token_cache_release)(void *user_data);

typedef struct {
    void *user_data;
    sf_core_token_cache_get get;
    sf_core_token_cache_save save;
    sf_core_token_cache_remove remove;
    sf_core_token_cache_free free;
    sf_core_token_cache_release release; /* may be NULL */
} SfCoreTokenCacheCallbacks;

uint32_t sf_core_token_cache_configure(uint32_t kind,
                                       const SfCoreTokenCacheCallbacks *callbacks);
```

The struct is six pointer-sized fields in this order. The C names above are
illustrative; sf_core defines the types in Rust as `SfCoreTokenCacheGet`,
`SfCoreTokenCacheSave`, and so on.

| `kind` | Value | Effect |
|---|---|---|
| Default | 0 | Clears any override. The next read uses the platform store. |
| File | 1 | Installs the file cache. Rejected on Windows. |
| Custom | 2 | Installs the callbacks in `callbacks`. |

`callbacks` is read only for the custom kind, and only during the call: sf_core
copies the function pointers and `user_data` before it returns. `get`, `save`,
`remove`, and `free` must be non-null; `release` may be null.

A login takes the active cache when it starts and keeps it until it finishes.
A login already running when the cache is replaced keeps reading, removing, and
saving through the previous cache.

## Status codes

The export and the `get`, `save`, and `remove` callbacks return a `uint32_t`.

| Constant | Value | Meaning |
|---|---|---|
| `SF_CORE_TOKEN_CACHE_STATUS_OK` | 0 | Success. |
| `SF_CORE_TOKEN_CACHE_STATUS_NOT_FOUND` | 1 | No token for the key (`get`, `remove`). |
| `SF_CORE_TOKEN_CACHE_STATUS_ERROR` | 2 | The operation failed. |
| `SF_CORE_TOKEN_CACHE_STATUS_INVALID_ARG` | 3 | `configure` rejected its input. |

`configure` returns:

- `INVALID_ARG` for an unknown `kind`, a custom kind with a null `callbacks` or
  a null required function pointer, or the file kind on Windows.
- `ERROR` when sf_core is not initialized, the file cache cannot be created, or
  `configure` fails before installing the new cache.
- `OK` once the new cache is installed, even if cleanup of the previous cache
  fails afterwards.

On any status other than `OK`, the previously active cache stays in place,
sf_core does not call `release`, and the host still owns `user_data`.

sf_core treats every callback failure as best-effort: the login logs a warning
and continues without the cached token.

| Callback | Success | Miss | Anything else |
|---|---|---|---|
| `get` | `OK` with a buffer | `NOT_FOUND`, or `OK` with a null or empty buffer | Read error |
| `save` | `OK` | — | Write error |
| `remove` | `OK` or `NOT_FOUND` | — | Remove error |

## Threads and timeouts

sf_core calls the callbacks on the thread that performs the cache operation; for
a login that is an sf_core blocking worker thread, not a host thread. Several
logins can call the callbacks at the same time, so `user_data` and everything it
reaches must be safe to use concurrently from any thread.

There is no timeout. A callback that does not return blocks that login. When
`disable_parallel_user_prompt` is true, which is the default, MFA and SSO logins
take a per-user-and-host prompt lock before reading the cache and wait for it
without a timeout. A hung callback therefore also blocks other MFA and SSO
logins for the same user and host. Logins for other users and hosts are
unaffected.

The callback types use the `C-unwind` ABI. sf_core catches a Rust panic that
unwinds out of a callback and reports it as a cache error. A host exception
(for example a C++ exception or a managed exception) must not unwind across the
boundary; catch it in the callback and return `ERROR`.

## Lifetime of the callbacks

The function pointers and `user_data` must stay valid until `release` returns.
sf_core calls `release` exactly once, after the cache has been replaced and
every login that took it has finished. That can happen on the thread that
calls `configure` or on a login thread.

When `release` is null, sf_core never signals that it has stopped using the
callbacks, so the function pointers and `user_data` must stay valid for the
rest of the process.

## Buffers returned by `get`

`get` writes a buffer pointer to `*out_buf` and its length in bytes to
`*out_len`. sf_core initializes both to null and zero before the call.

- On `OK`, the buffer holds the token as UTF-8. Invalid UTF-8, a buffer larger
  than 1 MiB, or a null pointer with a non-zero length is a read error.
- Whenever `*out_buf` is non-null after `get` returns, with any status, or when
  `get` unwinds, `*out_buf` and `*out_len` must already form a pair that `free`
  accepts. sf_core passes both to `free` exactly once, after it has finished
  reading the buffer.
- sf_core never frees a buffer it did not receive, and never calls `free` with
  a null pointer.

`token` passed to `save`, and `key` passed to all three callbacks, are borrowed
for the duration of the call only. Keys are UTF-8 strings of the form
`SnowflakeTokenCache.v2.<TokenType>.<sha256hex>`. A host stores and looks up a
key as given and does not need to parse it.
