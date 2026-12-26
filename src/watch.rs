// SPDX-License-Identifier: AGPL-3.0-only

//! Reads the last report of the server from the Worker "server-watch"
//! (<https://github.com/iumalabs/server-watch>). The server sends it without the VPN, so it is
//! there even when NUT cannot be reached.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

/// The server reports once a minute.
pub const REFRESH: Duration = Duration::from_secs(30);
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPLY: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Summary {
    pub state: Condition,
    /// Seconds since the last report.
    pub age: u64,
    pub report: Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    Running,
    /// The server said that it goes down.
    Stopped,
    /// Off, or without internet.
    Silent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Report {
    /// `ups.status` of NUT.
    pub status: String,
    pub charge: Option<f64>,
    pub runtime: Option<f64>,
    pub voltage: Option<f64>,
    pub guests: Option<Guests>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Guests {
    pub running: u32,
    pub waiting: bool,
}

/// `~/.config/cosmic-ext-applet-ups/server-watch-token`. Not with the other settings, because these
/// may be copied to a repository.
fn token_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("cosmic-ext-applet-ups/server-watch-token"))
}

fn token() -> Result<String, String> {
    let path = token_path().ok_or("no home directory")?;
    let text = std::fs::read_to_string(path).map_err(|_| "no token")?;
    Ok(text.trim().to_string())
}

pub fn has_token() -> bool {
    token().is_ok_and(|t| !t.is_empty())
}

pub fn save_token(token: &str) -> io::Result<()> {
    write_token(&token_path().ok_or(io::ErrorKind::NotFound)?, token)
}

/// Only the user can read the file, from the moment it exists.
fn write_token(path: &Path, token: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("new");
    // A file left over from before could be readable by others.
    let _ = fs::remove_file(&new);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?
        .write_all(token.as_bytes())?;
    fs::rename(&new, path)
}

/// Blocks: call it on a thread of its own.
pub fn read(url: &str) -> Result<Summary, String> {
    if !url.starts_with("https://") {
        return Err("the address must start with https://".into());
    }
    get(url, &token()?)
}

fn get(url: &str, token: &str) -> Result<Summary, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        // The token must not go to another address.
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut answer = agent
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|_| "no answer")?;
    match answer.status().as_u16() {
        200 => {}
        401 => return Err("wrong token".into()),
        404 => return Err("no report yet".into()),
        code => return Err(format!("error {code}")),
    }
    let text = answer
        .body_mut()
        .with_config()
        .limit(MAX_REPLY)
        .read_to_string()
        .map_err(|_| "broken answer")?;
    serde_json::from_str(&text).map_err(|_| "broken answer".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    /// Serve one client and return its request.
    fn serve(reply: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/report", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, thread)
    }

    fn reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn reads_a_report() {
        // As the Worker writes it.
        let (url, thread) = serve(reply(
            "200 OK",
            r#"{"state":"running","age":21,"report":{"status":"OB DISCHRG","charge":32.0,"runtime":null,"voltage":165.0,"stopping":false,"guests":{"running":0,"waiting":true}}}"#,
        ));
        let summary = get(&url, "secret").unwrap();
        assert_eq!((summary.state, summary.age), (Condition::Running, 21));
        assert_eq!(summary.report.runtime, None);
        assert!(summary.report.guests.unwrap().waiting);
        let request = thread.join().unwrap().to_lowercase();
        assert!(request.contains("authorization: bearer secret"));
    }

    #[test]
    fn explains_what_is_wrong() {
        for (status, body, problem) in [
            ("401 Unauthorized", "", "wrong token"),
            ("404 Not Found", "", "no report yet"),
            ("500 Internal Server Error", "", "error 500"),
            ("200 OK", "<html>", "broken answer"),
        ] {
            let (url, _thread) = serve(reply(status, body));
            assert_eq!(get(&url, "x"), Err(problem.to_string()));
        }
    }

    #[test]
    fn the_token_file_is_private() {
        let dir = std::env::temp_dir().join(format!(
            "cosmic-ext-applet-ups-token-{}",
            std::process::id()
        ));
        let path = dir.join("new/server-watch-token");
        write_token(&path, "first").unwrap();
        write_token(&path, "second").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((text.as_str(), mode & 0o777), ("second", 0o600));
    }

    #[test]
    fn the_token_does_not_follow_a_redirect() {
        let (url, _thread) = serve(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n"
                .into(),
        );
        assert_ne!(get(&url, "x"), Err("no answer".to_string()));
        assert!(read("http://example.invalid/report").is_err());
    }
}
