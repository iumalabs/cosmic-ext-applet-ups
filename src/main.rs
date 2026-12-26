// SPDX-License-Identifier: AGPL-3.0-only

mod app;
mod config;
mod form;
mod nut;
mod state;
mod store;
mod watch;

use config::Config;

fn main() -> cosmic::iced::Result {
    if std::env::args().nth(1).as_deref() == Some("--print") {
        print_once();
        return Ok(());
    }
    cosmic::applet::run::<app::Applet>(())
}

/// Read the UPS once and print what the popup would show, for checks without a panel.
fn print_once() {
    let config = Config::load();
    if !config.is_set_up() {
        println!("Not set up. Enter the NUT server in the settings of the applet.");
        return;
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("start the runtime")
        .block_on(nut::read(&config.host, config.port, &config.ups));
    let mut state = state::State::default();
    let now = std::time::SystemTime::now();
    state.record(result, now);
    if !config.watch_url.is_empty() {
        state.record_watch(watch::read(&config.watch_url), now);
    }
    for (title, severity, rows) in [
        ("Server", state.server_severity(now), state.server_rows(now)),
        ("UPS", state.ups_severity(&config, now), state.ups_rows(now)),
    ] {
        println!("{title} [{severity:?}]");
        for (name, value) in rows {
            println!("  {name}: {value}");
        }
    }
    println!("Panel: {}", state.ups_label(now));
    if let Some(error) = &state.last_error {
        println!("Error: {error}");
    }
}
