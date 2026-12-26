// SPDX-License-Identifier: AGPL-3.0-only

//! Keeps the timer over a restart of the applet.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use crate::state::{State, Timer};

/// The file is written this often while nothing changes.
pub const SAVE_EVERY: Duration = Duration::from_secs(60);
/// A shorter break is a restart of the panel, not a gap.
const RESTART: Duration = Duration::from_secs(120);

/// `~/.local/state/cosmic-ext-applet-ups/timer`
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(base.join("cosmic-ext-applet-ups/timer"))
}

/// One line: server (host and port), connected, exact, since, last answer, last read (Unix seconds, `-` for none).
pub fn save(path: &Path, server: &str, state: &State) -> io::Result<()> {
    let seconds = |t: Option<SystemTime>| {
        t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or("-".to_string(), |d| d.as_secs().to_string())
    };
    let timer = &state.timer;
    let line = format!(
        "{server} {} {} {} {} {}\n",
        timer.connected == Some(true),
        timer.exact,
        seconds(timer.since),
        seconds(state.last_answer),
        seconds(timer.last_read),
    );
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // One applet runs per panel, so each writes its own temporary file.
    let new = path.with_extension(format!("new-{}", std::process::id()));
    fs::write(&new, line)?;
    fs::rename(&new, path)
}

/// Timer and last answer for this server. `None` if there is no usable file.
pub fn load(path: &Path, server: &str, now: SystemTime) -> Option<(Timer, Option<SystemTime>)> {
    let text = fs::read_to_string(path).ok()?;
    let fields: Vec<&str> = text.split_whitespace().collect();
    let [saved_server, connected, exact, since, answer, read] = fields[..] else {
        return None;
    };
    let time = |s: &str| UNIX_EPOCH.checked_add(Duration::from_secs(s.parse().ok()?));
    // No last read: the server has not answered yet.
    let last_read = if read == "-" {
        None
    } else {
        let read = time(read)?;
        // A time in the future means that the clock was changed.
        let pause = now.duration_since(read).ok()?;
        Some(if pause < RESTART { now } else { read })
    };
    if saved_server != server {
        return None;
    }
    let timer = Timer {
        connected: Some(connected.parse().ok()?),
        since: Some(time(since)?),
        exact: exact.parse().ok()?,
        last_read,
    };
    Some((timer, time(answer)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nut::{Error, Vars};

    fn file(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "cosmic-ext-applet-ups-{}-{name}",
                std::process::id()
            ))
            .join("timer")
    }

    fn rows(state: &State, now: SystemTime) -> String {
        state.server_rows(now)[1].1.clone()
    }

    /// Running for a minute, then the applet stops.
    fn saved(name: &str) -> (PathBuf, SystemTime) {
        let start = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let path = file(name);
        let mut state = State::default();
        for second in (0..=60).step_by(5) {
            state.record(Ok(Vars::new()), start + Duration::from_secs(second));
        }
        save(&path, "h", &state).unwrap();
        (path, start)
    }

    fn restored(path: &Path, now: SystemTime) -> State {
        let saved = load(path, "h", now);
        assert!(saved.is_some());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        let state = State::restore(Duration::from_secs(5), saved);
        assert_eq!(
            state.server_rows(now),
            [("State", "Connecting".to_string())]
        );
        assert!(!state.connected());
        state
    }

    #[test]
    fn a_restart_of_the_panel_keeps_the_time() {
        let (path, start) = saved("restart");
        let now = start + Duration::from_secs(120);
        let mut state = restored(&path, now);
        state.record(Ok(Vars::new()), now);
        assert_eq!(rows(&state, now), "over 2 min");
    }

    #[test]
    fn a_long_break_starts_again() {
        let (path, start) = saved("break");
        let now = start + Duration::from_secs(7200);
        let mut state = restored(&path, now);
        state.record(Ok(Vars::new()), now);
        assert_eq!(rows(&state, now), "over 0 s");
    }

    #[test]
    fn no_connection_is_counted_from_the_saved_last_answer() {
        let (path, start) = saved("off");
        let now = start + Duration::from_secs(60 + 7200);
        let mut state = restored(&path, now);
        state.record(Err(Error::Unreachable("x".into())), now);
        assert_eq!(rows(&state, now), "2 h 0 min");
    }

    #[test]
    fn a_server_that_never_answered_keeps_the_time() {
        let start = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let path = file("never");
        let mut state = State::default();
        for second in (0..=60).step_by(5) {
            let error = Error::Unreachable("x".into());
            state.record(Err(error), start + Duration::from_secs(second));
        }
        save(&path, "h", &state).unwrap();
        let now = start + Duration::from_secs(120);
        let mut state = restored(&path, now);
        state.record(Err(Error::Unreachable("x".into())), now);
        assert_eq!(rows(&state, now), "over 2 min");
        // Nothing is known about the time before the first answer.
        state.record(Ok(Vars::new()), now + Duration::from_secs(5));
        assert_eq!(rows(&state, now + Duration::from_secs(5)), "over 0 s");
    }

    #[test]
    fn another_host_or_a_broken_file_is_ignored() {
        let (path, start) = saved("broken");
        assert_eq!(load(&path, "other", start + Duration::from_secs(90)), None);
        // Clock set back.
        assert_eq!(load(&path, "h", start), None);
        for text in [
            "",
            "h true true 1 2",
            "h true true x 2 3",
            "h yes true 1 2 3",
        ] {
            fs::write(&path, text).unwrap();
            assert_eq!(load(&path, "h", start + Duration::from_secs(90)), None);
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
