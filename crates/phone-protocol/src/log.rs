use serde::{Deserialize, Serialize};

/// The most a line's text may hold, in bytes.
pub const LOG_TEXT: usize = 2000;
/// The most lines one `Request::Log` may hold.
pub const LOG_LINES: usize = 500;

/// One thing that happened on the phone. It names ids, sizes, times and states, never what a
/// chat says, a command, a key or a token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    /// The start of the app it was written in. With `seq` it tells a line from every other, so
    /// one that is sent again is kept once.
    pub run: String,
    /// Counts up within a run.
    pub seq: u64,
    pub at_ms: i64,
    #[serde(default)]
    pub level: LogLevel,
    /// The part of the app, such as `chat` or `link`.
    pub part: String,
    /// The app's version and build.
    #[serde(default)]
    pub version: String,
    pub text: String,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    #[default]
    Info,
    Warn,
    /// Also a level this side does not know.
    #[serde(other)]
    Error,
}
