// SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, SystemTime};

use cosmic::iced::platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::{Alignment, Color, Limits, Subscription, time, window::Id};
use cosmic::prelude::*;
use cosmic::widget;

use crate::config::{APP_ID, Config};
use crate::nut;
use crate::state::{Rows, Severity, State};

const SERVER_ICON: &str = "network-server-symbolic";
const UPS_ICON: &str = "uninterruptible-power-supply-symbolic";
const POLL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Applet {
    core: cosmic::Core,
    popup: Option<Id>,
    config: Config,
    state: State,
    reading: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Poll,
    Read(Config, Result<nut::Vars, nut::Error>),
    UpdateConfig(Config),
    TogglePopup,
    PopupClosed(Id),
}

impl Applet {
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
}

fn section(title: &'static str, rows: Rows) -> Element<'static, Message> {
    let mut section = widget::settings::section().title(title);
    for (name, value) in rows {
        section = section.add(widget::settings::item(name, widget::text(value)));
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
        let task = applet.poll();
        (applet, task)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            time::every(POLL).map(|_| Message::Poll),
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
                self.state.record(result, SystemTime::now());
            }
            Message::UpdateConfig(config) => {
                if config != self.config {
                    self.config = config;
                    self.state = State::default();
                    return self.poll();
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

    fn view_window(&self, _id: Id) -> Element<'_, Message> {
        let now = SystemTime::now();
        let content = widget::column::with_capacity(2)
            .push(section("Server", self.state.server_rows(now)))
            .push(section("UPS", self.state.ups_rows(now)))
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
