use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3_async_runtimes::tokio::get_runtime;
use tokio::runtime::Runtime;

static OWNER_PID: AtomicU32 = AtomicU32::new(0);

pub(crate) const BUILD_FAILED: &str = "failed to build the tokio runtime";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ForkedProcess {
    owner_pid: u32,
    current_pid: u32,
}

impl fmt::Display for ForkedProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The Snowflake connector was first used in process {owner}, and this process \
             ({current}) was created from it by fork(). The connector cannot be used in a \
             forked process: fork() has to happen before the connector is used for the first \
             time, that is before any connect() or other connector call. Open connections \
             after the fork instead, for example in a gunicorn post_fork hook, or start the \
             child process with the \"spawn\" method.",
            owner = self.owner_pid,
            current = self.current_pid,
        )
    }
}

pub(crate) enum RuntimeUnavailable {
    Forked(ForkedProcess),
    BuildFailed,
}

impl RuntimeUnavailable {
    pub(crate) fn into_py_err(self, py: Python<'_>) -> PyErr {
        match self {
            Self::Forked(forked) => programming_error(py, forked.to_string()),
            Self::BuildFailed => PyRuntimeError::new_err(BUILD_FAILED),
        }
    }
}

fn claim_for(owner: &AtomicU32, pid: u32) -> Result<(), ForkedProcess> {
    match owner.compare_exchange(0, pid, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        Err(owner_pid) if owner_pid == pid => Ok(()),
        Err(owner_pid) => Err(ForkedProcess {
            owner_pid,
            current_pid: pid,
        }),
    }
}

fn programming_error(py: Python<'_>, message: String) -> PyErr {
    py.import("snowflake.connector.errors")
        .and_then(|errors| errors.getattr("ProgrammingError"))
        .and_then(|class| class.call1((message.as_str(),)))
        .map(PyErr::from_value)
        .unwrap_or_else(|_| PyRuntimeError::new_err(message))
}

pub(crate) fn runtime() -> Result<&'static Runtime, RuntimeUnavailable> {
    claim_for(&OWNER_PID, std::process::id()).map_err(RuntimeUnavailable::Forked)?;
    std::panic::catch_unwind(get_runtime).map_err(|_| RuntimeUnavailable::BuildFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_claim_records_the_pid() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(owner.load(Ordering::Acquire), 100);
    }

    #[test]
    fn same_process_claims_again() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(claim_for(&owner, 100), Ok(()));
    }

    #[test]
    fn another_process_is_rejected_and_the_owner_is_kept() {
        let owner = AtomicU32::new(0);
        assert_eq!(claim_for(&owner, 100), Ok(()));
        assert_eq!(
            claim_for(&owner, 200),
            Err(ForkedProcess {
                owner_pid: 100,
                current_pid: 200,
            })
        );
        assert_eq!(owner.load(Ordering::Acquire), 100);
    }

    #[test]
    fn message_names_both_processes_and_when_to_fork() {
        let message = ForkedProcess {
            owner_pid: 100,
            current_pid: 200,
        }
        .to_string();
        assert!(message.contains("process 100"), "{message}");
        assert!(message.contains("(200)"), "{message}");
        assert!(message.contains("before the connector is used for the first time"));
    }
}
