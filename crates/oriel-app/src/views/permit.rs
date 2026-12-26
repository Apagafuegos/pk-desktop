//! Asks whether a browser may be unlocked, while the vault is open here. A click would be too easy
//! to get by accident, so the user has to prove who they are.

use oriel_services::requests::{AllowBrowser, CancelBiometrics, GetBiometrics, RefuseBrowser};
use oriel_services::{Asking, Proof, Secret, ServiceError, Shortcut};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    Context, Entity, EventEmitter, Role, SharedString, Subscription, Window, div,
};
use oriel_ui::keymap::GoBack;
use oriel_ui::{
    Button, ButtonKind, Checkbox, InputEvent, InputState, Px, TextField, Typeset, icon,
    masked_input, motion, notice, palette, radius, space, typography, u,
};

use super::eye;
use crate::Services;
use crate::texts::{Message, Text, error_text, m, named, t};

/// The user has answered.
pub struct Decided;
impl EventEmitter<Decided> for Permit {}

pub struct Permit {
    services: Services,
    asking: Asking,
    /// The master password, or the PIN that goes with the fingerprint.
    secret: Entity<InputState>,
    is_shown: bool,
    shortcut: Shortcut,
    /// The user has chosen the fingerprint, which wants its PIN first.
    wants_pin: bool,
    trusts: bool,
    is_busy: bool,
    error: Option<SharedString>,
    refusals: usize,
    _enter: Option<Subscription>,
}

impl Permit {
    pub fn new(
        services: Services,
        asking: Asking,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let setup = services.call(GetBiometrics);
        cx.spawn(async move |this, cx| {
            let Ok(setup) = setup.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.shortcut = setup.shortcut;
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            services,
            asking,
            secret: masked_input(window, cx),
            is_shown: false,
            shortcut: Shortcut::Off,
            wants_pin: false,
            trusts: false,
            is_busy: false,
            error: None,
            refusals: 0,
            _enter: None,
        };
        this.renew(window, cx);
        this
    }

    /// What was typed leaves together with its field.
    fn renew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.secret = masked_input(window, cx);
        self.is_shown = false;
        self.secret.update(cx, |it, cx| it.focus(window, cx));
        let field = self.secret.clone();
        self._enter = Some(
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            }),
        );
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secret = Secret::new(self.secret.read(cx).value().to_string());
        if secret.is_empty() {
            return self.secret.update(cx, |it, cx| it.focus(window, cx));
        }
        let proof = if self.wants_pin {
            Proof::Fingerprint { pin: Some(secret) }
        } else {
            Proof::Password(secret)
        };
        self.allow(proof, window, cx);
    }

    fn touch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcut == (Shortcut::On { has_pin: true }) {
            self.wants_pin = true;
            self.error = None;
            return self.renew(window, cx);
        }
        self.allow(Proof::Fingerprint { pin: None }, window, cx);
    }

    fn allow(&mut self, proof: Proof, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        self.is_busy = true;
        self.error = None;
        cx.notify();
        let answer = self.services.call(AllowBrowser {
            asking: self.asking.id.clone(),
            proof,
            trusts: self.trusts,
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                let error = match answer {
                    // The browser may have given up meanwhile.
                    Ok(()) | Err(ServiceError::NotFound) => return cx.emit(Decided),
                    Err(ServiceError::Cancelled) => return cx.notify(),
                    Err(error) => error,
                };
                this.error = Some(match error {
                    ServiceError::AuthenticationFailed if this.wants_pin => {
                        t(Text::BiometricsWrongPin)
                    }
                    error => error_text(error),
                });
                if error == ServiceError::AuthenticationFailed {
                    this.refusals += 1;
                }
                if matches!(
                    error,
                    ServiceError::PasswordNeeded | ServiceError::NoBiometrics
                ) {
                    this.wants_pin = false;
                    this.shortcut = Shortcut::Paused;
                }
                this.renew(window, cx);
            });
        })
        .detach();
    }

    fn refuse(&mut self, cx: &mut Context<Self>) {
        let cancel = self.services.call(CancelBiometrics);
        let refusal = self.services.call(RefuseBrowser(self.asking.id.clone()));
        cx.background_spawn(cancel).detach();
        cx.background_spawn(refusal).detach();
        cx.emit(Decided);
    }
}

impl Render for Permit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let name = &self.asking.browser;
        let is_shown = self.is_shown;
        let show =
            eye("show-permit", is_shown).on_click(cx.listener(move |this, _, window, cx| {
                this.is_shown = !is_shown;
                this.secret
                    .update(cx, |it, cx| it.set_masked(is_shown, window, cx));
                cx.notify();
            }));
        let label = if self.wants_pin {
            t(Text::BiometricsPin)
        } else {
            m(Message::UnlockMasterPassword)
        };
        let field = div().id("permit-field").w_full().child(
            TextField::new(&self.secret, label)
                .disabled(self.is_busy)
                .trailing(show),
        );
        let has_touch = !self.wants_pin && matches!(self.shortcut, Shortcut::On { .. });
        let this = cx.entity().downgrade();
        let trust = Checkbox::new(
            "trust",
            named(Text::BrowsersTrust, name),
            self.trusts,
            move |trusts, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.trusts = trusts;
                    cx.notify();
                });
            },
        );
        let card = div()
            .id("permit")
            .role(Role::Dialog)
            .aria_label(named(Text::AskTitle, name))
            .occlude()
            .flex()
            .flex_col()
            .w_full()
            .max_w(u(Px(400.0)))
            .gap(u(space::X4))
            .p(u(space::X6))
            .rounded(u(radius::XL))
            .border_1()
            .border_color(it.border_divider)
            .bg(it.surface_raised)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(space::X3))
                    .child(icon("action.unlock", it.text_muted))
                    .child(
                        div()
                            .id("permit-title")
                            .role(Role::Heading)
                            .typeset(&typography::HEADING)
                            .flex_1()
                            .min_w_0()
                            .child(named(Text::AskTitle, name)),
                    ),
            )
            .child(motion::shaken(field, self.refusals))
            .children(self.error.clone().map(|it| notice("permit-error", it, cx)))
            .child(trust)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(space::X2))
                    .child(
                        Button::new("allow", m(Message::UnlockAction), ButtonKind::Primary)
                            .disabled(self.is_busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .children(has_touch.then(|| {
                        Button::new("touch", t(Text::BiometricsAction), ButtonKind::Secondary)
                            .disabled(self.is_busy)
                            .on_click(cx.listener(|this, _, window, cx| this.touch(window, cx)))
                    }))
                    .child(
                        Button::new("refuse", t(Text::AskRefuse), ButtonKind::Quiet)
                            .on_click(cx.listener(|this, _, _, cx| this.refuse(cx))),
                    ),
            );
        div()
            .key_context("Workspace")
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.refuse(cx)))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(u(space::X4))
            .bg(it.rail_base.opacity(0.5))
            .child(card)
    }
}
