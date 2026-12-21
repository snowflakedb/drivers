use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use sf_core::apis::database_driver_v1::{ApiError, DatabaseDriverV1, Setting};
use sf_core::config::rest_parameters::BrowserOpenFn;
use sf_core::config::{ParamKey, param_names};
use url::Url;
use wiremock::MockServer;

pub fn get_loopback(url: &Url) -> std::io::Result<()> {
    let host = url.host_str().expect("loopback host");
    let port = url.port().expect("loopback port");
    let mut stream = std::net::TcpStream::connect((host, port))?;
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_string(),
    };
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    Ok(())
}

pub fn opener_recording(
    seen: Arc<Mutex<Option<String>>>,
    on_url: impl Fn(&str) + Send + Sync + 'static,
) -> BrowserOpenFn {
    Arc::new(move |url: &str| {
        *seen.lock().expect("seen lock") = Some(url.to_string());
        on_url(url);
        Ok(())
    })
}

pub async fn connect_with_opener(
    server: &MockServer,
    extras: &[(ParamKey, &str)],
    opener: BrowserOpenFn,
) -> Result<(), String> {
    connect_with_opener_api(server, extras, opener)
        .await
        .map_err(|err| err.to_string())
}

pub async fn connect_with_opener_api(
    server: &MockServer,
    extras: &[(ParamKey, &str)],
    opener: BrowserOpenFn,
) -> Result<(), ApiError> {
    let uri = Url::parse(&server.uri()).expect("mock uri");
    let mut options: HashMap<String, Setting> = [
        (param_names::ACCOUNT, "testaccount"),
        (param_names::USER, "alice"),
        (param_names::HOST, uri.host_str().expect("mock host")),
        (param_names::PROTOCOL, "http"),
        (param_names::SERVER_URL, server.uri().as_str()),
        (param_names::AUTHENTICATION_TIMEOUT, "15"),
        (param_names::CLIENT_STORE_TEMPORARY_CREDENTIAL, "false"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), Setting::String(v.to_string())))
    .collect();
    options.insert(
        param_names::PORT.into(),
        Setting::Int(i64::from(uri.port().expect("mock port"))),
    );
    for (k, v) in extras {
        options.insert((*k).into(), Setting::String((*v).to_string()));
    }

    let ds = DatabaseDriverV1::new();
    let db = ds.database_new();
    ds.database_init(db)?;
    let conn = ds.connection_new();
    ds.connection_set_options(conn, options, false, None)
        .await?;
    ds.connection_set_browser_opener(conn, opener).await?;
    let result = ds.connection_init(None, conn, db).await;
    let _ = ds.connection_release(conn);
    result
}
