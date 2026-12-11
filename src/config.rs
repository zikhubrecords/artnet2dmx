//! Configuration file parsing, defaults and validation.

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};

/// Number of UART ports exposed by an FT4232H.
pub const MAX_OUTPUTS: usize = 4;
pub const MAX_RF_OUTPUTS: usize = 4;

/// Art-Net port-addresses are 15 bit (net:7 / sub-net:4 / universe:4).
pub const MAX_PORT_ADDRESS: u16 = 0x7FFF;

pub const DEFAULT_REFRESH_HZ: u32 = 30;

pub const DEFAULT_STATS_INTERVAL_SECS: u64 = 5;

/// Host mask for a /24, the common case. OR-ing it with a local address gives
/// that network's directed broadcast: 192.168.1.50 | 0.0.0.255 = 192.168.1.255.
pub const DEFAULT_MASK: Ipv4Addr = Ipv4Addr::new(0, 0, 0, 255);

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
#[serde(default, deny_unknown_fields)]
pub struct RfConfig {
    pub enabled: bool,
    pub mappings: Vec<Mapping>,
    pub timeout_ms: u64,
}

impl Default for RfConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mappings: Vec::new(),
            timeout_ms: 2500,
        }
    }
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
    /// Address advertised in ArtPollReply. Defaults to the detected local one.
    #[serde(default)]
    pub advertise: Option<Ipv4Addr>,
    /// Host mask used to derive the directed broadcast ArtPollReply is sent to.
    #[serde(default = "default_mask")]
    pub mask: Ipv4Addr,
    #[serde(default = "default_stats_interval")]
    pub stats_interval_sec: u64,
    #[serde(default)]
    pub mappings: Vec<Mapping>,
    #[serde(default)]
    pub rf: RfConfig,
}

fn default_refresh_hz() -> u32 {
    DEFAULT_REFRESH_HZ
}

fn default_mask() -> Ipv4Addr {
    DEFAULT_MASK
}

fn default_stats_interval() -> u64 {
    DEFAULT_STATS_INTERVAL_SECS
}

impl Default for Config {
    /// Used when no `--config` is given: universe 0 onto port A.
    fn default() -> Self {
        Self {
            bind: None,
            refresh_hz: DEFAULT_REFRESH_HZ,
            frame_timeout_ms: 0,
            timeout_behavior: TimeoutBehavior::Hold,
            advertise: None,
            mask: DEFAULT_MASK,
            stats_interval_sec: DEFAULT_STATS_INTERVAL_SECS,
            mappings: vec![Mapping {
                universe: 0,
                output_channel: 0,
            }],
            rf: RfConfig::default(),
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
        if self.mappings.is_empty() && !self.rf.enabled {
            return Err(Error::Config("`mappings` must not be empty".into()));
        }
        if self.refresh_hz == 0 {
            return Err(Error::Config("`refresh_hz` must be greater than 0".into()));
        }
        if self.stats_interval_sec == 0 {
            return Err(Error::Config(
                "`stats_interval_sec` must be greater than 0".into(),
            ));
        }
        validate_host_mask(self.mask)?;
        if self.rf.enabled && self.rf.mappings.is_empty() {
            return Err(Error::Config("`rf.mappings` must not be empty".into()));
        }
        if self.rf.enabled && self.rf.timeout_ms == 0 {
            return Err(Error::Config(
                "`rf.timeout_ms` must be greater than 0".into(),
            ));
        }
        validate_mappings(&self.mappings, "mappings", MAX_OUTPUTS, true)?;
        validate_mappings(&self.rf.mappings, "rf.mappings", MAX_RF_OUTPUTS, false)?;

        if !self.mappings.is_empty() && self.refresh_hz > MAX_ACHIEVABLE_HZ {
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

fn validate_mappings(
    mappings: &[Mapping],
    field: &str,
    max_outputs: usize,
    unique_universes: bool,
) -> Result<()> {
    let mut universes = HashSet::new();
    let mut channels = HashSet::new();
    for mapping in mappings {
        if usize::from(mapping.output_channel) >= max_outputs {
            return Err(Error::Config(format!(
                "`{field}`: output_channel {} is out of range (expected 0..={})",
                mapping.output_channel,
                max_outputs - 1
            )));
        }
        if mapping.universe > MAX_PORT_ADDRESS {
            return Err(Error::Config(format!(
                "`{field}`: universe {} is out of range (expected 0..={MAX_PORT_ADDRESS})",
                mapping.universe
            )));
        }
        if unique_universes && !universes.insert(mapping.universe) {
            return Err(Error::Config(format!(
                "`{field}`: universe {} is mapped more than once",
                mapping.universe
            )));
        }
        if !channels.insert(mapping.output_channel) {
            return Err(Error::Config(format!(
                "`{field}`: output channel {} is mapped more than once",
                mapping.output_channel
            )));
        }
    }
    Ok(())
}

/// Rejects anything that is not a contiguous host mask.
///
/// `mask` is the inverse of a subnet mask: a /24 is `0.0.0.255`, not
/// `255.255.255.0`. Entering the latter looks reasonable and silently yields a
/// nonsense address (192.168.1.50 | 255.255.255.0 = 255.255.255.50), so the
/// mistake is caught here instead of at the first ArtPollReply.
pub fn validate_host_mask(mask: Ipv4Addr) -> Result<()> {
    let bits = u32::from(mask);
    // A contiguous run of low bits is exactly one less than a power of two.
    if bits.checked_add(1).is_some_and(|n| n.is_power_of_two()) {
        return Ok(());
    }
    let inverted = Ipv4Addr::from(!bits);
    let hint = if u32::from(inverted).wrapping_add(1).is_power_of_two() {
        format!(
            " Did you mean `{}`, the host mask for that subnet?",
            inverted
        )
    } else {
        String::new()
    };
    Err(Error::Config(format!(
        "`mask` must be a host mask such as 0.0.0.255, not a subnet mask; got {}.{}",
        mask, hint
    )))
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

    #[test]
    fn rf_only_accepts_four_outputs_and_can_repeat_a_universe() {
        let config = parse(
            r#"
rf:
  enabled: true
  mappings:
    - {universe: 20, output_channel: 0}
    - {universe: 20, output_channel: 1}
    - {universe: 256, output_channel: 2}
    - {universe: 32767, output_channel: 3}
"#,
        )
        .unwrap();
        assert!(config.mappings.is_empty());
        assert_eq!(config.rf.mappings.len(), MAX_RF_OUTPUTS);
        assert_eq!(config.rf.timeout_ms, 2500);
    }

    #[test]
    fn rf_rejects_empty_mappings_duplicate_channels_and_out_of_range_values() {
        for yaml in [
            "rf: {enabled: true}",
            "rf: {enabled: true, mappings: [{universe: 0, output_channel: 4}]}",
            "rf: {enabled: true, mappings: [{universe: 32768, output_channel: 0}]}",
            "rf: {enabled: true, mappings: [{universe: 0, output_channel: 1}, {universe: 1, output_channel: 1}]}",
            "rf: {enabled: true, timeout_ms: 0, mappings: [{universe: 0, output_channel: 0}]}",
        ] {
            assert!(parse(yaml).unwrap_err().to_string().contains("rf."));
        }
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

    /// A v0.1.0 config predates advertise, mask and stats_interval_sec. It must
    /// keep working untouched when the binary is upgraded in the field.
    #[test]
    fn a_v1_config_still_parses_with_the_new_defaults() {
        let config = parse(
            r#"
bind: "192.168.1.255"
refresh_hz: 30
frame_timeout_ms: 2000
timeout_behavior: "hold"
mappings:
  - universe: 0
    output_channel: 0
"#,
        )
        .expect("a v0.1.0 config must still be valid");

        assert!(config.advertise.is_none());
        assert_eq!(config.mask, DEFAULT_MASK);
        assert_eq!(config.stats_interval_sec, DEFAULT_STATS_INTERVAL_SECS);
    }

    #[test]
    fn new_v2_fields_are_parsed() {
        let config = parse(
            r#"
advertise: "192.168.1.50"
mask: "0.0.0.255"
stats_interval_sec: 30
mappings:
  - universe: 0
    output_channel: 0
"#,
        )
        .expect("valid config");

        assert_eq!(config.advertise, Some(Ipv4Addr::new(192, 168, 1, 50)));
        assert_eq!(config.mask, Ipv4Addr::new(0, 0, 0, 255));
        assert_eq!(config.stats_interval_sec, 30);
    }

    /// `mask` is the inverse of a subnet mask. Writing the subnet mask instead
    /// looks reasonable and yields a nonsense broadcast address, so it has to
    /// be refused loudly with the value the operator actually meant.
    #[test]
    fn a_subnet_mask_in_place_of_a_host_mask_is_refused_with_a_hint() {
        let error =
            parse("mask: \"255.255.255.0\"\nmappings:\n  - universe: 0\n    output_channel: 0\n")
                .expect_err("a subnet mask must be rejected");

        let message = error.to_string();
        assert!(message.contains("host mask"), "got: {}", message);
        assert!(
            message.contains("0.0.0.255"),
            "the hint must name the correct value; got: {}",
            message
        );
    }

    #[test]
    fn non_contiguous_masks_and_a_zero_stats_interval_are_refused() {
        for yaml in [
            "mask: \"0.0.255.0\"\nmappings:\n  - universe: 0\n    output_channel: 0\n",
            "stats_interval_sec: 0\nmappings:\n  - universe: 0\n    output_channel: 0\n",
        ] {
            assert!(parse(yaml).is_err(), "must be rejected: {}", yaml);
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
