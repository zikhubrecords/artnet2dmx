//! Configuration file parsing, defaults and validation.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};

/// Number of UART ports exposed by an FT4232H.
pub const MAX_OUTPUTS: usize = 4;

/// Art-Net port-addresses are 15 bit (net:7 / sub-net:4 / universe:4).
pub const MAX_PORT_ADDRESS: u16 = 0x7FFF;

pub const DEFAULT_REFRESH_HZ: u32 = 30;

/// 513 slots at 250 kbaud with 11 bits per slot leaves room for ~44 frames/s.
const MAX_ACHIEVABLE_HZ: u32 = 44;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeoutBehavior {
    /// Keep transmitting the last frame received.
    #[default]
    Hold,
    /// Transmit a frame with every slot at zero.
    Zero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub universe: u16,
    pub output_channel: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub bind: Option<String>,
    #[serde(default = "default_refresh_hz")]
    pub refresh_hz: u32,
    #[serde(default)]
    pub frame_timeout_ms: u64,
    #[serde(default)]
    pub timeout_behavior: TimeoutBehavior,
    pub mappings: Vec<Mapping>,
}

fn default_refresh_hz() -> u32 {
    DEFAULT_REFRESH_HZ
}

impl Default for Config {
    /// Used when no `--config` is given: universe 0 onto port A.
    fn default() -> Self {
        Self {
            bind: None,
            refresh_hz: DEFAULT_REFRESH_HZ,
            frame_timeout_ms: 0,
            timeout_behavior: TimeoutBehavior::Hold,
            mappings: vec![Mapping {
                universe: 0,
                output_channel: 0,
            }],
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::ConfigIo {
            path: path.display().to_string(),
            source,
        })?;
        let config: Config = serde_yaml::from_str(&text).map_err(|source| Error::ConfigParse {
            path: path.display().to_string(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.mappings.is_empty() {
            return Err(Error::Config("`mappings` must not be empty".into()));
        }
        if self.refresh_hz == 0 {
            return Err(Error::Config("`refresh_hz` must be greater than 0".into()));
        }

        let mut universes = HashSet::new();
        let mut channels = HashSet::new();
        for mapping in &self.mappings {
            if mapping.output_channel as usize >= MAX_OUTPUTS {
                return Err(Error::Config(format!(
                    "`output_channel` {} is out of range (expected 0..={})",
                    mapping.output_channel,
                    MAX_OUTPUTS - 1
                )));
            }
            if mapping.universe > MAX_PORT_ADDRESS {
                return Err(Error::Config(format!(
                    "`universe` {} is out of range (expected 0..={})",
                    mapping.universe, MAX_PORT_ADDRESS
                )));
            }
            if !universes.insert(mapping.universe) {
                return Err(Error::Config(format!(
                    "universe {} is mapped more than once",
                    mapping.universe
                )));
            }
            if !channels.insert(mapping.output_channel) {
                return Err(Error::Config(format!(
                    "output channel {} is mapped more than once",
                    mapping.output_channel
                )));
            }
        }

        if self.refresh_hz > MAX_ACHIEVABLE_HZ {
            log::warn!(
                "refresh_hz = {} exceeds the ~{} Hz ceiling of a full 512 slot DMX frame; \
                 the actual rate will be lower",
                self.refresh_hz,
                MAX_ACHIEVABLE_HZ
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(yaml: &str) -> Result<Config> {
        let config: Config = serde_yaml::from_str(yaml).map_err(|source| Error::ConfigParse {
            path: "<test>".into(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Running with no config file must still light a fixture on port A,
    /// otherwise the bridge is useless out of the box.
    #[test]
    fn default_config_maps_universe_zero_to_port_a() {
        let config = Config::default();
        config
            .validate()
            .expect("the built-in default must be valid");
        assert_eq!(config.mappings.len(), 1);
        assert_eq!(config.mappings[0].universe, 0);
        assert_eq!(config.mappings[0].output_channel, 0);
        assert_eq!(config.refresh_hz, DEFAULT_REFRESH_HZ);
    }

    #[test]
    fn full_config_is_parsed() {
        let config = parse(
            r#"
bind: "192.168.1.50"
refresh_hz: 30
frame_timeout_ms: 2000
timeout_behavior: "zero"
mappings:
  - universe: 0
    output_channel: 0
  - universe: 1
    output_channel: 1
"#,
        )
        .expect("valid config");

        assert_eq!(config.bind.as_deref(), Some("192.168.1.50"));
        assert_eq!(config.refresh_hz, 30);
        assert_eq!(config.frame_timeout_ms, 2000);
        assert_eq!(config.timeout_behavior, TimeoutBehavior::Zero);
        assert_eq!(config.mappings.len(), 2);
    }

    /// Omitted fields must fall back to the documented defaults rather than
    /// failing, so a minimal config stays minimal.
    #[test]
    fn omitted_fields_fall_back_to_documented_defaults() {
        let config = parse("mappings:\n  - universe: 7\n    output_channel: 2\n").expect("valid");
        assert_eq!(config.refresh_hz, DEFAULT_REFRESH_HZ);
        assert_eq!(config.frame_timeout_ms, 0, "0 disables the timeout");
        assert_eq!(config.timeout_behavior, TimeoutBehavior::Hold);
        assert!(config.bind.is_none());
    }

    /// Each of these would silently misbehave at runtime: a duplicate universe
    /// makes one output unreachable, a duplicate channel makes two universes
    /// fight over one port, and a bad channel points at hardware that is not
    /// there. All must be caught before a single frame is sent.
    #[test]
    fn invalid_configurations_are_rejected_at_startup() {
        let cases = [
            (
                "duplicate universe",
                "mappings:\n  - universe: 1\n    output_channel: 0\n  - universe: 1\n    output_channel: 1\n",
            ),
            (
                "duplicate output channel",
                "mappings:\n  - universe: 0\n    output_channel: 2\n  - universe: 1\n    output_channel: 2\n",
            ),
            (
                "output channel above the FT4232H port count",
                "mappings:\n  - universe: 0\n    output_channel: 4\n",
            ),
            (
                "universe beyond the 15 bit port-address space",
                "mappings:\n  - universe: 32768\n    output_channel: 0\n",
            ),
            (
                "refresh_hz of zero",
                "refresh_hz: 0\nmappings:\n  - universe: 0\n    output_channel: 0\n",
            ),
            ("empty mappings", "mappings: []\n"),
            ("missing mappings", "refresh_hz: 30\n"),
            (
                "unknown timeout_behavior",
                "timeout_behavior: \"blackout\"\nmappings:\n  - universe: 0\n    output_channel: 0\n",
            ),
            (
                "misspelled field",
                "refresh_hertz: 30\nmappings:\n  - universe: 0\n    output_channel: 0\n",
            ),
        ];

        for (name, yaml) in cases {
            assert!(parse(yaml).is_err(), "{} must be rejected", name);
        }
    }

    /// A rate above the DMX ceiling is a warning, not an error: the show still
    /// runs, just slower than asked.
    #[test]
    fn unreachable_refresh_rate_is_accepted_with_a_warning() {
        let config = parse("refresh_hz: 100\nmappings:\n  - universe: 0\n    output_channel: 0\n");
        assert!(config.is_ok());
    }
}
