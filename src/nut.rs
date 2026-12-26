// SPDX-License-Identifier: AGPL-3.0-only

//! Read-only client for the NUT network protocol (RFC 9271).

use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const TIMEOUT: Duration = Duration::from_secs(4);
/// A UPS reports a few kilobytes; stop a broken server from sending more.
const MAX_REPLY: u64 = 256 * 1024;

pub type Vars = HashMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing answers: server off, or no route to it.
    Unreachable(String),
    /// The NUT server answers, but has no data for this UPS.
    NoData(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) | Self::NoData(why) => f.write_str(why),
        }
    }
}

/// Whether this can be the name of a UPS in a request.
pub fn valid_name(ups: &str) -> bool {
    !ups.is_empty() && !ups.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')
}

pub async fn read(host: &str, port: u16, ups: &str) -> Result<Vars, Error> {
    if !valid_name(ups) {
        return Err(Error::NoData(
            "the UPS name in the settings is not valid".into(),
        ));
    }
    tokio::time::timeout(TIMEOUT, query(host, port, ups))
        .await
        .unwrap_or_else(|_| Err(Error::Unreachable("no answer in time".into())))
}

async fn query(host: &str, port: u16, ups: &str) -> Result<Vars, Error> {
    let unreachable = |e: std::io::Error| Error::Unreachable(e.to_string());
    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(unreachable)?;
    stream
        .write_all(format!("LIST VAR {ups}\n").as_bytes())
        .await
        .map_err(unreachable)?;

    let mut lines = BufReader::new(stream.take(MAX_REPLY)).lines();
    let mut vars = Vars::new();
    let prefix = format!("VAR {ups} ");
    while let Some(line) = lines.next_line().await.map_err(unreachable)? {
        if let Some(code) = line.strip_prefix("ERR ") {
            return Err(Error::NoData(code.to_string()));
        }
        if line.starts_with("END LIST VAR") {
            return Ok(vars);
        }
        if let Some((name, value)) = line.strip_prefix(&prefix).and_then(|l| l.split_once(' ')) {
            vars.insert(name.to_string(), unquote(value));
        }
    }
    Err(Error::Unreachable("the connection closed too early".into()))
}

/// Values come in double quotes, with `\` before `"` and `\`.
fn unquote(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' {
            chars.next().unwrap_or(c)
        } else {
            c
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// Serve one client: check the request, send `reply`, close.
    async fn serve(reply: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            assert_eq!(request, "LIST VAR ups\n");
            stream.write_all(reply.as_bytes()).await.unwrap();
        });
        port
    }

    #[tokio::test]
    async fn reads_all_variables() {
        let port = serve(
            "BEGIN LIST VAR ups\nVAR ups input.voltage \"181.0\"\nVAR ups ups.status \"OL CHRG BOOST\"\nVAR ups ups.model \"a \\\"b\\\" \\\\c\"\nEND LIST VAR ups\n",
        )
        .await;
        let vars = read("127.0.0.1", port, "ups").await.unwrap();
        assert_eq!(vars["input.voltage"], "181.0");
        assert_eq!(vars["ups.status"], "OL CHRG BOOST");
        assert_eq!(vars["ups.model"], r#"a "b" \c"#);
    }

    #[tokio::test]
    async fn a_nut_error_means_that_the_server_runs() {
        let port = serve("ERR DATA-STALE\n").await;
        assert_eq!(
            read("127.0.0.1", port, "ups").await,
            Err(Error::NoData("DATA-STALE".into()))
        );
    }

    #[tokio::test]
    async fn a_cut_reply_is_not_accepted() {
        let port = serve("BEGIN LIST VAR ups\nVAR ups input.voltage \"181.0\"\n").await;
        assert!(matches!(
            read("127.0.0.1", port, "ups").await,
            Err(Error::Unreachable(_))
        ));
    }

    #[tokio::test]
    async fn a_closed_port_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(matches!(
            read("127.0.0.1", port, "ups").await,
            Err(Error::Unreachable(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(matches!(
            read("127.0.0.1", port, "ups").await,
            Err(Error::Unreachable(_))
        ));
    }

    #[tokio::test]
    async fn a_name_cannot_inject_commands() {
        assert!(matches!(
            read("127.0.0.1", 1, "ups\nFSD ups").await,
            Err(Error::NoData(_))
        ));
    }
}
