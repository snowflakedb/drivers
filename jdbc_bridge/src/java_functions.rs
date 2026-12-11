use jni::JavaVM;
use jni::objects::{GlobalRef, JClass, JObject, JValue};

pub(crate) struct JavaFunctions {
    jvm: JavaVM,
    transport_class: GlobalRef,
}

impl JavaFunctions {
    pub(crate) fn from_jvm(jvm: *mut jni::sys::JavaVM) -> jni::errors::Result<Self> {
        // SAFETY: `jvm` is the valid `JavaVM` pointer supplied by the JVM to `JNI_OnLoad`.
        let vm = unsafe { JavaVM::from_raw(jvm)? };
        let mut env = vm.get_env()?;
        let local_class =
            env.find_class("net/snowflake/client/internal/unicore/JNICoreTransport")?;
        let transport_class = env.new_global_ref(local_class)?;
        Ok(Self {
            jvm: vm,
            transport_class,
        })
    }

    pub(crate) fn complete_async_message(&self, future: GlobalRef, code: i32, bytes: &[u8]) {
        let mut env = match self.jvm.attach_current_thread_as_daemon() {
            Ok(env) => env,
            Err(e) => {
                tracing::error!(cause = ?e, "failed to attach thread to JVM");
                return;
            }
        };
        let result = env.with_local_frame(8, |env| {
            let response_array = env.byte_array_from_slice(bytes)?;
            let class: &JClass = self.transport_class.as_obj().into();
            env.call_static_method(
                class,
                "onComplete",
                "(Ljava/util/concurrent/CompletableFuture;I[B)V",
                &[
                    JValue::Object(future.as_obj()),
                    JValue::Int(code),
                    JValue::Object(&JObject::from(response_array)),
                ],
            )?;
            Ok::<(), jni::errors::Error>(())
        });
        if let Err(e) = result {
            tracing::error!(cause = ?e, "failed to deliver async RPC completion to Java");
            let _ = env.exception_clear();
            let fallback = env.with_local_frame(4, |env| {
                let class: &JClass = self.transport_class.as_obj().into();
                let null_bytes = JObject::null();
                env.call_static_method(
                    class,
                    "onComplete",
                    "(Ljava/util/concurrent/CompletableFuture;I[B)V",
                    &[
                        JValue::Object(future.as_obj()),
                        JValue::Int(2),
                        JValue::Object(&null_bytes),
                    ],
                )?;
                Ok::<(), jni::errors::Error>(())
            });
            if let Err(fallback_err) = fallback {
                tracing::error!(
                    cause = ?fallback_err,
                    "failed to deliver fallback async RPC error to Java"
                );
                let _ = env.exception_clear();
            }
        }
    }
}

pub(crate) struct CompletionGuard<F: FnOnce(i32, Vec<u8>)> {
    on_complete: Option<F>,
}

impl<F: FnOnce(i32, Vec<u8>)> CompletionGuard<F> {
    pub(crate) fn new(on_complete: F) -> Self {
        Self {
            on_complete: Some(on_complete),
        }
    }

    pub(crate) fn complete(mut self, code: i32, bytes: Vec<u8>) {
        if let Some(on_complete) = self.on_complete.take() {
            on_complete(code, bytes);
        }
    }
}

impl<F: FnOnce(i32, Vec<u8>)> Drop for CompletionGuard<F> {
    fn drop(&mut self) {
        if let Some(on_complete) = self.on_complete.take() {
            tracing::error!("async RPC task panicked");
            on_complete(2, b"async RPC task panicked".to_vec());
        }
    }
}
