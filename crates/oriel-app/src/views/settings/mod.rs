//! Whose vault it is, and what the user can decide.

mod browsers;
mod quick;

use oriel_services::requests::{GetState, TurnOffBiometrics, TurnOnBiometrics};
use oriel_services::{
    AccountState, Availability, BiometricSetup, MIN_PIN, Secret, ServiceError, Shortcut,
};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Role, SharedString, Subscription, Window,
    div,
};
use oriel_ui::{
    Button, ButtonKind, InputEvent, InputState, Px, TextField, Typeset, icon, masked_input, notice,
    palette, radius, space, typography, u,
};

use self::browsers::BrowsersCard;
use self::quick::QuickCard;
use super::eye;
use crate::Services;
use crate::texts::{Message, Text, count, error_text, m, t};
use crate::windows::windows;

const WIDTH: f32 = 440.0;

/// The setup is no longer as it was.
pub struct Changed;
impl EventEmitter<Changed> for Settings {}

pub struct Settings {
    services: Services,
    setup: BiometricSetup,
    /// The email address and the server.
    account: Option<(String, String)>,
    pin: Entity<InputState>,
    password: Entity<InputState>,
    /// What is in the two fields.
    is_shown: bool,
    is_busy: bool,
    error: Option<SharedString>,
    browsers: Entity<BrowsersCard>,
    /// Not without windows, as in a test.
    quick: Option<Entity<QuickCard>>,
    _enter: Vec<Subscription>,
}

impl Settings {
    pub fn new(
        services: Services,
        setup: BiometricSetup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let browsers = cx.new(|cx| BrowsersCard::new(services.clone(), cx));
        let quick = windows(cx);
        let quick = quick.map(|it| cx.new(|cx| QuickCard::new(&services, it, cx)));
        let mut this = Self {
            browsers,
            quick,
            services,
            setup,
            account: None,
            pin: masked_input(window, cx),
            password: masked_input(window, cx),
            is_shown: false,
            is_busy: false,
            error: None,
            _enter: Vec::new(),
        };
        this.listen(window, cx);
        let state = this.services.call(GetState);
        cx.spawn(async move |this, cx| {
            let Ok(AccountState::Unlocked { server, email, .. }) = state.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.account = Some((email, server));
                cx.notify();
            });
        })
        .detach();
        this
    }

    /// Whether this computer has anything to do with fingerprints.
    fn has_fingerprint(&self) -> bool {
        let none = [Availability::Unsupported, Availability::NoReader];
        self.setup.shortcut != Shortcut::Off || !none.contains(&self.setup.availability)
    }

    fn account(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (email, server) = self.account.as_ref()?;
        let color = palette(cx).text_muted;
        let row = |label: Text, value: &str| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .typeset(&typography::LABEL)
                        .text_color(color)
                        .child(t(label)),
                )
                .child(div().typeset(&typography::BODY).child(value.to_owned()))
        };
        let server = server.strip_prefix("https://").unwrap_or(server);
        let rows = [
            row(Text::SetupEmail, email),
            row(Text::SetupServer, server.trim_end_matches('/')),
        ];
        Some(card(cx).children(rows))
    }

    /// The user comes from the offer and wants to turn it on.
    pub fn start(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.pin.update(cx, |it, cx| it.focus(window, cx));
    }

    pub fn set_setup(&mut self, setup: BiometricSetup, cx: &mut Context<Self>) {
        self.setup = setup;
        cx.notify();
    }

    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._enter = [&self.pin, &self.password]
            .map(Entity::clone)
            .into_iter()
            .map(|field| {
                cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.turn_on(window, cx);
                    }
                })
            })
            .collect();
    }

    pub fn turn_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        let text = |field: &Entity<InputState>| {
            let text = Secret::new(field.read(cx).value().to_string());
            (!text.is_empty()).then_some(text)
        };
        let (pin, password) = (text(&self.pin), text(&self.password));
        if self.setup.needs_password && password.is_none() {
            return self.password.update(cx, |it, cx| it.focus(window, cx));
        }
        if pin.as_ref().is_some_and(|it| it.chars().count() < MIN_PIN) {
            self.error = Some(count(Text::BiometricsPinShort, MIN_PIN));
            cx.notify();
            return self.pin.update(cx, |it, cx| it.focus(window, cx));
        }
        let answer = self.services.call(TurnOnBiometrics { password, pin });
        self.is_busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                this.error = match answer {
                    Ok(()) => {
                        this.pin = masked_input(window, cx);
                        this.forget_password(window, cx);
                        this.is_shown = false;
                        None
                    }
                    Err(error @ ServiceError::AuthenticationFailed) => {
                        this.forget_password(window, cx);
                        this.password.update(cx, |it, cx| it.focus(window, cx));
                        Some(error_text(error))
                    }
                    Err(ServiceError::Cancelled) => None,
                    // Too much time has passed since the password.
                    Err(ServiceError::ConfirmationNeeded) => {
                        this.setup.needs_password = true;
                        None
                    }
                    Err(error) => Some(error_text(error)),
                };
                cx.emit(Changed);
                cx.notify();
            });
        })
        .detach();
    }

    fn forget_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password = masked_input(window, cx);
        self.password
            .update(cx, |it, cx| it.set_masked(!self.is_shown, window, cx));
        self.listen(window, cx);
    }

    fn field(
        &self,
        id: &'static str,
        state: &Entity<InputState>,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_shown = self.is_shown;
        let show = eye(id, is_shown).on_click(cx.listener(move |this, _, window, cx| {
            this.is_shown = !is_shown;
            for field in [&this.pin, &this.password] {
                field.update(cx, |it, cx| it.set_masked(is_shown, window, cx));
            }
            cx.notify();
        }));
        TextField::new(state, label)
            .disabled(self.is_busy)
            .trailing(show)
            .into_any_element()
    }

    fn turn_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.services.call(TurnOffBiometrics);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.error = answer.err().map(error_text);
                cx.emit(Changed);
                cx.notify();
            });
        })
        .detach();
    }

    /// Why the user cannot turn it on.
    fn obstacle(&self) -> Option<SharedString> {
        let text = match self.setup.availability {
            Availability::Ready | Availability::Unsupported | Availability::NoReader => {
                return None;
            }
            Availability::NotEnrolled => Text::BiometricsNotEnrolled,
            Availability::NotInstalled => Text::BiometricsNotInstalled,
            Availability::NoKeyring => Text::BiometricsNoKeyring,
        };
        Some(t(text))
    }

    fn body(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let it = palette(cx);
        let small = |text: SharedString| {
            div()
                .typeset(&typography::BODY)
                .text_color(it.text_muted)
                .child(text)
                .into_any_element()
        };
        if self.setup.shortcut != Shortcut::Off {
            return vec![
                Button::new(
                    "turn-off",
                    t(Text::BiometricsTurnOff),
                    ButtonKind::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.turn_off(window, cx)))
                .into_any_element(),
            ];
        }
        if let Some(obstacle) = self.obstacle() {
            return vec![small(obstacle)];
        }
        let mut body = Vec::new();
        if self.setup.is_weak {
            // Everybody should read this one.
            body.push(div().child(t(Text::BiometricsWeak)).into_any_element());
            let label = count(Text::BiometricsPinField, MIN_PIN);
            body.push(self.field("show-pin", &self.pin, label, cx));
        }
        if self.setup.needs_password {
            let label = m(Message::UnlockMasterPassword);
            body.push(self.field("show-password", &self.password, label, cx));
        }
        body.extend(
            self.error
                .clone()
                .map(|it| notice("settings-error", it, cx).into_any_element()),
        );
        let label = if self.is_busy {
            t(Text::BiometricsWaiting)
        } else {
            t(Text::BiometricsTurnOn)
        };
        body.push(
            Button::new("turn-on", label, ButtonKind::Primary)
                .disabled(self.is_busy)
                .on_click(cx.listener(|this, _, window, cx| this.turn_on(window, cx)))
                .into_any_element(),
        );
        body
    }
}

/// What a card is about, and how it stands with it.
fn heading(
    id: &'static str,
    image: &'static str,
    title: SharedString,
    state: Option<SharedString>,
    cx: &App,
) -> Div {
    let color = palette(cx).text_muted;
    div()
        .flex()
        .items_center()
        .gap(u(space::X3))
        .child(icon(image, color))
        .child(
            div()
                .id(id)
                .role(Role::Heading)
                .typeset(&typography::TITLE)
                .flex_1()
                .min_w_0()
                .child(title),
        )
        .children(state.map(|state| {
            div()
                .typeset(&typography::LABEL)
                .text_color(color)
                .child(state)
        }))
}

fn card(cx: &App) -> Div {
    let it = palette(cx);
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(u(Px(WIDTH)))
        .gap(u(space::X4))
        .p(u(space::X4))
        .rounded(u(radius::XL))
        .border_1()
        .border_color(it.border_divider)
        .bg(it.surface_raised)
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match self.setup.shortcut {
            Shortcut::Off => Some(t(Text::BiometricsOff)),
            Shortcut::On { has_pin: true } => Some(t(Text::BiometricsOnPin)),
            Shortcut::On { has_pin: false } if self.setup.is_weak => {
                Some(t(Text::BiometricsOnNoPin))
            }
            // The button to turn it off says the rest.
            Shortcut::On { has_pin: false } | Shortcut::Paused => None,
        };
        let section = card(cx)
            .child(heading(
                "fingerprint",
                "action.biometricFingerprint",
                t(Text::BiometricsAction),
                state,
                cx,
            ))
            .children(self.body(cx));
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(u(space::X6))
            .p(u(space::X6))
            .child(
                div()
                    .id("settings-title")
                    .role(Role::Heading)
                    .typeset(&typography::HEADING)
                    .child(t(Text::AppSettings)),
            )
            .children(self.account(cx))
            .when(self.has_fingerprint(), |this| this.child(section))
            .child(self.browsers.clone())
            .children(self.quick.clone())
    }
}
