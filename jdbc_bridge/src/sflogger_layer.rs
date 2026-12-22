use std::sync::OnceLock;

use jni::objects::{GlobalRef, JClass, JObject};
use jni::{JNIEnv, JavaVM};
use sf_core::logging::{
    DRAIN_THREAD_NAME, NormalizedEvent, WIRE_LEVEL_DEBUG, WIRE_LEVEL_ERROR, WIRE_LEVEL_INFO,
    WIRE_LEVEL_WARN,
};

/// Logger name for core-originated events (those with no wrapper logger name).
const CORE_LOGGER_NAME: &str = "net.snowflake.client.CoreLogger";

// Wrapper round-trip events carry a fully formatted message; deliver it verbatim
// to the originating logger. Core-originated events have no wrapper logger name,
// so prefix with source location before handing to the delivery logger.
fn delivery_fields(fields: &NormalizedEvent) -> (String, String) {
    if !fields.logger_name.is_empty() {
        (fields.logger_name.clone(), fields.message.clone())
    } else {
        (
            CORE_LOGGER_NAME.to_owned(),
            format!("[{}:{}] {}", fields.file, fields.line, fields.message),
        )
    }
}

pub(crate) struct SFLoggerLayer {
    jvm: JavaVM,
    logger_factory_class: GlobalRef,
    core_logger: OnceLock<GlobalRef>,
    thread_named: OnceLock<()>,
}

impl SFLoggerLayer {
    pub fn new(jvm: *mut jni::sys::JavaVM) -> jni::errors::Result<Self> {
        // SAFETY: `jvm` is the valid `JavaVM` pointer supplied by the JVM to `JNI_OnLoad`.
        let vm = unsafe { JavaVM::from_raw(jvm)? };
        let mut env = vm.get_env()?;
        let local_factory = env.find_class("net/snowflake/client/internal/log/SFLoggerFactory")?;
        let logger_factory_class = env.new_global_ref(local_factory)?;
        Ok(Self {
            jvm: vm,
            logger_factory_class,
            core_logger: OnceLock::new(),
            thread_named: OnceLock::new(),
        })
    }

    fn ensure_thread_named(&self, env: &mut JNIEnv<'_>) {
        if self.thread_named.get().is_some() {
            return;
        }
        let result: jni::errors::Result<()> = (|| {
            let thread_class = env.find_class("java/lang/Thread")?;
            let current = env
                .call_static_method(thread_class, "currentThread", "()Ljava/lang/Thread;", &[])?
                .l()?;
            let name = env.new_string(DRAIN_THREAD_NAME)?;
            env.call_method(
                current,
                "setName",
                "(Ljava/lang/String;)V",
                &[(&name).into()],
            )?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                let _ = self.thread_named.set(());
            }
            Err(e) => {
                let _ = env.exception_clear();
                tracing::debug!(cause = ?e, "failed to name JVM log drain thread");
            }
        }
    }

    fn delivery_logger<'local>(
        &self,
        env: &mut JNIEnv<'local>,
        logger_name: &str,
    ) -> jni::errors::Result<JObject<'local>> {
        let logger_factory: &JClass = self.logger_factory_class.as_obj().into();
        let logger_name = env.new_string(logger_name)?;
        env.call_static_method(
            logger_factory,
            "getDeliveryLogger",
            "(Ljava/lang/String;)Lnet/snowflake/client/internal/log/SFLogger;",
            &[(&logger_name).into()],
        )?
        .l()
    }

    fn core_logger(&self, env: &mut JNIEnv<'_>) -> jni::errors::Result<GlobalRef> {
        if let Some(logger) = self.core_logger.get() {
            return Ok(logger.clone());
        }

        let local = self.delivery_logger(env, CORE_LOGGER_NAME)?;
        let logger = env.new_global_ref(local)?;
        let _ = self.core_logger.set(logger.clone());
        Ok(self.core_logger.get().cloned().unwrap_or(logger))
    }

    fn core_debug_enabled(&self, env: &mut JNIEnv<'_>) -> jni::errors::Result<bool> {
        let logger = self.core_logger(env)?;
        env.call_method(logger.as_obj(), "isDebugEnabled", "()Z", &[])?
            .z()
    }

    fn deliver(
        &self,
        env: &mut JNIEnv<'_>,
        fields: &NormalizedEvent,
        logger_name: &str,
        log_msg: &str,
    ) -> jni::errors::Result<()> {
        let level_str = match fields.level {
            WIRE_LEVEL_ERROR => "error",
            WIRE_LEVEL_WARN => "warn",
            WIRE_LEVEL_INFO => "info",
            _ => "debug",
        };
        let java_log_msg = env.new_string(log_msg)?;

        if fields.logger_name.is_empty() {
            let logger = self.core_logger(env)?;
            env.call_method(
                logger.as_obj(),
                level_str,
                "(Ljava/lang/String;)V",
                &[(&java_log_msg).into()],
            )?;
        } else {
            let logger = self.delivery_logger(env, logger_name)?;
            env.call_method(
                logger,
                level_str,
                "(Ljava/lang/String;)V",
                &[(&java_log_msg).into()],
            )?;
        }
        Ok(())
    }

    pub(crate) fn deliver_event(&self, fields: NormalizedEvent) {
        let mut env = match self.jvm.attach_current_thread_as_daemon() {
            Ok(env) => env,
            Err(e) => {
                tracing::debug!(cause = ?e, "failed to attach log drain thread to JVM");
                return;
            }
        };

        if let Err(e) = env.with_local_frame(16, |env| {
            self.ensure_thread_named(env);

            if should_check_core_debug_enabled(&fields.logger_name, fields.level)
                && !self.core_debug_enabled(env)?
            {
                return Ok(());
            }

            let (logger_name, log_msg) = delivery_fields(&fields);
            self.deliver(env, &fields, &logger_name, &log_msg)
        }) {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
            }
            let _ = env.exception_clear();
            tracing::debug!(cause = ?e, "JVM log delivery failed");
        }
    }
}

// Core-originated events leave logger_name empty; wrapper events carry their Java logger name.
fn should_check_core_debug_enabled(logger_name: &str, level: u32) -> bool {
    logger_name.is_empty() && level >= WIRE_LEVEL_DEBUG
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fields() -> NormalizedEvent {
        NormalizedEvent {
            level: WIRE_LEVEL_INFO,
            message: "hello".to_owned(),
            file: "foo.rs".to_owned(),
            line: 42,
            function: "bar".to_owned(),
            logger_name: String::new(),
        }
    }

    #[test]
    fn should_prefix_core_event_with_source_location() {
        let fields = sample_fields();
        let (logger_name, log_msg) = delivery_fields(&fields);
        assert_eq!(logger_name, CORE_LOGGER_NAME);
        assert_eq!(log_msg, "[foo.rs:42] hello");
    }

    #[test]
    fn should_deliver_wrapper_round_trip_verbatim() {
        let mut fields = sample_fields();
        fields.logger_name = "net.snowflake.client.Foo".to_owned();
        fields.message = "formatted message".to_owned();

        let (logger_name, log_msg) = delivery_fields(&fields);

        assert_eq!(logger_name, "net.snowflake.client.Foo");
        assert_eq!(log_msg, "formatted message");
    }

    #[test]
    fn should_gate_core_debug_and_trace_events() {
        assert!(should_check_core_debug_enabled("", WIRE_LEVEL_DEBUG));
        assert!(should_check_core_debug_enabled("", WIRE_LEVEL_DEBUG + 1));
    }

    #[test]
    fn should_not_gate_wrapper_or_info_events() {
        assert!(!should_check_core_debug_enabled(
            "net.snowflake.client.Foo",
            WIRE_LEVEL_DEBUG
        ));
        assert!(!should_check_core_debug_enabled("", WIRE_LEVEL_INFO));
    }
}
