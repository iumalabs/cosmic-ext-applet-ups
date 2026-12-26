// SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, SystemTime};

use cosmic::iced::platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::{Alignment, Color, Limits, Subscription, time, window::Id};
use cosmic::prelude::*;
use cosmic::widget;

use crate::config::{APP_ID, Config, REFRESH_CHOICES};
use crate::nut;
use crate::state::{Rows, Severity, State, help};
use crate::store;
use crate::watch;

const SERVER_ICON: &str = "network-server-symbolic";
const UPS_ICON: &str = "uninterruptible-power-supply-symbolic";

#[derive(Default)]
pub struct Applet {
    core: cosmic::Core,
    popup: Option<Id>,
    config: Config,
    state: State,
    reading: bool,
    reading_watch: bool,
    saved: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Poll,
    Read(Config, Result<nut::Vars, nut::Error>),
    PollWatch,
    ReadWatch(String, Result<watch::Summary, String>),
    UpdateConfig(Config),
    TogglePopup,
    PopupClosed(Id),
    SetRefresh(usize),
    Surface(cosmic::surface::Action<Message>),
}

impl Applet {
    fn new_state(config: &Config) -> State {
        let saved =
            store::path().and_then(|p| store::load(&p, &config.server(), SystemTime::now()));
        State::restore(config.refresh(), saved)
    }

    /// Write the timer when the state changed, and once a minute.
    fn save_timer(&mut self, changed: bool, now: SystemTime) {
        let due = self.saved.is_none_or(|at| {
            now.duration_since(at)
                .is_ok_and(|age| age >= store::SAVE_EVERY)
        });
        if !changed && !due {
            return;
        }
        self.saved = Some(now);
        if let Some(path) = store::path()
            && let Err(error) = store::save(&path, &self.config.server(), &self.state)
        {
            eprintln!("cannot save the timer: {error}");
        }
    }

    fn icon(&self, name: &'static str, severity: Severity) -> widget::icon::Icon {
        let color = color(severity);
        widget::icon::from_name(name)
            .symbolic(true)
            .size(self.core.applet.suggested_size(true).0)
            .icon()
            .class(cosmic::theme::Svg::custom(move |_| {
                cosmic::iced::widget::svg::Style { color: Some(color) }
            }))
    }

    fn poll(&mut self) -> Task<cosmic::Action<Message>> {
        if self.reading {
            return Task::none();
        }
        self.reading = true;
        let config = self.config.clone();
        cosmic::task::future(async move {
            let result = nut::read(&config.host, config.port, &config.ups).await;
            Message::Read(config, result)
        })
    }

    fn poll_watch(&mut self) -> Task<cosmic::Action<Message>> {
        if self.reading_watch || self.config.watch_url.is_empty() {
            return Task::none();
        }
        self.reading_watch = true;
        let url = self.config.watch_url.clone();
        cosmic::task::future(async move {
            let address = url.clone();
            let result = tokio::task::spawn_blocking(move || watch::read(&address))
                .await
                .unwrap_or_else(|_| Err("no answer".into()));
            Message::ReadWatch(url, result)
        })
    }
}

/// A line of the popup that explains itself when the pointer rests on it.
fn row(
    name: &'static str,
    value: impl Into<Element<'static, Message>>,
) -> Element<'static, Message> {
    let explanation = widget::container(widget::text::caption(help(name))).max_width(280.0);
    widget::tooltip(
        widget::settings::item(name, value.into()),
        explanation,
        widget::tooltip::Position::Bottom,
    )
    .delay(Duration::from_millis(300))
    .into()
}

/// The heading of the first section, with the version of the applet at the right.
fn heading_with_version(title: &'static str) -> Element<'static, Message> {
    widget::row::with_capacity(3)
        .push(widget::text::heading(title))
        .push(widget::space::horizontal())
        .push(widget::text::caption(concat!(
            "v",
            env!("CARGO_PKG_VERSION")
        )))
        .align_y(Alignment::Center)
        .into()
}

fn section(heading: impl Into<Element<'static, Message>>, rows: Rows) -> Element<'static, Message> {
    let mut section = widget::settings::section().header(heading);
    for (name, value) in rows {
        section = section.add(row(name, widget::text(value)));
    }
    section.into()
}

fn color(severity: Severity) -> Color {
    let theme = cosmic::theme::active();
    let theme = theme.cosmic();
    match severity {
        Severity::Good => theme.success_color(),
        Severity::Warning => theme.warning_color(),
        Severity::Critical => theme.destructive_color(),
        Severity::Unknown => theme.palette.neutral_6,
    }
    .into()
}

impl cosmic::Application for Applet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(core: cosmic::Core, (): ()) -> (Self, Task<cosmic::Action<Message>>) {
        let mut applet = Self {
            core,
            config: Config::load(),
            ..Self::default()
        };
        applet.state = Self::new_state(&applet.config);
        let task = Task::batch([applet.poll(), applet.poll_watch()]);
        (applet, task)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            time::every(self.config.refresh()).map(|_| Message::Poll),
            time::every(watch::REFRESH).map(|_| Message::PollWatch),
            self.core()
                .watch_config::<Config>(APP_ID)
                .map(|update| Message::UpdateConfig(update.config)),
        ])
    }

    fn update(&mut self, message: Message) -> Task<cosmic::Action<Message>> {
        match message {
            Message::Poll => return self.poll(),
            Message::Read(config, result) => {
                self.reading = false;
                // Drop an answer that belongs to the previous settings.
                if config != self.config {
                    return self.poll();
                }
                let now = SystemTime::now();
                let before = self.state.timer.clone();
                self.state.record(result, now);
                self.save_timer(self.state.timer.changed(&before), now);
            }
            Message::PollWatch => return self.poll_watch(),
            Message::ReadWatch(url, result) => {
                self.reading_watch = false;
                // Drop an answer that belongs to the previous settings.
                if url != self.config.watch_url {
                    return self.poll_watch();
                }
                self.state.record_watch(result, SystemTime::now());
            }
            Message::UpdateConfig(config) => {
                if config != self.config {
                    let source = |c: &Config| (c.host.clone(), c.port, c.ups.clone());
                    if source(&config) != source(&self.config) {
                        self.state = Self::new_state(&config);
                    }
                    self.state.set_refresh(config.refresh());
                    if config.watch_url != self.config.watch_url {
                        self.state.forget_watch();
                    }
                    self.config = config;
                    return Task::batch([self.poll(), self.poll_watch()]);
                }
            }
            Message::TogglePopup => {
                if let Some(id) = self.popup.take() {
                    return destroy_popup(id);
                }
                if let Some(parent) = self.core.main_window_id() {
                    let id = Id::unique();
                    self.popup = Some(id);
                    let mut settings = self
                        .core
                        .applet
                        .get_popup_settings(parent, id, None, None, None);
                    settings.positioner.size_limits = Limits::NONE
                        .min_width(300.0)
                        .max_width(420.0)
                        .min_height(80.0)
                        .max_height(800.0);
                    return get_popup(settings);
                }
            }
            Message::SetRefresh(index) => {
                if let Some(seconds) = REFRESH_CHOICES.get(index) {
                    if let Err(error) = self.config.save_refresh(*seconds) {
                        eprintln!("cannot save the settings: {error}");
                    }
                    self.state.set_refresh(self.config.refresh());
                    return self.poll();
                }
            }
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
            }
        }
        Task::none()
    }

    /// Panel: server icon, then UPS icon with the mains voltage or the charge.
    /// The color of each icon shows the state of that device only.
    fn view(&self) -> Element<'_, Message> {
        let now = SystemTime::now();
        let ups = self.state.ups_severity(&self.config, now);
        let mut label = self.core.applet.text(self.state.ups_label(now));
        if ups != Severity::Good {
            label = label.class(cosmic::theme::Text::Color(color(ups)));
        }
        let content = widget::row::with_capacity(3)
            .push(self.icon(SERVER_ICON, self.state.server_severity(now)))
            .push(self.icon(UPS_ICON, ups))
            .push(label)
            .spacing(6)
            .align_y(Alignment::Center);
        let button = widget::button::custom(content)
            .padding([0, 8])
            .on_press_down(Message::TogglePopup)
            .class(cosmic::theme::Button::AppletIcon);
        self.core.applet.autosize_window(button).into()
    }

    fn view_window(&self, id: Id) -> Element<'_, Message> {
        let now = SystemTime::now();
        let selected = REFRESH_CHOICES
            .iter()
            .position(|s| *s == self.config.refresh_seconds);
        let choices: Vec<String> = REFRESH_CHOICES.iter().map(|s| format!("{s} s")).collect();
        let refresh = widget::dropdown::popup_dropdown(
            choices,
            selected,
            Message::SetRefresh,
            id,
            Message::Surface,
            |message| message,
        );
        let settings = widget::settings::section()
            .title("Settings")
            .add(row("Refresh every", refresh));
        let content = widget::column::with_capacity(3)
            .push(section(
                heading_with_version("Server"),
                self.state.server_rows(now),
            ))
            .push(section(
                widget::text::heading("UPS"),
                self.state.ups_rows(now),
            ))
            .push(settings)
            .spacing(16)
            .padding(12);
        self.core.applet.popup_container(content).into()
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}
