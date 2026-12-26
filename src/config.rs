// SPDX-License-Identifier: AGPL-3.0-only

use std::time::Duration;

use cosmic::cosmic_config::{self, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};

pub const APP_ID: &str = "io.github.iumalabs.CosmicExtAppletUps";

/// Choices for the time between two reads, in seconds.
pub const REFRESH_CHOICES: [u16; 4] = [2, 5, 10, 30];

/// Stored in `~/.config/cosmic/io.github.iumalabs.CosmicExtAppletUps/v1/`, one file per field.
#[derive(Debug, Clone, CosmicConfigEntry, Eq, PartialEq)]
#[version = 1]
pub struct Config {
    /// Address of the NUT server. Empty: not set up yet.
    pub host: String,
    pub port: u16,
    /// Name of the UPS on the NUT server.
    pub ups: String,
    /// Warn when the input voltage is this close (volts) to the level
    /// at which the UPS switches to battery.
    pub voltage_margin: u16,
    /// Warn when the charge is this close (percent) to the shutdown level.
    pub charge_margin: u8,
    /// Address of the Worker "server-watch" with `/report` at the end. Empty: not used.
    pub watch_url: String,
    /// Seconds between two reads.
    pub refresh_seconds: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 3493,
            ups: "ups".into(),
            voltage_margin: 10,
            charge_margin: 10,
            watch_url: String::new(),
            refresh_seconds: 5,
        }
    }
}

impl Config {
    /// The file can be edited by hand: never read more than once a second.
    pub fn refresh(&self) -> Duration {
        Duration::from_secs(u64::from(self.refresh_seconds.max(1)))
    }

    /// Which server the saved timer belongs to.
    pub fn server(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn is_set_up(&self) -> bool {
        !self.host.is_empty()
    }

    pub fn save(&self) -> Result<(), cosmic_config::Error> {
        self.write_entry(&cosmic_config::Config::new(APP_ID, Self::VERSION)?)
    }

    pub fn save_refresh(&mut self, seconds: u16) -> Result<(), cosmic_config::Error> {
        let context = cosmic_config::Config::new(APP_ID, Self::VERSION)?;
        self.set_refresh_seconds(&context, seconds).map(|_| ())
    }

    pub fn load() -> Self {
        cosmic_config::Config::new(APP_ID, Self::VERSION)
            .map(|context| Self::get_entry(&context).unwrap_or_else(|(_, config)| config))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refresh_interval_is_stored_and_loaded() {
        let dir =
            std::env::temp_dir().join(format!("cosmic-ext-applet-ups-{}", std::process::id()));
        let context =
            cosmic_config::Config::with_custom_path(APP_ID, Config::VERSION, dir.clone()).unwrap();
        let mut config = Config::default();
        config.set_refresh_seconds(&context, 30).unwrap();
        let loaded = Config::get_entry(&context).unwrap_or_else(|(_, config)| config);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(loaded.refresh(), Duration::from_secs(30));
        assert_eq!(loaded.host, Config::default().host);
    }

    #[test]
    fn another_port_is_another_server() {
        let config = Config::default();
        let other = Config {
            port: config.port + 1,
            ..config.clone()
        };
        assert_ne!(config.server(), other.server());
    }

    #[test]
    fn zero_in_the_file_does_not_mean_nonstop_reading() {
        let config = Config {
            refresh_seconds: 0,
            ..Config::default()
        };
        assert_eq!(config.refresh(), Duration::from_secs(1));
    }

    #[test]
    fn the_default_is_one_of_the_choices() {
        assert!(REFRESH_CHOICES.contains(&Config::default().refresh_seconds));
    }
}
