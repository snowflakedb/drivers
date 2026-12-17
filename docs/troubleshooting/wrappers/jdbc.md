# JDBC wrapper

JDBC-specific troubleshooting for the sf_core-based `snowflake-jdbc` driver:
native-library loading over JNI, the two-way logging bridge (which is where most
JDBC-specific confusion lives), and the fact that the core TLS stack is **not**
JSSE. For auth, TLS/CRL, and query issues that aren't JDBC-specific, follow the
links into the [core pages](../index.md).

Source tree: `jdbc/` (Java) + `jdbc_bridge/` (Rust JNI bridge).

---

## Architecture

```
java.sql API  (DriverManager / DataSource)
        │  net.snowflake.client.api.driver.SnowflakeDriver   (URL: jdbc:snowflake://…)
        ▼
jdbc_bridge  (JNI)                       jdbc_bridge/src/
        ▼
sf_core  (protobuf dispatch, Rust-native HTTP + TLS)
```

The driver class is `net.snowflake.client.api.driver.SnowflakeDriver`; connection
URLs start with `jdbc:snowflake://`, or are exactly `jdbc:snowflake:auto` (optionally
`?connectionName=<profile>`) to connect from a `connections.toml` profile — without
`connectionName` the default profile is used (`SNOWFLAKE_DEFAULT_CONNECTION_NAME`,
see [Runbook §4.1](../../troubleshooting-runbook.md#41-connectionstoml--configtoml)).
The core HTTP/TLS transport is **Rust-native
(rustls)**, reached over JNI — it is **not** the JVM's JSSE stack. That single fact
explains the TLS symptom below.

---

## Logging (the JDBC-specific part)

This is where JDBC differs most from the other wrappers, and where stale advice
causes the most wasted time. Two things are selectable:

### 1. Which logging framework receives the events

Selected by the JVM system property `net.snowflake.jdbc.loggerImpl`
(`jdbc/src/main/java/net/snowflake/client/internal/log/SFLoggerFactory.java`):

| `-Dnet.snowflake.jdbc.loggerImpl=…` | Framework | Default? |
|---|---|---|
| *(unset)* or `net.snowflake.client.log.JDK14Logger` | `java.util.logging` (JUL) | **yes** |
| `net.snowflake.client.log.SLF4JLogger` | SLF4J (→ logback / log4j2 / …) | no |

The default is **JUL**, not SLF4J. Any other value (a typo, a short name) also
selects JUL, with no warning.

### 2. Level and destination

- **Under SLF4J** — the driver does **not** set the level or destination. Your
  SLF4J backend (logback `logback.xml`, log4j2, …) controls everything, as for any
  library. If you see no driver logs, the level for the `net.snowflake` logger
  hierarchy is above what you expect, or no backend is on the classpath.
- **Under JUL (default)** — set the `TRACING` connection property to a
  `java.util.logging` level name (`ALL`, `FINE`, `INFO`, `SEVERE`, …). That
  activates JUL file logging to `~/snowflake_jdbc%u.log`
  (`Jdk14LoggerBootstrap`). It is **skipped** if you supply your own
  `-Djava.util.logging.config.file=…` (your external JUL config wins) or if you
  switched `loggerImpl` to SLF4J.
- **Easy Logging (`sf_client_config.json`) is not supported.** The driver does
  not read `sf_client_config.json` (beside the JAR or in `~`), ignores
  `SF_CLIENT_CONFIG_FILE`, and does not apply `client_config_file` (which is
  logged as an unknown parameter). For zero-code-change log collection, use
  troubleshooting mode ([Runbook §1](../../troubleshooting-runbook.md#1-troubleshooting-logs):
  `SNOWFLAKE_TROUBLESHOOTING_ENABLED=true` + `SNOWFLAKE_TROUBLESHOOTING_REPORT_PATH`);
  otherwise configure JUL (`TRACING` or `-Djava.util.logging.config.file`) or
  SLF4J as above.

> **There is no `sf.logLevel` property.** If you're carrying that over from older
> notes, drop it — it does nothing here. Use `TRACING` (JUL) or your SLF4J backend.

### Where the core (Rust) logs go

You do **not** get a separate `sf_core` log file with JDBC. Java-origin logs are
emitted **through** the core tracing pipeline and then handed back to your Java
logger, and core-origin events are delivered onto that same Java logger
(`CoreLogger` + `jdbc_bridge` `SFLoggerLayer`; see
[docs/logging/logging-architecture.md](../../logging/logging-architecture.md)).
So the core's `log_path` file layer does **not** apply to JDBC — configure JUL or
SLF4J and everything lands there. See
[logging-diagnostics.md](../core/logging-diagnostics.md#log_path-gates-the-core-file-layer-toml--odbc).

When **troubleshooting mode** is active, the driver opens the level gate and
force-delivers all wrapper logs to the diagnostic layer regardless of the
configured level — see
[Runbook §1](../../troubleshooting-runbook.md#1-troubleshooting-logs) /
[§2](../../troubleshooting-runbook.md#2-connection-diagnosis).

---

## Symptom: `UnsatisfiedLinkError` / native library fails to load

The JNI layer could not load the native bridge library (`libjdbc_bridge.so` /
`libjdbc_bridge.dylib` / `jdbc_bridge.dll`, which embeds sf_core). This is the JDBC
analog of Python's `_core` import failure.

The loader (`jdbc/src/main/java/net/snowflake/client/internal/unicore/NativeLibraryLoader.java`)
takes the first source that is set, once per JVM, while `SnowflakeDriver` initializes
(`Class.forName` at application bootstrap, or JDBC 4 SPI on the first
`DriverManager.getConnection` if the class was not loaded earlier). Apps with a tight
connect SLA should load the driver class during startup so `connect()` does not extract
or `System.load`.

Resolution order:

1. the `CORE_PATH` environment variable — an absolute path to the library;
2. the `-Djdbc.library.path` system property — an absolute path;
3. the library bundled in the jar under
   `/net/snowflake/client/internal/unicore/native/<os>-<arch>[-gnu|-musl]/`,
   extracted to a temp directory and loaded from there. On Linux the libc flavor is
   detected; `-Djdbc.libc=gnu|musl` overrides it. FIPS jars on macOS and Windows
   also carry the AWS-LC FIPS libraries, listed in `companions.txt` in the same
   directory; those are extracted next to the bridge and loaded before it. Linux
   FIPS natives link the module into the bridge and carry no companions.

A stale `CORE_PATH` from a dev setup therefore wins over the bundled library.

The extract directory (`java.io.tmpdir`, default `/tmp`) must be writable, have
about 30 MB free, and allow execution. `noexec` mounts, a full disk, and a
read-only root fail at extract or `System.load`, not as a missing-resource
error. Override with `-Djava.io.tmpdir` or skip extract via `CORE_PATH` /
`-Djdbc.library.path`. Linux gnu natives need glibc 2.28+. Alpine/musl images
need `apk add --no-cache libgcc`.

Each JVM extracts into its own `snowflake-jdbc-native-<version>*` directory
(up to about 30 MB) and registers it for `deleteOnExit`. The directory is
mode 700 on POSIX systems; on Windows it has the default ACLs of the temp
directory. On Linux and macOS a clean exit leaves nothing behind. On Windows
the DLL is still loaded at exit, so the copy is never removed then and is
reclaimed by a later start. A crash or `kill -9` also leaves the copy behind.
Each extract holds an exclusive lock on `.lock` in its own directory when the
file system supports locks; the OS releases it when the process dies. If
locking is unsupported (for example NFS without `lockd`), the driver still
loads. After the library loads, a background thread deletes sibling directories
that are real directories (not symlinks), belong to the same user, are older
than 10 minutes, and whose lock is free or absent. Copies left by older
lockless loaders are therefore removed after 10 minutes even if that JVM is
still running. On Linux and macOS this
does not affect the running process, which already mapped the library. On
Windows the delete fails on the loaded DLL and is retried on a later load.
`CORE_PATH` and `-Djdbc.library.path` skip both the extract and the cleanup.
They load one file and no companions, so a macOS or Windows FIPS bridge loaded
that way needs its AWS-LC library on the OS loader's search path.

Failure messages:

- **`Native library not found in JAR at <resource>`** — the jar on the classpath
  carries no library for this platform. The message names the running OS/arch and
  the classifier to depend on (`linux-x86_64`, `linux-aarch_64`, `osx-aarch_64`,
  …) or `snowflake-jdbc-native-all`, and their `-fips` counterparts. The
  classifier-less `snowflake-jdbc-native` artifact carries none by design. The
  same message appears with a classifier jar built for a different OS / CPU. On
  Alpine/musl, if the jar has a glibc native and no musl native, the message says
  the jar carries only the glibc native.
- **`Failed to read the companion library list`** — `companions.txt` in the
  platform directory is unreadable or names a path rather than a file. The jar
  is damaged or was repackaged.
- **`Failed to extract the bundled native library`** — `createTempDirectory` or
  the copy failed (read-only tmpdir, disk full, or a file `companions.txt`
  lists is missing from the jar). The cause is the underlying `IOException`.
- **`Failed to load the native library`** — extract succeeded but `System.load`
  failed (`noexec`, wrong arch, missing glibc/libgcc). The cause is the
  `UnsatisfiedLinkError`.

A failed load is logged at error and cached as `SQLException` (SQLSTATE
`08001`). `connect()` rethrows that failure. It is not allowed to escape
`SnowflakeDriver` class initialization: that would poison the class as
`NoClassDefFoundError` and DriverManager SPI would report no suitable driver.
It is not `NoClassDefFoundError: Could not initialize class …ProtobufApis`.

A shading step that strips the `native/` resources from a fat jar produces the
missing-resource message; verify the resource is still present in the final
artifact. For a FIPS jar on macOS or Windows, also keep `companions.txt` and the
`*aws_lc_fips*` files beside the bridge; without the manifest the bridge loads
alone and `System.load` fails on the missing AWS-LC library.

---

## Symptom: no driver logs appear

Walk the two selectors above, in order:

1. Which `loggerImpl`? Default is **JUL** — if you configured a `logback.xml` but
   never set `-Dnet.snowflake.jdbc.loggerImpl=net.snowflake.client.log.SLF4JLogger`,
   the driver is still on JUL and ignoring logback.
2. **JUL path:** is the `TRACING` connection property set? Is a competing
   `-Djava.util.logging.config.file` present (which suppresses the built-in JUL
   file setup)?
3. **SLF4J path:** is a backend on the classpath, and is the `net.snowflake`
   logger level low enough?
4. **Easy Logging (`sf_client_config.json` / `SF_CLIENT_CONFIG_FILE` / `client_config_file`)?**
   Not supported — the file and environment variable are ignored. Switch to
   troubleshooting mode ([Runbook §1](../../troubleshooting-runbook.md#1-troubleshooting-logs)),
   `TRACING`, `-Djava.util.logging.config.file`, or SLF4J.

---

## Symptom: TLS/certificate errors, and the JVM truststore has no effect

Setting `-Djavax.net.ssl.trustStore` (or editing the JDK `cacerts`) does **not**
change the driver's connection trust decisions. The core transport is rustls-based
and does not consult JSSE — exactly as `REQUESTS_CA_BUNDLE` is ignored on the
Python side.

**Resolution:** supply the trust anchor to the core as the `custom_root_store_path`
connection property. It **replaces** the whole root store (it is not additive, and
`extra_root_store_path` is not available in JDBC) — put both public and private CAs
into the one PEM bundle if you need both. The `SSL_CERT_FILE` / `SSL_CERT_DIR`
environment variables of the JVM process (not `-D` properties) are honored on the
default path as the source of OS roots. See
[cert-chain.md §B2](../core/crl-tls/cert-chain.md#b2-custom-trust-store-empty-or-malformed)
and, to reproduce outside the JVM entirely,
[tls-client-tool.md](../core/tls-client-tool.md).

---

## Result delivery

The native bridge owns the Arrow C stream and keeps each current `RecordBatch`
alive. JDBC wraps those columnar buffers with direct `ByteBuffer`s (`NewDirectByteBuffer`)
and the existing converters read them in place. Result reads have no Arrow Java
allocator and no `--add-opens=java.base/java.nio` requirement.

Cell values stay in native Arrow buffers until a converter materializes a Java
object (for example a `String` or `byte[]` from a variable-width column). Direct
buffers from a batch are invalid after the next batch load or stream close.
Bound in-flight native memory with `CLIENT_MEMORY_LIMIT` /
`CLIENT_PREFETCH_THREADS` and consume the result incrementally — see
[query-execution.md → OOM on a large result set](../core/query-execution.md#symptom-oom-on-a-large-result-set).

---

## Symptom: `InaccessibleObjectException` / "module java.base does not open java.nio"

The universal driver does not need `--add-opens=java.base/java.nio=ALL-UNNAMED`
on its own: Arrow Java is no longer on the classpath. If the exception still
appears, something else in the application is reaching into `java.nio.Buffer`
reflectively.

1. **Legacy snowflake-jdbc on the classpath.** The pinned `snowflake-jdbc`
   artifact (pre-removal) bundles Arrow Memory and still asks for the open on
   Java 17+. The project's `referenceTest` and `parityTest` Gradle tasks already
   set the flag; downstream applications that keep the legacy driver side-by-side
   need the same JVM arg.
2. **A different library.** Netty direct-buffer helpers and some JSON parsers
   also hit `java.nio.Buffer`. The driver itself does not; narrow the flag to
   the offender's modules.

---

## Auth, session expiry, timeouts

Not JDBC-specific — the behavior is in the core; JDBC forwards connection
properties/URL parameters through to sf_core:

- Key-pair (JWT), PAT, OAuth, MFA, external-browser/Okta →
  [authentication.md](../core/authentication.md).
- A persistent `390114` after a working connect means the master token expired —
  reconnect; and `CLIENT_SESSION_KEEP_ALIVE` runs a heartbeat for long-idle
  connections. See
  [authentication.md § Session expiry & renewal](../core/authentication.md#session-expiry--renewal).
- For positive N, `Statement.setQueryTimeout(N)` sends
  `STATEMENT_TIMEOUT_IN_SECONDS=N` to Snowflake and sets a client budget of
  N + 60 seconds. A smaller connection `queryTimeout` takes precedence.
  The driver aborts the query when the client budget expires.
- The login timeout comes from the `loginTimeout` connection property (or
  `SnowflakeDataSource.setLoginTimeout`); `DriverManager.setLoginTimeout` is **not**
  read by the driver. Retry behavior and 503s are core-wide —
  [query-execution.md § Retries & 503s](../core/query-execution.md#retries--503s).

---

## Connection properties: JDBC-specific behavior

Most connection properties forward straight through to the core (follow the
[core pages](../index.md) for their semantics). A few have JDBC-specific names or
value handling that explains a setting "not taking":

| Property | Behavior |
|---|---|
| `useProxy` | `true` or `on` activates the connection-level proxy and requires both `proxyHost` and `proxyPort`. When false or absent, the driver falls back to JVM proxy properties only when `-Dhttp.useProxy=true`. |
| `proxyHost` / `proxyPort` / `proxyUser` / `proxyPassword` | The driver's proxy, set as connection properties (or the matching `SnowflakeDataSource` setters). These map to the core's `proxy_host`, `proxy_port`, `proxy_user`, and `proxy_password` settings. Connection-level settings take precedence over JVM proxy settings. See [proxy-tls.md](../core/crl-tls/proxy-tls.md). |
| `nonProxyHosts` | Hosts that bypass the proxy. Accepts the **legacy Java forms** — pipe-delimited (`host1\|host2`) and the `*.host` subdomain glob — and normalizes them (pipe→comma, `*.foo.com`→`.foo.com`). Note the resulting leading-dot form matches the **apex** host too, a slight over-match versus Java's subdomain-only glob. |
| JVM proxy properties | With `-Dhttp.useProxy=true`, the driver reads the legacy `http.proxy*`, `https.proxy*`, `http.proxyProtocol`, and `http.nonProxyHosts` properties and combines `NO_PROXY` with the bypass list. |
| `proxyProtocol` / `disableSocksProxy` | Accepted on `SnowflakeDataSource` for source compatibility. `proxyProtocol=https` maps to core `proxy_scheme=https` (TLS to the proxy). `disableSocksProxy` does not change routing; the native transport does not use JVM SOCKS. |
| Canonical `proxy` / `proxy_host` / `use_proxy_env` | If any of these is set, the legacy `useProxy` / `proxyHost` / `proxyPort` / … properties and the JVM proxy properties are **ignored** — the canonical settings are used as given. |
| Proxy errors | `useProxy=true` with a missing host or port fails with `INVALID_PROXY_PROPERTIES` (vendor code `200051`, SQLSTATE `08000`): `Both proxy host and port values are needed.`; a non-numeric port gives `Could not parse proxy port number.` |
| `workloadIdentityProvider` / `workloadIdentityEntraResource` / `workloadIdentityImpersonationPath` / `workloadIdentityAwsUseOutboundToken` / `wifHost` (or `workloadIdentityHost`) | JDBC names for the core workload-identity settings (`workload_identity_provider`, `workload_identity_entra_resource`, `workload_identity_impersonation_path`, `workload_identity_aws_use_outbound_token`, `wif_host`) — see [authentication.md](../core/authentication.md). A non-empty `workloadIdentityAwsExternalId` with `authenticator=WORKLOAD_IDENTITY` and the AWS provider is rejected: `Connection property workloadIdentityAwsExternalId is not enabled`. |
| `loginTimeout` / `queryTimeout` / `queryTimeoutSeconds` | Login and client query budgets in seconds. The connection query budget caps the N + 60-second client budget set by `Statement.setQueryTimeout(N)`. |
| `maxHttpRetries` / `putGetMaxRetries` | Retry-count caps for query HTTP calls and for PUT/GET transfers, respectively. |
| `upload_stream_max_buffer_bytes` / `uploadStreamMaxBufferBytes` | Bytes of one `uploadStream` payload, counted before compression, kept in native memory (outside the JVM heap, so `-Xmx` does not bound it) before it spills to a temporary file in `put_tempdir` (default 134217728, 128 MiB; the system temp directory when `put_tempdir` is unset). Applies to each concurrent `uploadStream` call separately, so lower it when many streams run in parallel. `0` uses the default, `-1` never spills, and any other negative or non-numeric value is rejected. `SnowflakeDataSource.setUploadStreamMaxBufferBytes(long)` sets the same property. |
| `allowUnderscoresInHost` | Permits `_` in the account host. Relevant to the SSO underscore→hyphen rule — see [authentication.md](../core/authentication.md). |
| `min_tls_version` / `max_tls_version` | Pin the TLS window (`tls12` / `tls13`); an inverted window is rejected up front. See [tls-handshake.md](../core/crl-tls/tls-handshake.md). |

Logging (`tracing`, `net.snowflake.jdbc.loggerImpl`) and the trust store
(`custom_root_store_path`) are covered in the sections above.

---

## Connection setup

```java
String url = "jdbc:snowflake://myaccount.snowflakecomputing.com";
Properties props = new Properties();
props.put("user", "me");
props.put("password", "...");
props.put("warehouse", "wh");
props.put("db", "db");
props.put("schema", "sc");
// Turn up JUL file logging while diagnosing (default logger impl):
props.put("tracing", "ALL");
try (Connection con = DriverManager.getConnection(url, props)) {
    // ...
}
```

---

Related: [authentication.md](../core/authentication.md) ·
[cert-chain.md](../core/crl-tls/cert-chain.md) ·
[query-execution.md](../core/query-execution.md) ·
[logging-diagnostics.md](../core/logging-diagnostics.md) ·
[tls-client-tool.md](../core/tls-client-tool.md) · up to the
[deep-dive index](../index.md) · [Runbook](../../troubleshooting-runbook.md)
