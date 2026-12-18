use std::time::Duration;

use super::error::{InitSnafu, LogError};
use async_trait::async_trait;
use opentelemetry::trace::TracerProvider;
use opentelemetry::{KeyValue, global};
use opentelemetry_http::HttpClient;
use opentelemetry_otlp::{OTEL_EXPORTER_OTLP_TIMEOUT_DEFAULT, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{MeterProviderBuilder, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{RandomIdGenerator, Sampler, SdkTracerProvider, Tracer};
use opentelemetry_semantic_conventions::SCHEMA_URL;
use opentelemetry_semantic_conventions::resource::SERVICE_VERSION;

use crate::env_vars::{
    OTEL_EXPORTER_OTLP_METRICS_TIMEOUT, OTEL_EXPORTER_OTLP_TIMEOUT,
    OTEL_EXPORTER_OTLP_TRACES_TIMEOUT,
};

#[derive(Debug)]
struct ExportRuntime {
    handle: tokio::runtime::Handle,
    runtime: Option<tokio::runtime::Runtime>,
}

impl ExportRuntime {
    fn new() -> Result<Self, LogError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("sf-otlp-export")
            .enable_all()
            .build()
            .map_err(|err| {
                InitSnafu {
                    message: err.to_string(),
                }
                .build()
            })?;
        Ok(Self {
            handle: runtime.handle().clone(),
            runtime: Some(runtime),
        })
    }
}

impl Drop for ExportRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[derive(Debug)]
struct OtlpHttpClient {
    client: reqwest::Client,
    runtime: ExportRuntime,
}

#[async_trait]
impl HttpClient for OtlpHttpClient {
    async fn send_bytes(
        &self,
        request: http::Request<opentelemetry_http::Bytes>,
    ) -> Result<http::Response<opentelemetry_http::Bytes>, opentelemetry_http::HttpError> {
        let request = reqwest::Request::try_from(request)?;
        let client = self.client.clone();
        self.runtime
            .handle
            .spawn(async move {
                let mut response = client.execute(request).await?.error_for_status()?;
                let headers = std::mem::take(response.headers_mut());
                let mut http_response = http::Response::builder()
                    .status(response.status())
                    .body(response.bytes().await?)?;
                *http_response.headers_mut() = headers;
                Ok(http_response)
            })
            .await?
    }
}

fn otlp_timeout(signal_timeout_var: &str, lookup: impl Fn(&str) -> Option<String>) -> Duration {
    let parse = |name: &str| {
        let value = lookup(name)?;
        match value.parse::<u64>() {
            Ok(millis) => Some(Duration::from_millis(millis)),
            Err(_) => {
                tracing::warn!(env_var = name, "Ignoring non-numeric OTLP export timeout");
                None
            }
        }
    };
    let timeout = parse(signal_timeout_var)
        .or_else(|| parse(OTEL_EXPORTER_OTLP_TIMEOUT))
        .unwrap_or(OTEL_EXPORTER_OTLP_TIMEOUT_DEFAULT);
    tracing::debug!(
        env_var = signal_timeout_var,
        timeout_ms = timeout.as_millis(),
        "OTLP export timeout"
    );
    timeout
}

fn otlp_http_client(signal_timeout_var: &str) -> Result<OtlpHttpClient, LogError> {
    let client = reqwest::Client::builder()
        .timeout(otlp_timeout(signal_timeout_var, |name| {
            std::env::var(name).ok()
        }))
        .no_proxy()
        .build()
        .map_err(|err| {
            InitSnafu {
                message: err.to_string(),
            }
            .build()
        })?;
    Ok(OtlpHttpClient {
        client,
        runtime: ExportRuntime::new()?,
    })
}

fn resource() -> Resource {
    Resource::builder()
        .with_service_name(env!("CARGO_PKG_NAME"))
        .with_schema_url(
            [KeyValue::new(SERVICE_VERSION, env!("CARGO_PKG_VERSION"))],
            SCHEMA_URL,
        )
        .build()
}

// Construct MeterProvider for MetricsLayer
pub fn _init_meter_provider() -> Result<SdkMeterProvider, LogError> {
    crate::tls::ensure_crypto_provider();
    let exporter = opentelemetry_otlp::MetricExporter::builder()
        .with_http()
        .with_http_client(otlp_http_client(OTEL_EXPORTER_OTLP_METRICS_TIMEOUT)?)
        .with_temporality(opentelemetry_sdk::metrics::Temporality::default())
        .with_endpoint("http://localhost:8318")
        .build()
        .map_err(|e| {
            InitSnafu {
                message: e.to_string(),
            }
            .build()
        })?;

    let reader = PeriodicReader::builder(exporter)
        .with_interval(std::time::Duration::from_secs(30))
        .build();

    let meter_provider = MeterProviderBuilder::default()
        .with_resource(resource())
        .with_reader(reader)
        .build();

    global::set_meter_provider(meter_provider.clone());

    Ok(meter_provider)
}

// Construct TracerProvider for OpenTelemetryLayer
pub fn init_tracer() -> Result<Tracer, LogError> {
    crate::tls::ensure_crypto_provider();
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_http_client(otlp_http_client(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT)?)
        .with_endpoint("http://localhost:8318/v1/traces")
        .with_protocol(opentelemetry_otlp::Protocol::HttpJson)
        .build()
        .map_err(|e| {
            InitSnafu {
                message: e.to_string(),
            }
            .build()
        })?;

    let tracer_provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(
            1.0,
        ))))
        .with_id_generator(RandomIdGenerator::default())
        .with_resource(resource())
        .with_batch_exporter(exporter)
        .build();

    let tracer = tracer_provider.tracer("sf_core");
    Ok(tracer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn lookup_from(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        move |name| vars.get(name).cloned()
    }

    #[test]
    fn otlp_timeout_prefers_signal_specific_var() {
        let lookup = lookup_from(&[
            (OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, "1500"),
            (OTEL_EXPORTER_OTLP_TIMEOUT, "2500"),
        ]);
        assert_eq!(
            otlp_timeout(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, lookup),
            Duration::from_millis(1500)
        );
    }

    #[test]
    fn otlp_timeout_falls_back_to_general_var() {
        let lookup = lookup_from(&[(OTEL_EXPORTER_OTLP_TIMEOUT, "2500")]);
        assert_eq!(
            otlp_timeout(OTEL_EXPORTER_OTLP_METRICS_TIMEOUT, lookup),
            Duration::from_millis(2500)
        );
    }

    #[test]
    fn otlp_timeout_skips_invalid_signal_var() {
        let lookup = lookup_from(&[
            (OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, "fast"),
            (OTEL_EXPORTER_OTLP_TIMEOUT, "2500"),
        ]);
        assert_eq!(
            otlp_timeout(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, lookup),
            Duration::from_millis(2500)
        );
    }

    #[test]
    fn otlp_timeout_defaults_when_unset_or_invalid() {
        assert_eq!(
            otlp_timeout(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, lookup_from(&[])),
            OTEL_EXPORTER_OTLP_TIMEOUT_DEFAULT
        );
        let lookup = lookup_from(&[(OTEL_EXPORTER_OTLP_TIMEOUT, "-1")]);
        assert_eq!(
            otlp_timeout(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT, lookup),
            OTEL_EXPORTER_OTLP_TIMEOUT_DEFAULT
        );
    }

    #[tokio::test]
    async fn otlp_http_client_builds_and_drops_inside_async_context() {
        crate::tls::ensure_crypto_provider();
        let client = otlp_http_client(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT).unwrap();
        drop(client);
    }

    #[test]
    fn send_bytes_works_on_thread_without_tokio_runtime() {
        crate::tls::ensure_crypto_provider();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buffer = [0u8; 1024];
            while !received.ends_with(b"payload") {
                let read = stream.read(&mut buffer).unwrap();
                assert_ne!(read, 0, "connection closed before the body arrived");
                received.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
            received
        });

        let client = otlp_http_client(OTEL_EXPORTER_OTLP_TRACES_TIMEOUT).unwrap();
        let response = std::thread::spawn(move || {
            assert!(tokio::runtime::Handle::try_current().is_err());
            let request = http::Request::post(format!("http://{address}/v1/traces"))
                .body(opentelemetry_http::Bytes::from_static(b"payload"))
                .unwrap();
            #[expect(
                clippy::disallowed_methods,
                reason = "test checks otlp_http_client on a plain OS thread with no Tokio runtime"
            )]
            futures::executor::block_on(client.send_bytes(request))
        })
        .join()
        .unwrap()
        .unwrap();

        assert_eq!(response.status(), http::StatusCode::OK);
        assert_eq!(response.body().as_ref(), b"ok");
        let received = server.join().unwrap();
        assert!(received.starts_with(b"POST /v1/traces HTTP/1.1\r\n"));
    }
}
