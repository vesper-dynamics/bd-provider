//! Typed transport and configuration failures. Provider response text never
//! appears in a message.
use crate::OutputLimit;
use std::{fmt, io};

/// Result of a provider operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a profile was refused or a request did not complete.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A profile, endpoint or edit that fails validation. Nothing changed.
    #[error("{0}")]
    Config(String),
    /// An external endpoint without the permission given when the profile was created.
    #[error("external provider is not permitted by this profile")]
    ExternalLocked,
    /// The endpoint does not match the entry point's local or external scope.
    #[error("{0}")]
    Destination(&'static str),
    /// A body with more than explicit text was stopped before external egress.
    #[error("{0}")]
    EgressBlocked(&'static str),
    /// The configured key variable is absent from the environment.
    #[error("missing launch environment variable {name}")]
    MissingKey {
        /// Variable name, never its value.
        name: String,
        /// Why it could not be read.
        source: std::env::VarError,
    },
    /// The local server did not accept a connection.
    #[error("local provider unavailable")]
    Unavailable(#[source] io::Error),
    /// The server answered with a status other than 200.
    #[error("{}", status_message(*.status, *.problem))]
    Status {
        /// HTTP status code.
        status: u16,
        /// Cause recognized in a local response. Always absent for HTTPS.
        problem: Option<StatusProblem>,
    },
    /// The model reached its output allowance.
    #[error(transparent)]
    OutputLimit(#[from] OutputLimit),
    /// The endpoint's deadline or the shorter connection limit passed.
    #[error("deadline has elapsed")]
    Deadline,
    /// The response violates the supported HTTP or streaming subset.
    #[error("{0}")]
    Protocol(String),
    /// Reading, writing or publishing failed.
    #[error("{message}")]
    File {
        /// What could not be done.
        message: &'static str,
        /// Operating system cause.
        source: io::Error,
    },
    /// The connection failed after it was established.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// An external exchange failed for the contained reason.
    #[error("HTTPS request failed")]
    External(#[source] Box<Error>),
}

/// Recognized cause of a rejected local request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StatusProblem {
    /// The server does not have the named model.
    ModelNotFound,
    /// The path does not exist for another reason.
    NotFound,
    /// The server does not support the requested reasoning effort.
    ReasoningEffort,
    /// The server rejected another request parameter, such as tools.
    Parameters,
    /// The server is overloaded or not ready.
    Busy,
}

impl fmt::Display for StatusProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ModelNotFound => "model not found",
            Self::NotFound => "endpoint or model not found",
            Self::ReasoningEffort => "provider rejected reasoning_effort",
            Self::Parameters => "provider rejected request parameters",
            Self::Busy => "provider busy or unavailable · try again later",
        })
    }
}

fn status_message(status: u16, problem: Option<StatusProblem>) -> String {
    match problem {
        Some(problem) => format!("provider HTTP status {status} · {problem}"),
        None => format!("provider HTTP status {status}"),
    }
}

impl Error {
    pub(crate) fn config(message: impl Into<String>) -> Self {
        Self::Config(message.into())
    }

    pub(crate) fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }

    /// The underlying failure, looking through [`Error::External`].
    pub fn cause(&self) -> &Self {
        match self {
            Self::External(inner) => inner.cause(),
            other => other,
        }
    }
}

/// Return a typed failure built by the named constructor unless the condition holds.
macro_rules! require {
    ($kind:ident, $condition:expr, $($message:tt)+) => {
        if !$condition {
            return Err($crate::Error::$kind(format!($($message)+)));
        }
    };
}
pub(crate) use require;
