// SPDX-License-Identifier: AGPL-3.0-only

//! The settings page of the popup: text while it is edited, checked when it is saved.

use std::net::Ipv6Addr;

use crate::config::Config;
use crate::nut;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Host,
    Port,
    Ups,
    VoltageMargin,
    ChargeMargin,
    WatchUrl,
    Token,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Form {
    pub host: String,
    pub port: String,
    pub ups: String,
    pub voltage_margin: String,
    pub charge_margin: String,
    pub watch_url: String,
    /// Empty: keep the saved one. The saved one is never shown.
    pub token: String,
    /// Why the form was not saved.
    pub problem: Option<String>,
}

impl Form {
    pub fn new(config: &Config) -> Self {
        Self {
            host: config.host.clone(),
            port: config.port.to_string(),
            ups: config.ups.clone(),
            voltage_margin: config.voltage_margin.to_string(),
            charge_margin: config.charge_margin.to_string(),
            watch_url: config.watch_url.clone(),
            token: String::new(),
            problem: None,
        }
    }

    pub fn edit(&mut self, field: Field, text: String) {
        self.problem = None;
        *match field {
            Field::Host => &mut self.host,
            Field::Port => &mut self.port,
            Field::Ups => &mut self.ups,
            Field::VoltageMargin => &mut self.voltage_margin,
            Field::ChargeMargin => &mut self.charge_margin,
            Field::WatchUrl => &mut self.watch_url,
            Field::Token => &mut self.token,
        } = text;
    }

    /// The new token, if one was entered.
    pub fn new_token(&self) -> Option<&str> {
        Some(self.token.trim()).filter(|t| !t.is_empty())
    }

    /// The settings of the form. Those that it does not show come from `config`.
    pub fn check(&self, config: &Config) -> Result<Config, &'static str> {
        let host = self.host.trim();
        if host.is_empty() {
            return Err("Enter the address of the NUT server.");
        }
        if host.contains(|c: char| c.is_whitespace() || c.is_control() || c == '/') {
            return Err("The address is a name or an IP address, for example 192.0.2.10.");
        }
        if host.matches(':').count() == 1 || host.contains("]:") {
            return Err("Enter the port in its own line.");
        }
        // The connection needs an IPv6 address without the brackets.
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        // A link-local address has the network interface after "%".
        let address = host.split_once('%').map_or(host, |(address, _)| address);
        if host.contains([':', '[', ']']) && address.parse::<Ipv6Addr>().is_err() {
            return Err("The address is not a valid IPv6 address.");
        }
        let port = self.port.trim().parse().ok().filter(|p| *p != 0);
        let ups = self.ups.trim();
        if !nut::valid_name(ups) {
            return Err("Enter the name of the UPS on the NUT server, without spaces.");
        }
        let watch_url = self.watch_url.trim();
        if !watch_url.is_empty() && !watch_url.starts_with("https://") {
            return Err("The address of server-watch must start with https://.");
        }
        if self
            .new_token()
            .is_some_and(|t| !t.chars().all(|c| c.is_ascii_graphic()))
        {
            return Err("The token has characters that are not possible.");
        }
        Ok(Config {
            host: host.into(),
            port: port.ok_or("The port is a number from 1 to 65535.")?,
            ups: ups.into(),
            voltage_margin: margin(&self.voltage_margin)
                .ok_or("The voltage margin is a number from 0 to 100.")?
                .into(),
            charge_margin: margin(&self.charge_margin)
                .ok_or("The charge margin is a number from 0 to 100.")?,
            watch_url: watch_url.into(),
            ..config.clone()
        })
    }
}

fn margin(text: &str) -> Option<u8> {
    text.trim().parse().ok().filter(|m| *m <= 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            host: "nut.example".into(),
            refresh_seconds: 30,
            ..Config::default()
        }
    }

    #[test]
    fn an_untouched_form_changes_nothing() {
        let form = Form::new(&config());
        assert_eq!(form.check(&config()), Ok(config()));
        assert_eq!(form.new_token(), None);
    }

    #[test]
    fn edited_values_are_trimmed_and_stored() {
        let mut form = Form::new(&config());
        for (field, text) in [
            (Field::Host, " 192.0.2.10 "),
            (Field::Port, "3494"),
            (Field::Ups, "rack"),
            (Field::VoltageMargin, "0"),
            (Field::ChargeMargin, "100"),
            (Field::WatchUrl, "https://watch.example/report\n"),
            (Field::Token, " secret\n"),
        ] {
            form.edit(field, text.into());
        }
        let expected = Config {
            host: "192.0.2.10".into(),
            port: 3494,
            ups: "rack".into(),
            voltage_margin: 0,
            charge_margin: 100,
            watch_url: "https://watch.example/report".into(),
            refresh_seconds: 30,
        };
        assert_eq!(form.check(&config()), Ok(expected));
        assert_eq!(form.new_token(), Some("secret"));
    }

    #[test]
    fn wrong_values_are_explained() {
        for (field, text, word) in [
            (Field::Host, " ", "address"),
            (Field::Host, "nut.example:3493", "port"),
            (Field::Host, "http://nut.example/", "192.0.2.10"),
            (Field::Host, "nut example", "address"),
            (Field::Host, "[2001:db8::10]:3493", "port"),
            (Field::Host, "2001:db8::10::1", "IPv6"),
            (Field::Host, "[2001:db8::10", "IPv6"),
            (Field::Host, "nut:example:1", "IPv6"),
            (Field::Port, "0", "port"),
            (Field::Port, "65536", "port"),
            (Field::Port, "", "port"),
            (Field::Ups, "", "UPS"),
            (Field::Ups, "my ups", "UPS"),
            (Field::VoltageMargin, "101", "voltage"),
            (Field::ChargeMargin, "-1", "charge"),
            (Field::WatchUrl, "http://watch.example/report", "https"),
            (Field::Token, "two words", "token"),
        ] {
            let mut form = Form::new(&config());
            form.edit(field, text.into());
            let problem = form.check(&config()).unwrap_err();
            assert!(problem.contains(word), "{field:?} {text}: {problem}");
        }
    }

    #[test]
    fn an_ipv6_address_is_stored_without_brackets() {
        for (text, host) in [
            ("2001:db8::10", "2001:db8::10"),
            ("[2001:db8::10]", "2001:db8::10"),
            ("fe80::1%eth0", "fe80::1%eth0"),
        ] {
            let mut form = Form::new(&config());
            form.edit(Field::Host, text.into());
            assert_eq!(form.check(&config()).unwrap().host, host);
        }
    }

    #[test]
    fn the_applet_starts_without_an_address() {
        assert!(!Config::default().is_set_up());
        assert!(
            Form::new(&Config::default())
                .check(&Config::default())
                .is_err()
        );
        assert!(config().is_set_up());
    }
}
