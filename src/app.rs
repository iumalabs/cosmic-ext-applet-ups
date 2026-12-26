// SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, SystemTime};

use cosmic::iced::platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::{Alignment, Color, Limits, Subscription, time, window::Id};
use cosmic::prelude::*;
use cosmic::widget;

use crate::config::{APP_ID, Config, REFRESH_CHOICES};
use crate::form::{Field, Form};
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
    /// The settings page is open.
    form: Option<Form>,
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
    OpenSettings,
    CloseSettings,
    Edit(Field, String),
    SaveSettings,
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
        if self.reading || !self.config.is_set_up() {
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
        if self.reading_watch || self.config.watch_url.is_empty() || !self.config.is_set_up() {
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

    fn apply(&mut self, config: Config) -> Task<cosmic::Action<Message>> {
        let source = |c: &Config| (c.host.clone(), c.port, c.ups.clone());
        if source(&config) != source(&self.config) {
            self.state = Self::new_state(&config);
        }
        self.state.set_refresh(config.refresh());
        if config.watch_url != self.config.watch_url {
            self.state.forget_watch();
        }
        self.config = config;
        Task::batch([self.poll(), self.poll_watch()])
    }

    /// Closing the popup must not lose what was typed: a click on another window closes it too.
    fn forget_unchanged_form(&mut self) {
        if self.form == Some(Form::new(&self.config)) {
            self.form = None;
        }
    }

    /// Save the form and go back to the values, or say what is wrong.
    fn save_settings(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(form) = &mut self.form else {
            return Task::none();
        };
        let config = match form.check(&self.config) {
            Ok(config) => config,
            Err(problem) => {
                form.problem = Some(problem.into());
                return Task::none();
            }
        };
        let token = form.new_token().map(watch::save_token);
        if let Some(Err(error)) = token {
            form.problem = Some(format!("Cannot save the token: {error}"));
            return Task::none();
        }
        if let Err(error) = config.save() {
            form.problem = Some(format!("Cannot save the settings: {error}"));
            return Task::none();
        }
        self.form = None;
        if token.is_some() {
            self.state.forget_watch();
        }
        self.apply(config)
    }

    fn main_page(&self) -> Element<'_, Message> {
        let gear = widget::button::icon(widget::icon::from_name("emblem-system-symbolic"))
            .extra_small()
            .on_press(Message::OpenSettings);
        if !self.config.is_set_up() {
            return widget::column::with_capacity(3)
                .push(heading(widget::text::heading("Not set up"), gear))
                .push(widget::text(
                    "The applet reads a UPS from a NUT server. Enter its address in the settings.",
                ))
                .push(widget::button::suggested("Open settings").on_press(Message::OpenSettings))
                .spacing(16)
                .into();
        }
        let now = SystemTime::now();
        widget::column::with_capacity(2)
            .push(section(
                heading(widget::text::heading("Server"), gear),
                self.state.server_rows(now),
            ))
            .push(section(
                widget::text::heading("UPS"),
                self.state.ups_rows(now),
            ))
            .spacing(16)
            .into()
    }

    fn settings_page<'a>(&'a self, form: &'a Form, id: Id) -> Element<'a, Message> {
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
        let input = |name, placeholder: &'static str, value: &'a str, field| {
            let input = widget::text_input(placeholder, value)
                .on_input(move |text| Message::Edit(field, text))
                .on_submit(|_| Message::SaveSettings)
                .width(INPUT_WIDTH);
            row(name, input)
        };
        let saved = if watch::has_token() {
            "Saved"
        } else {
            "Not set"
        };
        let token = widget::text_input(saved, form.token.as_str())
            .password()
            .on_input(|text| Message::Edit(Field::Token, text))
            .on_submit(|_| Message::SaveSettings)
            .width(INPUT_WIDTH);
        let title = widget::row::with_capacity(2)
            .push(
                widget::button::icon(widget::icon::from_name("go-previous-symbolic"))
                    .extra_small()
                    .on_press(Message::CloseSettings),
            )
            .push(widget::text::heading("Settings"))
            .spacing(8)
            .align_y(Alignment::Center);
        let version = widget::text::caption(concat!("v", env!("CARGO_PKG_VERSION")));
        let nut = widget::settings::section()
            .header(heading(title, version))
            .add(input("NUT server", "Not set", &form.host, Field::Host))
            .add(input("Port", "3493", &form.port, Field::Port))
            .add(input("UPS name", "ups", &form.ups, Field::Ups))
            .add(row("Refresh every", refresh));
        let warnings = widget::settings::section()
            .title("Warnings")
            .add(input(
                "Voltage margin",
                "10",
                &form.voltage_margin,
                Field::VoltageMargin,
            ))
            .add(input(
                "Charge margin",
                "10",
                &form.charge_margin,
                Field::ChargeMargin,
            ));
        let server_watch = widget::settings::section()
            .title("server-watch")
            .add(input(
                "Report address",
                "Not used",
                &form.watch_url,
                Field::WatchUrl,
            ))
            .add(row("Read token", token));
        let problem = form.problem.as_deref().map(|problem| {
            widget::text(problem).class(cosmic::theme::Text::Color(color(Severity::Critical)))
        });
        let save = widget::row::with_capacity(2)
            .push(widget::space::horizontal())
            .push(widget::button::suggested("Save").on_press(Message::SaveSettings));
        widget::column::with_capacity(5)
            .push(nut)
            .push(warnings)
            .push(server_watch)
            .push_maybe(problem)
            .push(save)
            .spacing(16)
            .into()
    }
}

/// Width of the text fields on the settings page.
const INPUT_WIDTH: f32 = 160.0;

/// A line of the popup that explains itself when the pointer rests on it.
fn row<'a>(name: &'static str, value: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let explanation = widget::container(widget::text::caption(help(name))).max_width(280.0);
    widget::tooltip(
        widget::settings::item(name, value.into()),
        explanation,
        widget::tooltip::Position::Bottom,
    )
    .delay(Duration::from_millis(300))
    .into()
}

/// The first line of a page, with something at the right end.
fn heading<'a>(
    title: impl Into<Element<'a, Message>>,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    widget::row::with_capacity(3)
        .push(title)
        .push(widget::space::horizontal())
        .push(end)
        .align_y(Alignment::Center)
        .into()
}

fn section<'a>(heading: impl Into<Element<'a, Message>>, rows: Rows) -> Element<'a, Message> {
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
                    return self.apply(config);
                }
            }
            Message::OpenSettings => self.form = Some(Form::new(&self.config)),
            Message::CloseSettings => self.form = None,
            Message::Edit(field, text) => {
                if let Some(form) = &mut self.form {
                    form.edit(field, text);
                }
            }
            Message::SaveSettings => return self.save_settings(),
            Message::TogglePopup => {
                if let Some(id) = self.popup.take() {
                    self.forget_unchanged_form();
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
                    self.forget_unchanged_form();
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
        let page = match &self.form {
            Some(form) => self.settings_page(form, id),
            None => self.main_page(),
        };
        let content = widget::container(page).padding(12);
        self.core.applet.popup_container(content).into()
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}
