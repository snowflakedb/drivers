use std::fmt;

use snafu::ResultExt;
use tracing::dispatcher::{self, Dispatch};

use super::{
    CacheKey, TokenCache, TokenCacheError, TokenRemovalSnafu, TokenRetrievalSnafu,
    TokenStorageSnafu, build_cache_key, validate_key_components,
};

pub struct BackendCallError {
    kind: String,
}

impl BackendCallError {
    pub fn new(kind: impl Into<String>) -> Self {
        Self { kind: kind.into() }
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    fn into_failure(self, operation: &'static str) -> BackendFailure {
        tracing::warn!(operation, error_type = %self.kind, "Token cache backend call failed");
        BackendFailure { kind: self.kind }
    }
}

#[derive(Debug)]
struct BackendFailure {
    kind: String,
}

impl fmt::Display for BackendFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "token cache backend raised {}", self.kind)
    }
}

impl std::error::Error for BackendFailure {}

pub trait TokenCacheBackend: Send + Sync {
    fn read(&self, key: &str) -> Result<Option<String>, BackendCallError>;
    fn write(&self, key: &str, token: &str) -> Result<(), BackendCallError>;
    fn remove(&self, key: &str) -> Result<(), BackendCallError>;
}

pub struct BackendTokenCache<B> {
    backend: B,
    log_dispatch: Dispatch,
}

impl<B: TokenCacheBackend> BackendTokenCache<B> {
    pub fn new(backend: B, log_dispatch: Dispatch) -> Self {
        Self {
            backend,
            log_dispatch,
        }
    }

    fn call<T>(
        &self,
        operation: &'static str,
        call: impl FnOnce(&B) -> Result<T, BackendCallError>,
    ) -> Result<T, BackendFailure> {
        dispatcher::with_default(&self.log_dispatch, || {
            call(&self.backend).map_err(|error| error.into_failure(operation))
        })
    }
}

impl<B: TokenCacheBackend> TokenCache for BackendTokenCache<B> {
    fn add_token(&self, key: &CacheKey, token_value: &str) -> Result<(), TokenCacheError> {
        validate_key_components(key)?;
        let key = build_cache_key(key);
        self.call("write", |backend| backend.write(&key, token_value))
            .boxed()
            .context(TokenStorageSnafu)
    }

    fn remove_token(&self, key: &CacheKey) -> Result<(), TokenCacheError> {
        validate_key_components(key)?;
        let key = build_cache_key(key);
        self.call("remove", |backend| backend.remove(&key))
            .boxed()
            .context(TokenRemovalSnafu)
    }

    fn get_token(&self, key: &CacheKey) -> Result<Option<String>, TokenCacheError> {
        validate_key_components(key)?;
        let key = build_cache_key(key);
        self.call("read", |backend| backend.read(&key))
            .boxed()
            .context(TokenRetrievalSnafu)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing::Subscriber;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::{Context, SubscriberExt};

    use super::*;
    use crate::logging::normalize_event;
    use crate::token_cache::TokenType;

    type Calls = Arc<Mutex<Vec<(&'static str, String)>>>;

    struct RecordingBackend {
        calls: Calls,
    }

    impl TokenCacheBackend for RecordingBackend {
        fn read(&self, key: &str) -> Result<Option<String>, BackendCallError> {
            self.calls.lock().unwrap().push(("read", key.to_owned()));
            Ok(Some("from-backend".to_owned()))
        }

        fn write(&self, key: &str, token: &str) -> Result<(), BackendCallError> {
            self.calls
                .lock()
                .unwrap()
                .push(("write", format!("{key}={token}")));
            Ok(())
        }

        fn remove(&self, key: &str) -> Result<(), BackendCallError> {
            self.calls.lock().unwrap().push(("remove", key.to_owned()));
            Ok(())
        }
    }

    struct FailingBackend;

    fn failure() -> BackendCallError {
        BackendCallError::new("keyring.errors.KeyringLocked")
    }

    impl TokenCacheBackend for FailingBackend {
        fn read(&self, _key: &str) -> Result<Option<String>, BackendCallError> {
            Err(failure())
        }

        fn write(&self, _key: &str, _token: &str) -> Result<(), BackendCallError> {
            Err(failure())
        }

        fn remove(&self, _key: &str) -> Result<(), BackendCallError> {
            Err(failure())
        }
    }

    fn key() -> CacheKey {
        CacheKey {
            token_type: TokenType::MfaToken,
            idp: String::new(),
            snowflake: "https://acct.snowflakecomputing.com".to_owned(),
            username: "ALICE".to_owned(),
            role: String::new(),
        }
    }

    fn enabled_dispatch() -> Dispatch {
        Dispatch::new(tracing_subscriber::registry())
    }

    fn recording_cache() -> (BackendTokenCache<RecordingBackend>, Calls) {
        let calls = Calls::default();
        let cache = BackendTokenCache::new(
            RecordingBackend {
                calls: Arc::clone(&calls),
            },
            enabled_dispatch(),
        );
        (cache, calls)
    }

    #[test]
    fn should_route_calls_to_backend_under_built_cache_key() {
        let (cache, calls) = recording_cache();

        cache.add_token(&key(), "token").unwrap();
        let read = cache.get_token(&key()).unwrap();
        cache.remove_token(&key()).unwrap();

        let built = build_cache_key(&key());
        assert_eq!(read.as_deref(), Some("from-backend"));
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                ("write", format!("{built}=token")),
                ("read", built.clone()),
                ("remove", built),
            ]
        );
    }

    #[test]
    fn should_reject_key_with_empty_username_without_calling_backend() {
        let (cache, calls) = recording_cache();
        let key = CacheKey {
            username: String::new(),
            ..key()
        };

        let write = cache.add_token(&key, "token").unwrap_err();
        let read = cache.get_token(&key).unwrap_err();
        let remove = cache.remove_token(&key).unwrap_err();

        for error in [&write, &read, &remove] {
            assert!(matches!(error, TokenCacheError::InvalidKeyFormat { .. }));
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn should_reject_oauth_key_with_empty_idp_without_calling_backend() {
        let (cache, calls) = recording_cache();
        let key = CacheKey {
            token_type: TokenType::OAuthAccessToken,
            ..key()
        };

        let read = cache.get_token(&key).unwrap_err();

        assert!(matches!(read, TokenCacheError::InvalidKeyFormat { .. }));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn should_map_backend_failures_to_operation_errors_carrying_only_the_type() {
        let cache = BackendTokenCache::new(FailingBackend, enabled_dispatch());

        let write = cache.add_token(&key(), "token").unwrap_err();
        let read = cache.get_token(&key()).unwrap_err();
        let remove = cache.remove_token(&key()).unwrap_err();

        assert!(matches!(&write, TokenCacheError::TokenStorage { .. }));
        assert!(matches!(&read, TokenCacheError::TokenRetrieval { .. }));
        assert!(matches!(&remove, TokenCacheError::TokenRemoval { .. }));
        for error in [&write, &read, &remove] {
            let source = std::error::Error::source(error).unwrap().to_string();
            assert_eq!(
                source,
                "token cache backend raised keyring.errors.KeyringLocked"
            );
            let rendered = format!("{error:?}{error}");
            assert!(rendered.contains("keyring.errors.KeyringLocked"));
            assert!(!rendered.contains("detail"));
        }
    }

    struct CaptureLayer {
        events: Arc<Mutex<Vec<(u32, String)>>>,
    }

    impl<S: Subscriber> Layer<S> for CaptureLayer {
        fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
            let normalized = normalize_event(event);
            self.events
                .lock()
                .unwrap()
                .push((normalized.level, normalized.message));
        }
    }

    #[test]
    fn should_log_only_the_failure_type_at_warn_and_never_the_message() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let dispatch = Dispatch::new(tracing_subscriber::registry().with(CaptureLayer {
            events: Arc::clone(&events),
        }));
        let cache = BackendTokenCache::new(FailingBackend, dispatch);

        std::thread::spawn(move || cache.get_token(&key()))
            .join()
            .unwrap()
            .unwrap_err();

        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, 1);
        assert!(events[0].1.contains("keyring.errors.KeyringLocked"));
        assert!(events[0].1.contains("read"));
        assert!(!events[0].1.contains("detail"));
        assert!(events.iter().all(|(level, _)| *level == 1));
    }
}
