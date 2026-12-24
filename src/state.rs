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
    /// Last read, but after a gap only from the next answer on: until then, a change can have
    /// happened unseen.
    pub last_read: Option<SystemTime>,
}

impl Timer {
    /// The saved timer is out of date.
    pub fn changed(&self, before: &Self) -> bool {
        (self.connected, self.since, self.exact) != (before.connected, before.since, before.exact)
    }
}

#[derive(Debug, Clone, Default)]
pub struct State {
    vars: Vars,
    /// Last answer of the NUT server, with or without UPS data.
    pub last_answer: Option<SystemTime>,
    pub last_error: Option<Error>,
    /// Unanswered reads since the last answer.
    failures: u32,
    /// Time between two reads.
    refresh: Duration,
    /// The longest interval since the last read, if the interval was changed.
    longest_refresh: Duration,
    pub timer: Timer,
    /// Something was read since the start; before that, saved times prove nothing.
    started: bool,
}

impl State {
    pub fn restore(refresh: Duration, saved: Option<(Timer, Option<SystemTime>)>) -> Self {
        let (timer, last_answer) = saved.unwrap_or_default();
        Self {
            refresh,
            longest_refresh: refresh,
            timer,
            last_answer,
            ..Self::default()
        }
    }

    pub fn set_refresh(&mut self, refresh: Duration) {
        self.longest_refresh = self.longest_refresh.max(refresh);
        self.refresh = refresh;
    }

    pub fn record(&mut self, result: Result<Vars, Error>, now: SystemTime) {
        match result {
            Ok(vars) => {
                self.vars = vars;
                self.answered(now);
                self.last_error = None;
            }
            Err(error) => {
                if matches!(error, Error::NoData(_)) {
                    self.vars.clear();
                    self.answered(now);
                } else {
                    self.failures = self.failures.saturating_add(1);
                }
                self.last_error = Some(error);
            }
        }
        self.started = true;
        self.update_timer(now);
        self.longest_refresh = self.refresh;
    }

    fn answered(&mut self, now: SystemTime) {
        self.last_answer = Some(now);
        self.failures = 0;
    }

    fn update_timer(&mut self, now: SystemTime) {
        let connected = self.still_connected(now);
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
        if !gap || self.failures == 0 {
            self.timer.last_read = Some(now);
        }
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

    /// A longer time without an answer is more than one lost read.
    fn grace(&self) -> Duration {
        MIN_GRACE.max(self.longest_refresh * 2 + Duration::from_secs(5))
    }

    /// Two reads in a row have to fail, and the last answer has to be old enough.
    fn still_connected(&self, now: SystemTime) -> bool {
        let Some(at) = self.last_answer else {
            return false;
        };
        let silence = age(at, now);
        self.failures == 0 || silence < MIN_GRACE || (self.failures == 1 && silence < self.grace())
    }

    /// The machine that runs the NUT server answers. Changes only with a read, together with the
    /// timer.
    pub fn connected(&self) -> bool {
        self.started && self.timer.connected == Some(true)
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

    pub fn server_severity(&self) -> Severity {
        if self.connected() {
            Severity::Good
        } else {
            Severity::Unknown
        }
    }

    pub fn ups_severity(&self, config: &Config) -> Severity {
        if !self.connected() || self.vars.is_empty() {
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
    pub fn ups_label(&self) -> String {
        if !self.connected() {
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
        if self.connected() {
            let mut rows = vec![("State", "Running".to_string())];
            rows.extend(self.time_in_state(now));
            if let Some(source) = self.power_source() {
                rows.push(("Powered by", source.to_string()));
            }
            if let Some(charge) = self.number("battery.charge.low") {
                rows.push(("Shuts down at UPS charge", format!("{charge:.0}%")));
            }
            return rows;
        }
        let mut rows = vec![("State", "No connection".to_string())];
        rows.extend(self.time_in_state(now));
        rows
    }

    pub fn ups_rows(&self) -> Rows {
        if !self.connected() || self.vars.is_empty() {
            return vec![("UPS data", "None".to_string())];
        }
        let mut rows = Rows::new();
        let mut add = |name, var, unit| {
            if let Some(value) = self.number(var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
        add("Mains voltage", "input.voltage", " V");
        add("Switches to battery below", "input.transfer.low", " V");
        add("Output voltage", "output.voltage", " V");
        if let Some(correction) = self.correction() {
            rows.push(("Voltage correction", correction));
        }
        let mut add = |name, var, unit| {
            if let Some(value) = self.number(var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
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

    /// `None` if the UPS does not say it.
    fn power_source(&self) -> Option<&'static str> {
        if self.has_status("OB") {
            Some("UPS battery")
        } else if self.has_status("OL") {
            Some("Mains")
        } else {
            None
        }
    }

    /// What the UPS does with the mains voltage before it reaches the server.
    /// `None` if the UPS does not say it.
    fn correction(&self) -> Option<String> {
        let action = match self.power_source()? {
            "Mains" if self.has_status("BOOST") => "Raising",
            "Mains" if self.has_status("TRIM") => "Lowering",
            "Mains" => return Some("None".into()),
            _ => return Some("None, on battery".into()),
        };
        Some(
            match (self.number("input.voltage"), self.number("output.voltage")) {
                (Some(input), Some(output)) => format!("{action} {input:.0} V to {output:.0} V"),
                _ => action.into(),
            },
        )
    }
}

/// Explanation of a line in the popup, shown under the pointer.
pub fn help(name: &str) -> &'static str {
    match name {
        "State" => {
            "Whether the server answers. \"No connection\" means that it is off or that this computer cannot reach it."
        }
        "In this state for" => {
            "Time since the last change. \"over\" means at least this long: the applet did not see the change, for example because this computer slept."
        }
        "Powered by" => {
            "Where the power of the server comes from now: the mains, or the battery of the UPS during a power cut."
        }
        "Shuts down at UPS charge" => {
            "During a power cut the server shuts itself down when the battery of the UPS falls to this charge. It can happen earlier if the battery would not last long enough."
        }
        "UPS data" => {
            "The applet has no values from the UPS: the server does not answer, or it has lost the connection to the UPS."
        }
        "Mains voltage" => "Voltage that comes from the wall socket into the UPS.",
        "Switches to battery below" => {
            "When the mains voltage falls below this level, the UPS uses its battery."
        }
        "Output voltage" => "Voltage that the UPS gives to the server.",
        "Voltage correction" => {
            "The UPS can raise a low mains voltage or lower a high one. This does not use the battery."
        }
        "Charge" => "How full the battery of the UPS is.",
        "Load" => "Power taken from the UPS now, as a share of the most it can give.",
        "Runtime on battery" => {
            "Estimate of the UPS: how long the battery would last from now at the present load."
        }
        "Refresh every" => "How often the applet asks for new values.",
        _ => "",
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
        (state.ups_label(), state.ups_severity(&Config::default()))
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
        assert_eq!(state.ups_label(), "220 V");
        let later = start + Duration::from_secs(3 * 3600 + 120);
        state.record(Err(Error::Unreachable("x".into())), later);
        assert_eq!(state.ups_label(), "?");
        assert_eq!(state.ups_severity(&Config::default()), Severity::Unknown);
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
        let mut state = State::default();
        state.set_refresh(Duration::from_secs(30));
        state.record(Ok(vars("OL", "220", "100")), start);
        let first = start + Duration::from_secs(34);
        state.record(Err(Error::Unreachable("x".into())), first);
        assert!(state.connected());
        state.record(
            Err(Error::Unreachable("x".into())),
            start + Duration::from_secs(66),
        );
        assert!(!state.connected());
    }

    #[test]
    fn never_connected_is_unknown_not_off() {
        let now = SystemTime::now();
        let mut state = State::default();
        assert_eq!(state.ups_severity(&Config::default()), Severity::Unknown);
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
        assert_eq!(state.server_severity(), Severity::Good);
        assert_eq!(state.server_rows(now)[0], ("State", "Running".to_string()));
        assert_eq!(state.ups_severity(&Config::default()), Severity::Unknown);
        assert_eq!(state.ups_rows(), [("UPS data", "None".to_string())]);
        assert!(!help("UPS data").is_empty());
    }

    #[test]
    fn a_power_cut_does_not_change_the_server_state() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OB DISCHRG", "0", "80")), now);
        assert_eq!(state.server_severity(), Severity::Good);
        assert_eq!(state.ups_severity(&Config::default()), Severity::Critical);
        assert_eq!(value(&state.server_rows(now), "Powered by"), "UPS battery");
    }

    fn value<'a>(rows: &'a Rows, name: &str) -> &'a str {
        &rows.iter().find(|row| row.0 == name).unwrap().1
    }

    #[test]
    fn power_source_and_voltage_correction() {
        let now = SystemTime::now();
        for (status, source, correction) in [
            ("OL", "Mains", "None"),
            ("OL CHRG BOOST", "Mains", "Raising 183 V to 215 V"),
            ("OL TRIM", "Mains", "Lowering 183 V to 215 V"),
            ("OB DISCHRG", "UPS battery", "None, on battery"),
        ] {
            let mut state = State::default();
            let mut vars = vars(status, "183", "80");
            vars.insert("output.voltage".into(), "215".into());
            state.record(Ok(vars), now);
            assert_eq!(value(&state.server_rows(now), "Powered by"), source);
            assert_eq!(value(&state.ups_rows(), "Voltage correction"), correction);
        }
    }

    #[test]
    fn an_unknown_power_source_and_correction_are_not_shown() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("CAL", "183", "80")), now);
        assert!(state.server_rows(now).iter().all(|r| r.0 != "Powered by"));
        assert!(state.ups_rows().iter().all(|r| r.0 != "Voltage correction"));
    }

    #[test]
    fn every_line_has_an_explanation() {
        let now = SystemTime::now();
        let mut state = State::default();
        let mut vars = vars("OL", "220", "100");
        vars.insert("output.voltage".into(), "220".into());
        vars.insert("ups.load".into(), "20".into());
        state.record(Ok(vars), now);
        let mut rows = state.server_rows(now);
        rows.extend(state.ups_rows());
        assert_eq!(rows.len(), 11);
        for (name, _) in rows {
            assert!(!help(name).is_empty(), "{name}");
        }
        assert!(!help("Refresh every").is_empty());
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

    fn fail(state: &mut State, start: SystemTime, second: u64) {
        let error = Error::Unreachable("x".into());
        state.record(Err(error), start + Duration::from_secs(second));
    }

    fn shown_state(state: &State, start: SystemTime, second: u64) -> String {
        value(
            &state.server_rows(start + Duration::from_secs(second)),
            "State",
        )
        .to_string()
    }

    #[test]
    fn the_second_lost_answer_means_no_connection() {
        for (interval, reads) in [
            (10, [10, 20]),
            (10, [14, 24]),
            (30, [30, 60]),
            (30, [34, 64]),
        ] {
            let start = SystemTime::now();
            let mut state = State::default();
            state.set_refresh(Duration::from_secs(interval));
            state.record(Ok(vars("OL", "220", "100")), start);
            fail(&mut state, start, reads[0]);
            assert_eq!(shown_state(&state, start, reads[0]), "Running");
            fail(&mut state, start, reads[1]);
            assert_eq!(shown_state(&state, start, reads[1]), "No connection");
        }
    }

    #[test]
    fn state_and_time_change_together() {
        let start = SystemTime::now();
        let mut state = State::default();
        run(&mut state, start, 0, 600, true);
        run(&mut state, start, 605, 615, false);
        // The next read is still waiting for an answer.
        for second in 616..630 {
            assert_eq!(shown_state(&state, start, second), "Running");
            assert_eq!(time(&state, start, second), "over 10 min");
        }
        fail(&mut state, start, 630);
        assert_eq!(shown_state(&state, start, 630), "No connection");
        assert_eq!(time(&state, start, 630), "30 s");
    }

    #[test]
    fn a_shorter_interval_does_not_look_like_sleep() {
        let start = SystemTime::now();
        let mut state = State::default();
        state.set_refresh(Duration::from_secs(30));
        for second in [0, 30, 60, 90, 120] {
            state.record(
                Ok(vars("OL", "220", "100")),
                start + Duration::from_secs(second),
            );
        }
        state.set_refresh(Duration::from_secs(5));
        state.set_refresh(Duration::from_secs(2));
        run(&mut state, start, 149, 180, true);
        assert_eq!(time(&state, start, 180), "over 3 min");
        // The new interval counts from the first read on.
        run(&mut state, start, 230, 230, true);
        assert_eq!(time(&state, start, 230), "over 0 s");
    }

    #[test]
    fn lost_answers_after_sleep_do_not_hide_the_gap() {
        for lost in [1, 2, 10] {
            let start = SystemTime::now();
            let mut state = State::default();
            run(&mut state, start, 0, 60, false);
            run(&mut state, start, 65, 600, true);
            // The network of the laptop is not ready yet.
            let back = 9000 + lost * 5;
            run(&mut state, start, 9000, back - 5, false);
            run(&mut state, start, back, back + 120, true);
            assert_eq!(time(&state, start, back + 120), "over 2 min", "{lost}");
        }
    }

    #[test]
    fn a_new_state_is_a_change_also_with_the_same_time() {
        let start = SystemTime::now();
        let mut state = State::default();
        run(&mut state, start, 0, 0, true);
        let before = state.timer.clone();
        run(&mut state, start, 5, 15, false);
        assert!(!state.timer.changed(&before));
        // One answer only, so "No connection" counts from the same moment.
        fail(&mut state, start, 20);
        assert_eq!(state.timer.since, before.since);
        assert!(state.timer.changed(&before));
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
