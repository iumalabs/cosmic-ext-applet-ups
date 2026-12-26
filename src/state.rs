// SPDX-License-Identifier: AGPL-3.0-only

//! What the applet knows and how it is shown, without any user interface code.

use std::time::{Duration, SystemTime};

use crate::config::Config;
use crate::nut::{Error, Vars};
use crate::watch::{Condition, Guests, Report, Summary};

/// Keep showing the last values at least this long after the last answer.
const MIN_GRACE: Duration = Duration::from_secs(20);

/// The server reports every minute, and the applet asks for the report every 30 seconds. An older
/// report means that the next one is missing.
const REPORT_FRESH: Duration = Duration::from_secs(105);
/// Times of a report and of an answer from NUT can only be compared roughly.
const CLOCK_ERROR: Duration = Duration::from_secs(5);
/// A shutdown takes less than this from the last report on. A start takes longer.
const SHUTDOWN_TIME: Duration = Duration::from_secs(90);
/// The charge can fall this much between the last values and the shutdown, in percent.
const SHUTDOWN_MARGIN: f64 = 3.0;
/// After this time without an answer from server-watch nothing is known any more.
const WATCH_FRESH: Duration = Duration::from_secs(180);

const LIMITS: [&str; 2] = ["battery.charge.low", "input.transfer.low"];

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
    /// Values of the last answer with UPS data. They stay when the connection is lost.
    vars: Vars,
    /// Warning levels of the last answer with UPS data. The report does not contain them.
    limits: Vars,
    /// Last answer of the NUT server, with or without UPS data.
    pub last_answer: Option<SystemTime>,
    pub last_error: Option<Error>,
    /// Unanswered reads since the last answer.
    failures: u32,
    /// The connection was lost while the applet watched, not while this computer slept.
    loss_seen: bool,
    /// Time between two reads.
    refresh: Duration,
    /// The longest interval since the last read, if the interval was changed.
    longest_refresh: Duration,
    pub timer: Timer,
    /// Something was read since the start; before that, saved times prove nothing.
    started: bool,
    watch: Option<Watch>,
    watch_error: Option<String>,
}

/// The last answer of server-watch.
#[derive(Debug, Clone)]
struct Watch {
    summary: Summary,
    vars: Vars,
    read: SystemTime,
}

/// The report with the names of NUT.
fn vars_of(report: &Report) -> Vars {
    let mut vars = Vars::from([("ups.status".to_string(), report.status.clone())]);
    for (name, value) in [
        ("battery.charge", report.charge),
        ("battery.runtime", report.runtime),
        ("input.voltage", report.voltage),
    ] {
        if let Some(value) = value {
            vars.insert(name.into(), value.to_string());
        }
    }
    vars.retain(|_, value| !value.is_empty());
    vars
}

impl Watch {
    fn report_age(&self, now: SystemTime) -> Duration {
        Duration::from_secs(self.summary.age).saturating_add(age(self.read, now))
    }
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
                self.limits = vars
                    .iter()
                    .filter(|(name, _)| LIMITS.contains(&name.as_str()))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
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

    pub fn record_watch(&mut self, result: Result<Summary, String>, now: SystemTime) {
        match result {
            Ok(summary) => {
                let mut vars = vars_of(&summary.report);
                if !vars.is_empty() {
                    vars.extend(self.limits.clone());
                }
                self.watch = Some(Watch {
                    vars,
                    summary,
                    read: now,
                });
                self.watch_error = None;
            }
            // One lost answer: the last one still counts until it is too old.
            Err(error) => self.watch_error = Some(error),
        }
    }

    pub fn forget_watch(&mut self) {
        self.watch = None;
        self.watch_error = None;
    }

    /// What server-watch says, if that is recent.
    fn watched(&self, now: SystemTime) -> Option<&Watch> {
        self.watch
            .as_ref()
            .filter(|watch| age(watch.read, now) < WATCH_FRESH)
    }

    /// The last report, if the next one is not missing yet.
    fn reporting(&self, now: SystemTime) -> Option<&Watch> {
        self.watched(now).filter(|watch| {
            watch.summary.state == Condition::Running && watch.report_age(now) < REPORT_FRESH
        })
    }

    /// The server reported after NUT stopped to answer, so it runs. An earlier report proves
    /// nothing: the server can have gone down since.
    fn proof(&self, now: SystemTime) -> Option<&Watch> {
        self.reporting(now).filter(|watch| {
            self.last_answer
                .is_none_or(|at| age(at, now) > watch.report_age(now) + CLOCK_ERROR)
        })
    }

    /// The server said that it goes down, and nothing was heard from it since.
    fn stopped(&self, now: SystemTime) -> Option<&Watch> {
        self.watched(now).filter(|watch| {
            watch.summary.state == Condition::Stopped
                && self
                    .last_answer
                    .is_none_or(|at| age(at, now) + SHUTDOWN_TIME > watch.report_age(now))
        })
    }

    /// NUT still answers, but the server goes down.
    fn shutting_down(&self, now: SystemTime) -> bool {
        self.connected()
            && (has_status(&self.vars, "FSD")
                || self
                    .stopped(now)
                    .is_some_and(|watch| watch.report_age(now) < SHUTDOWN_TIME))
    }

    fn runs(&self, now: SystemTime) -> bool {
        self.connected() || self.proof(now).is_some()
    }

    /// From the last report, also if NUT answers. `None` if that is not known now.
    fn guests(&self, now: SystemTime) -> Option<Guests> {
        if !self.runs(now) || self.shutting_down(now) {
            return None;
        }
        self.reporting(now)?.summary.report.guests
    }

    /// UPS values: from NUT, otherwise from the report. `None` if there are none for now.
    fn values(&self, now: SystemTime) -> Option<&Vars> {
        let vars = if self.connected() {
            &self.vars
        } else {
            &self.proof(now)?.vars
        };
        (!vars.is_empty()).then_some(vars)
    }

    /// The newest UPS values, however old, and their age.
    fn last_known(&self, now: SystemTime) -> Option<(&Vars, Duration)> {
        let nut = self.last_answer.map(|at| (&self.vars, age(at, now)));
        let report = self
            .watch
            .as_ref()
            .map(|watch| (&watch.vars, watch.report_age(now)));
        [nut, report]
            .into_iter()
            .flatten()
            .filter(|(vars, _)| !vars.is_empty())
            .min_by_key(|(_, age)| *age)
    }

    /// The last values before the silence were those of a server about to shut down.
    fn probably_shut_down(&self, now: SystemTime) -> bool {
        // server-watch heard the server until its last report.
        let seen = self.loss_seen
            || self
                .watched(now)
                .is_some_and(|watch| watch.summary.state != Condition::Stopped);
        seen && self.last_known(now).is_some_and(|(vars, _)| {
            let low = matches!(
                (number(vars, "battery.charge"), number(vars, "battery.charge.low")),
                (Some(charge), Some(limit)) if charge <= limit + SHUTDOWN_MARGIN
            );
            has_status(vars, "FSD") || (has_status(vars, "OB") && (low || has_status(vars, "LB")))
        })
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
            self.loss_seen = !gap;
        }
        self.timer.connected = Some(connected);
        if !gap || self.failures == 0 {
            self.timer.last_read = Some(now);
        }
    }

    fn time_in_state(&self, now: SystemTime) -> Option<String> {
        let time = duration(age(self.timer.since?, now));
        Some(if self.timer.exact {
            time
        } else {
            format!("over {time}")
        })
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

    pub fn server_severity(&self, now: SystemTime) -> Severity {
        if !self.runs(now) {
            Severity::Unknown
        } else if self.shutting_down(now) || self.guests(now).is_some_and(|guests| guests.waiting) {
            Severity::Warning
        } else {
            Severity::Good
        }
    }

    pub fn ups_severity(&self, config: &Config, now: SystemTime) -> Severity {
        let Some(vars) = self.values(now) else {
            return Severity::Unknown;
        };
        let near = |value: &str, limit: &str, margin: f64| matches!((number(vars, value), number(vars, limit)), (Some(v), Some(l)) if v <= l + margin);
        if has_status(vars, "OB") || has_status(vars, "LB") {
            Severity::Critical
        } else if near(
            "input.voltage",
            "input.transfer.low",
            f64::from(config.voltage_margin),
        ) || near(
            "battery.charge",
            "battery.charge.low",
            f64::from(config.charge_margin),
        ) {
            Severity::Warning
        } else {
            Severity::Good
        }
    }

    /// Short text next to the UPS icon in the panel.
    pub fn ups_label(&self, now: SystemTime) -> String {
        let Some(vars) = self.values(now) else {
            return "?".into();
        };
        if has_status(vars, "OB") {
            return match number(vars, "battery.charge") {
                Some(charge) => format!("{charge:.0}%"),
                None => "battery".into(),
            };
        }
        match number(vars, "input.voltage") {
            Some(voltage) => format!("{voltage:.0} V"),
            None => "?".into(),
        }
    }

    pub fn server_rows(&self, now: SystemTime) -> Rows {
        if !self.started {
            return vec![("State", "Connecting".to_string())];
        }
        let runs = self.runs(now);
        let state = if runs && self.shutting_down(now) {
            "Shutting down"
        } else if runs {
            "Running"
        } else if self.stopped(now).is_some() {
            "Shut down"
        } else if self.probably_shut_down(now) {
            "Probably shut down"
        } else {
            "No connection"
        };
        let mut rows = vec![("State", state.to_string())];
        if let Some(time) = self.time_in_state(now) {
            // Without NUT the time counts the connection, not the server.
            let name = if self.connected() {
                "In this state for"
            } else {
                "No direct connection for"
            };
            if state != "Shutting down" {
                rows.push((name, time));
            }
        }
        if !self.connected()
            && let Some(watch) = &self.watch
        {
            rows.push(("Last report", ago(watch.report_age(now))));
        }
        if state != "Shut down" {
            rows.extend(self.guests_row(now));
            let values = self.values(now);
            let source = match values {
                Some(vars) => power_source(vars).unwrap_or("The UPS does not say"),
                None if self.connected() => "No UPS data",
                None => "No recent data",
            };
            rows.push(("Powered by", source.to_string()));
            if let Some(charge) = values.and_then(|vars| number(vars, "battery.charge.low")) {
                rows.push(("Shuts down at UPS charge", format!("{charge:.0}%")));
            }
        }
        if let Some(error) = &self.watch_error {
            rows.push(("server-watch", error.clone()));
        }
        rows
    }

    /// Only server-watch knows the guests, so there is no line without it.
    fn guests_row(&self, now: SystemTime) -> Option<(&'static str, String)> {
        if self.watch.is_none() && self.watch_error.is_none() {
            return None;
        }
        let text = match (self.guests(now), self.reporting(now)) {
            (Some(guests), Some(watch)) => {
                let text = match guests {
                    // From the same report as the guests, even if NUT answers.
                    Guests { waiting: true, .. } => match power_source(&watch.vars) {
                        Some("UPS battery") => "Waiting for mains power".into(),
                        Some(_) => "Waiting for UPS charge".into(),
                        None => "Waiting".into(),
                    },
                    Guests { running, .. } => format!("{running} running"),
                };
                format!("{text}, {}", ago(watch.report_age(now)))
            }
            _ if self.shutting_down(now) => "Stopping".into(),
            _ if !self.runs(now) => "No newer report".into(),
            (None, Some(_)) => "Not in the report".into(),
            _ => "No recent report".into(),
        };
        Some(("VMs and containers", text))
    }

    pub fn ups_rows(&self, now: SystemTime) -> Rows {
        let Some(vars) = self.values(now) else {
            let mut rows = vec![(
                "UPS data",
                if self.connected() {
                    "The server gets none"
                } else {
                    "No connection to the server"
                }
                .to_string(),
            )];
            if let Some((vars, age)) = self.last_known(now) {
                let charge = number(vars, "battery.charge").map(|charge| format!("{charge:.0}%"));
                let source = power_source(vars).map(|source| match source {
                    "Mains" => "on mains".to_string(),
                    _ => "on battery".to_string(),
                });
                let parts: Vec<_> = [charge, source, Some(ago(age))]
                    .into_iter()
                    .flatten()
                    .collect();
                rows.push(("Last known", parts.join(", ")));
            }
            return rows;
        };
        let mut rows = Rows::new();
        if !self.connected()
            && let Some(watch) = self.proof(now)
        {
            let age = ago(watch.report_age(now));
            rows.push(("Values from", format!("last report, {age}")));
        } else if self.failures > 0
            && let Some(at) = self.last_answer
        {
            rows.push(("Values from", ago(age(at, now))));
        }
        let mut add = |name, var, unit| {
            if let Some(value) = number(vars, var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
        add("Mains voltage", "input.voltage", " V");
        add("Switches to battery below", "input.transfer.low", " V");
        add("Output voltage", "output.voltage", " V");
        if let Some(correction) = correction(vars) {
            rows.push(("Voltage correction", correction));
        }
        let mut add = |name, var, unit| {
            if let Some(value) = number(vars, var) {
                rows.push((name, format!("{value:.0}{unit}")));
            }
        };
        add("Charge", "battery.charge", "%");
        add("Load", "ups.load", "%");
        if let Some(seconds) = number(vars, "battery.runtime").filter(|s| *s >= 0.0) {
            rows.push((
                "Runtime on battery",
                duration(Duration::from_secs(seconds as u64)),
            ));
        }
        rows
    }
}

fn number(vars: &Vars, name: &str) -> Option<f64> {
    let value: f64 = vars.get(name)?.parse().ok()?;
    value.is_finite().then_some(value)
}

fn has_status(vars: &Vars, flag: &str) -> bool {
    vars.get("ups.status")
        .is_some_and(|s| s.split_whitespace().any(|f| f == flag))
}

/// `None` if the UPS does not say it.
fn power_source(vars: &Vars) -> Option<&'static str> {
    if has_status(vars, "OB") {
        Some("UPS battery")
    } else if has_status(vars, "OL") {
        Some("Mains")
    } else {
        None
    }
}

/// What the UPS does with the mains voltage before it reaches the server.
/// `None` if the UPS does not say it.
fn correction(vars: &Vars) -> Option<String> {
    let action = match power_source(vars)? {
        "Mains" if has_status(vars, "BOOST") => "Raising",
        "Mains" if has_status(vars, "TRIM") => "Lowering",
        "Mains" => return Some("None".into()),
        _ => return Some("None, on battery".into()),
    };
    Some(
        match (
            number(vars, "input.voltage"),
            number(vars, "output.voltage"),
        ) {
            (Some(input), Some(output)) => format!("{action} {input:.0} V to {output:.0} V"),
            _ => action.into(),
        },
    )
}

/// Explanation of a line in the popup, shown under the pointer.
pub fn help(name: &str) -> &'static str {
    match name {
        "State" => {
            "\"Running\": the server answers, or it has reported since the connection was lost. \"Shut down\": it said so. \"Probably shut down\": nothing is heard from it, and the UPS was almost at the shutdown charge. \"No connection\": nothing is heard from it, so it is off or cannot be reached."
        }
        "In this state for" => {
            "Time since the last change. \"over\" means at least this long: the applet did not see the change, for example because this computer slept."
        }
        "No direct connection for" => {
            "This computer cannot reach the server. It can still run, for example when only the network or a VPN between them is down."
        }
        "VMs and containers" => {
            "From the last report of the server, which comes once a minute. After a power cut the server is on, but starts them only with mains power and enough charge in the UPS."
        }
        "Last report" => "When the server last sent its state to server-watch.",
        "server-watch" => "Why there is no answer from server-watch, where the server reports.",
        "Values from" => "The UPS cannot be read directly now. The values below are this old.",
        "Powered by" => {
            "Where the power of the server comes from now: the mains, or the battery of the UPS during a power cut."
        }
        "Shuts down at UPS charge" => {
            "During a power cut the server shuts itself down when the battery of the UPS falls to this charge. It can happen earlier if the battery would not last long enough."
        }
        "Last known" => "The last values from the UPS and their age. They can be different now.",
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
        "NUT server" => {
            "Name or IP address of the computer that runs NUT (upsd). It must accept connections from this computer."
        }
        "Port" => "Port of the NUT server, normally 3493.",
        "UPS name" => "Name of the UPS in ups.conf on the NUT server, often \"ups\".",
        "Voltage margin" => {
            "The UPS icon turns yellow this many volts above the level where the UPS switches to battery."
        }
        "Charge margin" => {
            "The UPS icon turns yellow this many percent above the charge where the server shuts down."
        }
        "Report address" => {
            "Optional. Address of server-watch, with /report at the end. It tells whether the server runs when this computer cannot reach it."
        }
        "Read token" => "The READ_TOKEN of server-watch. Leave it empty to keep the saved one.",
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

fn ago(d: Duration) -> String {
    format!("{} ago", duration(d))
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
                ("No direct connection for", "3 h 2 min".to_string()),
                ("Powered by", "No recent data".to_string()),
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
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Unknown
        );
        state.record(Err(Error::Unreachable("x".into())), now);
        assert_eq!(
            state.server_rows(now),
            [
                ("State", "No connection".to_string()),
                ("No direct connection for", "over 0 s".to_string()),
                ("Powered by", "No recent data".to_string()),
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
        assert_eq!(
            state.ups_rows(now),
            [("UPS data", "The server gets none".to_string())]
        );
        assert!(!help("UPS data").is_empty());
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
            assert_eq!(
                value(&state.ups_rows(now), "Voltage correction"),
                correction
            );
        }
    }

    #[test]
    fn a_missing_power_source_is_explained() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("CAL", "183", "80")), now);
        assert_eq!(
            value(&state.server_rows(now), "Powered by"),
            "The UPS does not say"
        );
        assert!(
            state
                .ups_rows(now)
                .iter()
                .all(|r| r.0 != "Voltage correction")
        );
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
        rows.extend(state.ups_rows(now));
        assert_eq!(rows.len(), 11);
        for (name, _) in rows {
            assert!(!help(name).is_empty(), "{name}");
        }
        for name in [
            "Refresh every",
            "NUT server",
            "Port",
            "UPS name",
            "Voltage margin",
            "Charge margin",
            "Report address",
            "Read token",
        ] {
            assert!(!help(name).is_empty(), "{name}");
        }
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
        // One answer only, so the lost connection counts from the same moment.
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

    fn summary(state: Condition, age: u64, waiting: bool) -> Summary {
        Summary {
            state,
            age,
            report: Report {
                status: "OB DISCHRG".into(),
                charge: Some(64.0),
                runtime: None,
                voltage: Some(160.0),
                guests: Some(Guests {
                    running: 8,
                    waiting,
                }),
            },
        }
    }

    /// NUT has not answered since `start`, server-watch has.
    fn without_nut(summary: Summary) -> (State, SystemTime) {
        let start = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), start);
        let now = start + Duration::from_secs(3600);
        for _ in 0..2 {
            state.record(Err(Error::Unreachable("x".into())), now);
        }
        state.record_watch(Ok(summary), now);
        (state, now)
    }

    #[test]
    fn a_server_that_reports_is_running_while_its_guests_wait() {
        let (state, now) = without_nut(summary(Condition::Running, 20, true));
        assert_eq!(
            state.server_rows(now),
            [
                ("State", "Running".to_string()),
                ("No direct connection for", "1 h 0 min".to_string()),
                ("Last report", "20 s ago".to_string()),
                (
                    "VMs and containers",
                    "Waiting for mains power, 20 s ago".to_string()
                ),
                ("Powered by", "UPS battery".to_string()),
                ("Shuts down at UPS charge", "30%".to_string()),
            ]
        );
        assert_eq!(state.server_severity(now), Severity::Warning);
        assert_eq!(state.ups_label(now), "64%");
        let ups = state.ups_rows(now);
        assert_eq!(value(&ups, "Mains voltage"), "160 V");
        assert_eq!(value(&ups, "Values from"), "last report, 20 s ago");
    }

    #[test]
    fn an_old_report_does_not_prove_that_the_server_runs() {
        let (state, now) = without_nut(summary(Condition::Running, 90, false));
        assert_eq!(value(&state.server_rows(now), "State"), "Running");
        let later = now + Duration::from_secs(20);
        let rows = state.server_rows(later);
        assert_eq!(value(&rows, "State"), "No connection");
        assert_eq!(value(&rows, "Last report"), "1 min ago");
        assert_eq!(value(&rows, "VMs and containers"), "No newer report");
        assert_eq!(value(&rows, "Powered by"), "No recent data");
        assert_eq!(state.ups_label(later), "?");
        assert_eq!(state.server_severity(later), Severity::Unknown);
        assert_eq!(
            state.ups_rows(later),
            [
                ("UPS data", "No connection to the server".to_string()),
                ("Last known", "64%, on battery, 1 min ago".to_string())
            ]
        );
    }

    /// NUT answered every 2 seconds until second 100 and is silent since. The report is from
    /// second `reported`.
    fn lost(status: &str, charge: &str, reported: u64, now: u64) -> (State, SystemTime) {
        let start = SystemTime::now();
        let at = |second| start + Duration::from_secs(second);
        let mut state = State::default();
        state.set_refresh(Duration::from_secs(2));
        for second in (0..=100).step_by(2) {
            state.record(Ok(vars(status, "157", charge)), at(second));
        }
        for second in (102..=now).step_by(2) {
            fail(&mut state, start, second);
        }
        let mut last = summary(Condition::Running, now - reported, false);
        last.report.status = status.into();
        last.report.charge = charge.parse().ok();
        state.record_watch(Ok(last), at(now));
        (state, at(now))
    }

    #[test]
    fn a_report_from_before_the_loss_proves_nothing() {
        // The server went down at 30%, a minute after its last report.
        let (state, now) = lost("OB DISCHRG", "31", 95, 160);
        assert_eq!(
            state.server_rows(now),
            [
                ("State", "Probably shut down".to_string()),
                ("No direct connection for", "1 min".to_string()),
                ("Last report", "1 min ago".to_string()),
                ("VMs and containers", "No newer report".to_string()),
                ("Powered by", "No recent data".to_string()),
            ]
        );
        assert_eq!(state.server_severity(now), Severity::Unknown);
        assert_eq!(state.ups_label(now), "?");
        // The answer of NUT is newer than the report.
        assert_eq!(
            value(&state.ups_rows(now), "Last known"),
            "31%, on battery, 1 min ago"
        );
        for (status, charge) in [("OB DISCHRG", "80"), ("OL", "31")] {
            let (state, now) = lost(status, charge, 95, 160);
            assert_eq!(value(&state.server_rows(now), "State"), "No connection");
        }
    }

    #[test]
    fn a_report_from_after_the_loss_proves_that_the_server_runs() {
        let (state, now) = lost("OB DISCHRG", "80", 140, 160);
        let rows = state.server_rows(now);
        assert_eq!(value(&rows, "State"), "Running");
        assert_eq!(value(&rows, "VMs and containers"), "8 running, 20 s ago");
        assert_eq!(state.ups_label(now), "80%");
    }

    #[test]
    fn a_loss_during_sleep_says_nothing_about_the_reason() {
        let start = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OB DISCHRG", "157", "31")), start);
        for second in [9000, 9030] {
            fail(&mut state, start, second);
        }
        assert_eq!(shown_state(&state, start, 9030), "No connection");

        // One read failed just before the sleep.
        let mut state = State::default();
        state.record(Ok(vars("OB DISCHRG", "157", "31")), start);
        for second in [5, 9000, 9030] {
            fail(&mut state, start, second);
        }
        assert_eq!(shown_state(&state, start, 9030), "No connection");
    }

    #[test]
    fn missing_guests_are_explained() {
        let guests =
            |state: &State, now| value(&state.server_rows(now), "VMs and containers").to_string();
        let mut report = summary(Condition::Running, 20, false);
        report.report.guests = None;
        let (state, now) = without_nut(report);
        assert_eq!(guests(&state, now), "Not in the report");

        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), now);
        state.record_watch(Ok(summary(Condition::Silent, 600, false)), now);
        assert_eq!(guests(&state, now), "No recent report");
    }

    #[test]
    fn stopped_and_silent_are_told_apart() {
        for (condition, text) in [
            (Condition::Stopped, "Shut down"),
            (Condition::Silent, "No connection"),
        ] {
            let (state, now) = without_nut(summary(condition, 3500, false));
            let rows = state.server_rows(now);
            assert_eq!(value(&rows, "State"), text);
            assert_eq!(value(&rows, "Last report"), "58 min ago");
            assert_eq!(state.ups_label(now), "?");
        }
    }

    #[test]
    fn an_answer_after_the_shutdown_report_makes_it_old() {
        // Stopped two hours ago, but NUT answered an hour ago.
        let (state, now) = without_nut(summary(Condition::Stopped, 7200, false));
        assert_eq!(value(&state.server_rows(now), "State"), "No connection");
    }

    #[test]
    fn a_shutdown_is_shown_while_nut_still_answers() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("FSD OB LB", "0", "30")), now);
        assert_eq!(value(&state.server_rows(now), "State"), "Shutting down");
        assert_eq!(state.server_severity(now), Severity::Warning);

        let mut state = State::default();
        state.record(Ok(vars("OB", "0", "30")), now);
        state.record_watch(Ok(summary(Condition::Stopped, 5, false)), now);
        let rows = state.server_rows(now);
        assert_eq!(value(&rows, "State"), "Shutting down");
        assert_eq!(value(&rows, "VMs and containers"), "Stopping");
        // The server is back, its first report is not there yet.
        state.record_watch(Ok(summary(Condition::Stopped, 200, false)), now);
        assert_eq!(value(&state.server_rows(now), "State"), "Running");
    }

    #[test]
    fn a_shutdown_long_ago_does_not_count_after_the_start() {
        let (mut state, now) = without_nut(summary(Condition::Running, 20, false));
        state.vars = vars("FSD OB LB", "0", "30");
        assert_eq!(value(&state.server_rows(now), "State"), "Running");
    }

    #[test]
    fn values_from_before_a_lost_answer_show_their_age() {
        let start = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), start);
        fail(&mut state, start, 12);
        let now = start + Duration::from_secs(12);
        assert_eq!(value(&state.ups_rows(now), "Values from"), "12 s ago");
    }

    #[test]
    fn a_lost_answer_of_server_watch_keeps_the_last_one_for_a_while() {
        let (mut state, now) = without_nut(summary(Condition::Stopped, 60, false));
        state.record_watch(Err("no answer".into()), now);
        assert_eq!(value(&state.server_rows(now), "State"), "Shut down");
        let later = now + WATCH_FRESH;
        assert_eq!(value(&state.server_rows(later), "State"), "No connection");
        assert_eq!(
            value(&state.server_rows(later), "server-watch"),
            "no answer"
        );
    }

    #[test]
    fn nut_is_preferred_and_the_guests_come_from_server_watch() {
        let now = SystemTime::now();
        let mut state = State::default();
        state.record(Ok(vars("OL", "220", "100")), now);
        state.record_watch(Ok(summary(Condition::Running, 20, false)), now);
        assert_eq!(state.ups_label(now), "220 V");
        let rows = state.server_rows(now);
        assert_eq!(value(&rows, "VMs and containers"), "8 running, 20 s ago");
        assert_eq!(value(&rows, "Powered by"), "Mains");
        assert!(state.ups_rows(now).iter().all(|row| row.0 != "Values from"));
    }

    #[test]
    fn a_report_warns_with_the_limits_that_nut_gave_before() {
        let mut low = summary(Condition::Running, 20, true);
        low.report.status = "OL CHRG".into();
        low.report.charge = Some(12.0);
        low.report.voltage = Some(220.0);
        let (state, now) = without_nut(low.clone());
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Warning
        );
        low.report.charge = Some(90.0);
        low.report.voltage = Some(170.0);
        let (state, now) = without_nut(low);
        assert_eq!(
            state.ups_severity(&Config::default(), now),
            Severity::Warning
        );
    }

    #[test]
    fn the_reason_to_wait_comes_from_the_report() {
        let now = SystemTime::now();
        for (status, reason) in [
            ("OB DISCHRG", "Waiting for mains power"),
            ("OL CHRG", "Waiting for UPS charge"),
            ("", "Waiting"),
        ] {
            let mut state = State::default();
            // NUT answers, but has lost the UPS.
            state.record(Err(Error::NoData("DATA-STALE".into())), now);
            let mut report = summary(Condition::Running, 20, true);
            report.report.status = status.into();
            state.record_watch(Ok(report), now);
            assert_eq!(
                value(&state.server_rows(now), "VMs and containers"),
                format!("{reason}, 20 s ago")
            );
        }
    }
}
