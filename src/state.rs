// SPDX-License-Identifier: AGPL-3.0-only

//! What the applet knows and how it is shown, without any user interface code.

use std::time::{Duration, SystemTime};

use crate::config::Config;
use crate::nut::{Error, Vars};

/// Keep showing the last values this long after the first failed read.
const GRACE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Good,
    Warning,
    Critical,
    /// No connection. This is not the same as "server off".
    Unknown,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    vars: Vars,
    /// Last answer of the NUT server, with or without UPS data.
    last_answer: Option<SystemTime>,
    pub last_error: Option<Error>,
}

impl State {
    pub fn record(&mut self, result: Result<Vars, Error>, now: SystemTime) {
        match result {
            Ok(vars) => {
                self.vars = vars;
                self.last_answer = Some(now);
                self.last_error = None;
            }
            Err(error) => {
                if matches!(error, Error::NoData(_)) {
                    self.vars.clear();
                    self.last_answer = Some(now);
                }
                self.last_error = Some(error);
            }
        }
    }

    /// The machine that runs the NUT server answers.
    pub fn connected(&self, now: SystemTime) -> bool {
        match (&self.last_error, self.last_answer) {
            (Some(Error::Unreachable(_)), Some(at)) => age(at, now) < GRACE,
            (_, at) => at.is_some(),
        }
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.vars
            .get(name)?
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite())
    }

    fn has_status(&self, flag: &str) -> bool {
        self.vars
            .get("ups.status")
            .is_some_and(|s| s.split_whitespace().any(|f| f == flag))
    }

    pub fn severity(&self, config: &Config, now: SystemTime) -> Severity {
        if !self.connected(now) {
            return Severity::Unknown;
        }
        if self.vars.is_empty() {
            return Severity::Warning;
        }
        let near = |value: Option<f64>, limit: Option<f64>, margin: f64| matches!((value, limit), (Some(v), Some(l)) if v <= l + margin);
        if self.has_status("OB") || self.has_status("LB") {
            Severity::Critical
        } else if near(
            self.number("input.voltage"),
            self.number("input.transfer.low"),
            f64::from(config.voltage_margin),
        ) || near(
            self.number("battery.charge"),
            self.number("battery.charge.low"),
            f64::from(config.charge_margin),
        ) {
            Severity::Warning
        } else {
            Severity::Good
        }
    }

    /// Short text for the panel.
    pub fn label(&self, now: SystemTime) -> String {
        if !self.connected(now) {
            return "UPS ?".into();
        }
        if self.has_status("OB") {
            return match self.number("battery.charge") {
                Some(charge) => format!("BAT {charge:.0}%"),
                None => "BAT".into(),
            };
        }
        match self.number("input.voltage") {
            Some(voltage) => format!("{voltage:.0} V"),
            None => "UPS ?".into(),
        }
    }

    /// Name and value of each line in the popup.
    pub fn rows(&self, now: SystemTime) -> Vec<(&'static str, String)> {
        if !self.connected(now) {
            let mut rows = vec![("Server", "No connection".to_string())];
            if let Some(at) = self.last_answer {
                rows.push(("Last answer", format!("{} ago", duration(age(at, now)))));
            }
            return rows;
        }
        let mut rows = vec![("Server", "Running".to_string())];
        if self.vars.is_empty() {
            rows.push(("UPS", "No data".to_string()));
            return rows;
        }
        rows.push(("Power", self.power().to_string()));
        let mut add = |name, var, unit| {
            if let Some(value) = self.number(var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
        add("Mains voltage", "input.voltage", " V");
        add("Switches to battery at", "input.transfer.low", " V");
        add("Output voltage", "output.voltage", " V");
        add("Charge", "battery.charge", "%");
        add("Server shuts down at", "battery.charge.low", "%");
        add("Load", "ups.load", "%");
        if let Some(seconds) = self.number("battery.runtime").filter(|s| *s >= 0.0) {
            rows.push((
                "Runtime on battery",
                duration(Duration::from_secs(seconds as u64)),
            ));
        }
        rows
    }

    fn power(&self) -> &'static str {
        if self.has_status("OB") {
            "Battery"
        } else if self.has_status("BOOST") {
            "Mains, voltage raised by the UPS"
        } else if self.has_status("TRIM") {
            "Mains, voltage lowered by the UPS"
        } else if self.has_status("OL") {
            "Mains"
        } else {
            "Unknown"
        }
    }
}

/// Zero if the clock was set back.
fn age(at: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(at).unwrap_or_default()
}

fn duration(d: Duration) -> String {
    let minutes = d.as_secs() / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, 0) => format!("{} s", d.as_secs()),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(status: &str, voltage: &str, charge: &str) -> Vars {
        [
            ("ups.status", status),
            ("input.voltage", voltage),
            ("input.transfer.low", "167"),
            ("battery.charge", charge),
            ("battery.charge.low", "30"),
            ("battery.runtime", "1062"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    fn shown(status: &str, voltage: &str, charge: &str) -> (String, Severity) {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars(status, voltage, charge)), now);
        (state.label(now), state.severity(&Config::default(), now))
    }

    #[test]
    fn mains() {
        assert_eq!(
            shown("OL CHRG BOOST", "181.0", "48"),
            ("181 V".into(), Severity::Good)
        );
        assert_eq!(shown("OL", "178", "100").1, Severity::Good);
        assert_eq!(shown("OL", "177", "100").1, Severity::Warning);
        assert_eq!(shown("OL", "220", "40").1, Severity::Warning);
    }

    #[test]
    fn battery() {
        assert_eq!(
            shown("OB DISCHRG", "0", "80"),
            ("BAT 80%".into(), Severity::Critical)
        );
        assert_eq!(shown("OL LB", "220", "80").1, Severity::Critical);
    }

    #[test]
    fn missing_or_broken_numbers_do_not_warn() {
        assert_eq!(shown("OL", "n/a", "NaN"), ("UPS ?".into(), Severity::Good));
    }

    #[test]
    fn one_lost_answer_keeps_the_values_then_unknown() {
        let start = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), start);
        let soon = start + Duration::from_secs(5);
        state.record(Err(Error::Unreachable("x".into())), soon);
        assert_eq!(state.label(soon), "220 V");
        let later = start + Duration::from_secs(3 * 3600 + 120);
        assert_eq!(state.label(later), "UPS ?");
        assert_eq!(state.severity(&Config::default(), later), Severity::Unknown);
        assert_eq!(
            state.rows(later),
            [
                ("Server", "No connection".to_string()),
                ("Last answer", "3 h 2 min ago".to_string())
            ]
        );
    }

    #[test]
    fn never_connected_is_unknown_not_off() {
        let now = SystemTime::now();
        let mut state = State::default();
        assert_eq!(state.severity(&Config::default(), now), Severity::Unknown);
        state.record(Err(Error::Unreachable("x".into())), now);
        assert_eq!(state.rows(now), [("Server", "No connection".to_string())]);
    }

    #[test]
    fn server_runs_without_ups_data() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Err(Error::NoData("DATA-STALE".into())), now);
        assert_eq!(state.severity(&Config::default(), now), Severity::Warning);
        assert_eq!(state.rows(now)[0], ("Server", "Running".to_string()));
    }

    #[test]
    fn durations() {
        for (seconds, text) in [
            (5, "5 s"),
            (1062, "17 min"),
            (3600, "1 h 0 min"),
            (90_000, "1 d 1 h"),
        ] {
            assert_eq!(duration(Duration::from_secs(seconds)), text);
        }
    }
}
