// SPDX-License-Identifier: AGPL-3.0-only

mod app;
mod config;
mod nut;
mod state;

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
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("start the runtime")
        .block_on(nut::read(&config.host, config.port, &config.ups));
    let mut state = state::State::default();
    let now = std::time::SystemTime::now();
    state.record(result, now);
    println!(
        "panel: {} [{:?}]",
        state.label(now),
        state.severity(&config, now)
    );
    for (name, value) in state.rows(now) {
        println!("{name}: {value}");
    }
    if let Some(error) = &state.last_error {
        println!("Error: {error}");
    }
}
