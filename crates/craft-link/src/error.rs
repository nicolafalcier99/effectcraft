//! What can go wrong on a link.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// Reading or writing a file or the helper's pipes failed.
    Io(String),
    /// The other side sent something that is not this protocol (or another version of it).
    Protocol(String),
    /// The other application answered with an error (a missing composition, a render failure).
    Remote(String),
    /// The other application, the project file or the link file was not found.
    NotFound(String),
    /// The helper did not answer in time.
    Timeout,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(m) => write!(f, "Craft Link: {m}"),
            Self::Protocol(m) => write!(f, "Craft Link: unexpected answer: {m}"),
            Self::Remote(m) => write!(f, "{m}"),
            Self::NotFound(m) => write!(f, "Craft Link: {m}"),
            Self::Timeout => write!(f, "Craft Link: the other application did not answer in time"),
        }
    }
}

impl std::error::Error for LinkError {}

impl From<std::io::Error> for LinkError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<serde_json::Error> for LinkError {
    fn from(e: serde_json::Error) -> Self {
        Self::Protocol(e.to_string())
    }
}
