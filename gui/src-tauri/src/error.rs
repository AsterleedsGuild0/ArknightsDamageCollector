//! Command errors. The frontend shows each one in the user's language by its `kind`; `detail` is
//! the system's own description of the cause and is shown as is.
use serde::Serialize;
use std::{io, path::Path};

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Error {
    ConfigDir {
        detail: String,
    },
    ReadSettings {
        path: String,
        detail: String,
    },
    WriteSettings {
        path: String,
        detail: String,
    },
    RelativeCaptureDir,
    RelativeCollectorPath,
    OperatorsUrl,
    AlreadyRunning,
    OverlayMissing {
        path: String,
    },
    CollectorMissing {
        path: String,
    },
    #[cfg(all(unix, not(target_os = "macos")))]
    GameNotRunning,
    #[cfg(all(unix, not(target_os = "macos")))]
    MultipleGames,
    /// The game process lacks an environment variable needed to join its Wine session.
    #[cfg(all(unix, not(target_os = "macos")))]
    GameEnvironment {
        variable: &'static str,
    },
    StartOverlay {
        detail: String,
    },
    StopOverlay {
        detail: String,
    },
    #[cfg(not(target_os = "macos"))]
    StopFailed {
        detail: String,
    },
    #[cfg(not(target_os = "macos"))]
    StopForced,
    StopTimedOut,
    OverlayStatus {
        detail: String,
    },
    OverlayLanguage {
        detail: String,
    },
    OverlayChanged,
    OverlayConfig {
        detail: String,
    },
    OverlayEdit {
        detail: String,
    },
    Clipboard {
        detail: String,
    },
    LiveStopped,
    LiveAction {
        detail: String,
    },
    DataDir {
        detail: String,
    },
    ReadOperators {
        path: String,
        detail: String,
    },
    WriteOperators {
        path: String,
        detail: String,
    },
    /// A download that is not an operator name table, such as an error page.
    InvalidOperators {
        detail: String,
    },
    NoOperators,
    /// A table over `operators::MAX_BYTES`.
    OperatorsTooLarge,
}

impl Error {
    pub fn read_settings(path: &Path, error: io::Error) -> Self {
        Self::ReadSettings {
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }

    pub fn write_settings(path: &Path, error: io::Error) -> Self {
        Self::WriteSettings {
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }

    pub fn read_operators(path: &Path, error: io::Error) -> Self {
        Self::ReadOperators {
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }

    pub fn write_operators(path: &Path, error: io::Error) -> Self {
        Self::WriteOperators {
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }

    pub fn start(error: io::Error) -> Self {
        Self::StartOverlay {
            detail: error.to_string(),
        }
    }

    pub fn stop(error: io::Error) -> Self {
        Self::StopOverlay {
            detail: error.to_string(),
        }
    }
}
