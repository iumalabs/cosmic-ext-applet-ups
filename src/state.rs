// SPDX-License-Identifier: AGPL-3.0-only

//! What the applet knows and how it is shown, without any user interface code.

use std::time::{Duration, SystemTime};

use crate::config::Config;
use crate::nut::{Error, Vars};

/// Keep showing the last values at least this long after the last answer.
const MIN_GRACE: Duration = Duration::from_secs(20);

/// Name and value of each line in the popup.
pub type Rows = Vec<(&'static str, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Good,
    Warning,
    Critical,
    /// No connection. This is not the same as "server off".
    Unknown,
}

/// How long the server has been in its current state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timer {
    /// `None` until the first result.
    pub connected: Option<bool>,
    pub since: Option<SystemTime>,
    /// The change itself was seen. Otherwise the state may be older than `since`.
    pub exact: bool,
    pub last_read: Option<SystemTime>,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    vars: Vars,
    /// Last answer of the NUT server, with or without UPS data.
    pub last_answer: Option<SystemTime>,
    pub last_error: Option<Error>,
    /// Time between two reads.
    pub refresh: Duration,
    pub timer: Timer,
    /// Something was read since the start; before that, saved times prove nothing.
    started: bool,
}

impl State {
    pub fn restore(refresh: Duration, saved: Option<(Timer, Option<SystemTime>)>) -> Self {
        let (timer, last_answer) = saved.unwrap_or_default();
        Self {
            refresh,
            timer,
            last_answer,
            ..Self::default()
        }
    }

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
        self.started = true;
        self.update_timer(now);
    }

    fn update_timer(&mut self, now: SystemTime) {
        let connected = self.connected(now);
        // The laptop slept or the applet did not run: anything may have happened.
        let gap = self
            .timer
            .last_read
            .is_none_or(|at| age(at, now) > self.grace());
        let changed = self.timer.connected != Some(connected);
        if connected && (changed || gap) {
            self.timer.since = Some(now);
            self.timer.exact = !gap && self.timer.connected.is_some();
        } else if !connected && changed {
            self.timer.since = Some(self.last_answer.unwrap_or(now));
            self.timer.exact = self.last_answer.is_some();
        }
        self.timer.connected = Some(connected);
        self.timer.last_read = Some(now);
    }

    fn time_in_state(&self, now: SystemTime) -> Option<(&'static str, String)> {
        let time = duration(age(self.timer.since?, now));
        let text = if self.timer.exact {
            time
        } else {
            format!("over {time}")
        };
        Some(("In this state for", text))
    }

    /// Two reads in a row have to fail, also with a long interval.
    fn grace(&self) -> Duration {
        MIN_GRACE.max(self.refresh * 2 + Duration::from_secs(5))
    }

    /// The machine that runs the NUT server answers.
    pub fn connected(&self, now: SystemTime) -> bool {
        if !self.started {
            return false;
        }
        match (&self.last_error, self.last_answer) {
            (Some(Error::Unreachable(_)), Some(at)) => age(at, now) < self.grace(),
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

    pub fn server_severity(&self, now: SystemTime) -> Severity {
        if self.connected(now) {
            Severity::Good
        } else {
            Severity::Unknown
        }
    }

    pub fn ups_severity(&self, config: &Config, now: SystemTime) -> Severity {
        if !self.connected(now) || self.vars.is_empty() {
            return Severity::Unknown;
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

    /// Short text next to the UPS icon in the panel.
    pub fn ups_label(&self, now: SystemTime) -> String {
        if !self.connected(now) {
            return "?".into();
        }
        if self.has_status("OB") {
            return match self.number("battery.charge") {
                Some(charge) => format!("{charge:.0}%"),
                None => "battery".into(),
            };
        }
        match self.number("input.voltage") {
            Some(voltage) => format!("{voltage:.0} V"),
            None => "?".into(),
        }
    }

    pub fn server_rows(&self, now: SystemTime) -> Rows {
        if !self.started {
            return vec![("State", "Connecting".to_string())];
        }
        if self.connected(now) {
            let mut rows = vec![("State", "Running".to_string())];
            rows.extend(self.time_in_state(now));
            if let Some(charge) = self.number("battery.charge.low") {
                rows.push(("Shuts down at UPS charge", format!("{charge:.0}%")));
            }
            return rows;
        }
        let mut rows = vec![("State", "No connection".to_string())];
        rows.extend(self.time_in_state(now));
        rows
    }

    pub fn ups_rows(&self, now: SystemTime) -> Rows {
        if !self.connected(now) || self.vars.is_empty() {
            return vec![("State", "No data".to_string())];
        }
        let mut rows = vec![("Power source", self.power().to_string())];
        let mut add = |name, var, unit| {
            if let Some(value) = self.number(var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
        add("Mains voltage", "input.voltage", " V");
        add("Switches to battery below", "input.transfer.low", " V");
        add("Output voltage", "output.voltage", " V");
        add("Charge", "battery.charge", "%");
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
            "Mains, boosted"
        } else if self.has_status("TRIM") {
            "Mains, reduced"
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
        (
            state.ups_label(now),
            state.ups_severity(&Config::default(), now),
        )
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
            ("80%".into(), Severity::Critical)
        );
        assert_eq!(shown("OL LB", "220", "80").1, Severity::Critical);
    }

    #[test]
    fn missing_or_broken_numbers_do_not_warn() {
        assert_eq!(shown("OL", "n/a", "NaN"), ("?".into(), Severity::Good));
    }

    #[test]
    fn one_lost_answer_keeps_the_values_then_unknown() {
        let start = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), start);
        let soon = start + Duration::from_secs(5);
        state.record(Err(Error::Unreachable("x".into())), soon);
        assert_eq!(state.ups_label(soon), "220 V");
        let later = start + Duration::from_secs(3 * 3600 + 120);
        state.record(Err(Error::Unreachable("x".into())), later);
        assert_eq!(state.ups_label(later), "?");
        assert_eq!(
            state.ups_severity(&Config::default(), later),
            Severity::Unknown
        );
        assert_eq!(
            state.server_rows(later),
            [
                ("State", "No connection".to_string()),
                ("In this state for", "3 h 2 min".to_string())
            ]
        );
    }

    #[test]
    fn one_lost_answer_is_not_enough_with_a_long_interval() {
        let start = SystemTime::now();
        let mut state = State {
            refresh: Duration::from_secs(30),
            ..State::default()
        };
        state.record(Ok(vars("OL", "220", "100")), start);
        let first = start + Duration::from_secs(34);
        state.record(Err(Error::Unreachable("x".into())), first);
        assert!(state.connected(first));
        assert!(!state.connected(start + Duration::from_secs(66)));
    }

    #[test]
    fn never_connected_is_unknown_not_off() {
        let now = SystemTime::now();
        let mut state = State::default();
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Unknown
        );
        state.record(Err(Error::Unreachable("x".into())), now);
        assert_eq!(
            state.server_rows(now),
            [
                ("State", "No connection".to_string()),
                ("In this state for", "over 0 s".to_string())
            ]
        );
    }

    #[test]
    fn server_runs_without_ups_data() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Err(Error::NoData("DATA-STALE".into())), now);
        assert_eq!(state.server_severity(now), Severity::Good);
        assert_eq!(state.server_rows(now)[0], ("State", "Running".to_string()));
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Unknown
        );
        assert_eq!(state.ups_rows(now), [("State", "No data".to_string())]);
    }

    #[test]
    fn a_power_cut_does_not_change_the_server_state() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OB DISCHRG", "0", "80")), now);
        assert_eq!(state.server_severity(now), Severity::Good);
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Critical
        );
        assert_eq!(
            state.ups_rows(now)[0],
            ("Power source", "Battery".to_string())
        );
    }

    /// Read every 5 seconds from `from` to `to`.
    fn run(state: &mut State, start: SystemTime, from: u64, to: u64, up: bool) {
        for second in (from..=to).step_by(5) {
            let result = if up {
                Ok(vars("OL", "220", "100"))
            } else {
                Err(Error::Unreachable("x".into()))
            };
            state.record(result, start + Duration::from_secs(second));
        }
    }

    fn time(state: &State, start: SystemTime, second: u64) -> String {
        state
            .time_in_state(start + Duration::from_secs(second))
            .unwrap()
            .1
    }

    #[test]
    fn the_timer_follows_the_changes() {
        let start = SystemTime::now();
        let mut state = State::default();
        run(&mut state, start, 0, 600, true);
        assert_eq!(time(&state, start, 600), "over 10 min");
        // One lost answer changes nothing.
        run(&mut state, start, 605, 605, false);
        run(&mut state, start, 610, 900, true);
        assert_eq!(time(&state, start, 900), "over 15 min");
        // Off: counted from the last answer.
        run(&mut state, start, 905, 1200, false);
        assert_eq!(time(&state, start, 1200), "5 min");
        // On again: the change was seen.
        run(&mut state, start, 1205, 1325, true);
        assert_eq!(time(&state, start, 1325), "2 min");
    }

    #[test]
    fn after_sleep_the_running_time_starts_again() {
        let start = SystemTime::now();
        let mut state = State::default();
        run(&mut state, start, 0, 60, false);
        run(&mut state, start, 65, 600, true);
        run(&mut state, start, 9000, 9120, true);
        assert_eq!(time(&state, start, 9120), "over 2 min");
        // Off since before the laptop slept: still counted from the last answer.
        run(&mut state, start, 9125, 9200, false);
        run(&mut state, start, 16320, 16320, false);
        assert_eq!(time(&state, start, 16320), "2 h 0 min");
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
