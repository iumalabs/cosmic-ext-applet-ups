// SPDX-License-Identifier: AGPL-3.0-only

use cosmic::cosmic_config::{self, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};

pub const APP_ID: &str = "io.github.iumalabs.CosmicExtAppletUps";

/// Stored in `~/.config/cosmic/io.github.iumalabs.CosmicExtAppletUps/v1/`, one file per field.
#[derive(Debug, Clone, CosmicConfigEntry, Eq, PartialEq)]
#[version = 1]
pub struct Config {
    /// Address of the NUT server.
    pub host: String,
    pub port: u16,
    /// Name of the UPS on the NUT server.
    pub ups: String,
    /// Warn when the input voltage is this close (volts) to the level
    /// at which the UPS switches to battery.
    pub voltage_margin: u16,
    /// Warn when the charge is this close (percent) to the shutdown level.
    pub charge_margin: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "192.0.2.10".into(),
            port: 3493,
            ups: "ups".into(),
            voltage_margin: 10,
            charge_margin: 10,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        cosmic_config::Config::new(APP_ID, Self::VERSION)
            .map(|context| Self::get_entry(&context).unwrap_or_else(|(_, config)| config))
            .unwrap_or_default()
    }
}
