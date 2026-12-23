// SPDX-License-Identifier: AGPL-3.0-only

use std::time::{Duration, SystemTime};

use cosmic::iced::platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::{Alignment, Color, Limits, Subscription, time, window::Id};
use cosmic::prelude::*;
use cosmic::widget;

use crate::config::{APP_ID, Config};
use crate::nut;
use crate::state::{Severity, State};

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

    /// Panel: a dot with the state, then the mains voltage or the charge.
    fn view(&self) -> Element<'_, Message> {
        let now = SystemTime::now();
        let severity = self.state.severity(&self.config, now);
        let dot = self
            .core
            .applet
            .text("\u{25cf}")
            .class(cosmic::theme::Text::Color(color(severity)));
        let mut label = self.core.applet.text(self.state.label(now));
        if severity != Severity::Good {
            label = label.class(cosmic::theme::Text::Color(color(severity)));
        }
        let content = widget::row::with_capacity(2)
            .push(dot)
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
        let mut list = widget::list_column();
        for (name, value) in self.state.rows(SystemTime::now()) {
            list = list.add(widget::settings::item(name, widget::text(value)));
        }
        self.core.applet.popup_container(list).into()
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}
