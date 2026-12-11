//! Error types shared by every module.

use thiserror::Error;

#[derive(Debug, Error)]
#[cfg_attr(not(feature = "ftdi"), allow(dead_code))]
pub enum Error {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("cannot read config file `{path}`: {source}")]
    ConfigIo {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot parse config file `{path}`: {source}")]
    ConfigParse {
        path: String,
        #[source]
        source: serde_yaml::Error,
    },

    #[error("network error: {0}")]
    Net(#[from] std::io::Error),

    #[error("no compatible FT4232H device found")]
    NoDevice,

    #[error("no FT4232H device matches `{0}`")]
    DeviceNotFound(String),

    #[error("DMX backend error: {0}")]
    Backend(String),

    #[cfg(all(feature = "rf", target_os = "linux"))]
    #[error("RF backend error: {0}")]
    Radio(String),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;
