//! Which browsers belong to this app, and how a new one gets there.

use oriel_services::requests::{
    CancelPairing, ConfirmPairing, GetInstalled, RemoveBrowser, StartPairing, TrustBrowser,
};
use oriel_services::{Browser, Installed, Pairing, PairingProblem, ServiceError};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{AnyElement, Context, Role, SharedString, Window, div};
use oriel_ui::{
    Button, ButtonKind, Checkbox, MONO, Typeset, notice, palette, radius, space, typography, u,
};

use super::{card, heading};
use crate::Services;
use crate::shared::{Browsers, Shared};
use crate::texts::{Text, date, error_text, named, t};

pub struct BrowsersCard {
    services: Services,
    browsers: oriel_ui::gpui::Entity<Browsers>,
    installed: Vec<Installed>,
    /// The browser that the user wants to disconnect.
    removing: Option<String>,
    error: Option<SharedString>,
}

impl BrowsersCard {
    pub fn new(services: Services, cx: &mut Context<Self>) -> Self {
        let browsers = Shared::of(&services, cx).browsers;
        cx.observe(&browsers, |_, _, cx| cx.notify()).detach();
        let installed = services.call(GetInstalled);
        cx.spawn(async move |this, cx| {
            let Ok(installed) = installed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.installed = installed;
                cx.notify();
            });
        })
        .detach();
        Self {
            services,
            browsers,
            installed: Vec::new(),
            removing: None,
            error: None,
        }
    }

    /// Asks, and shows what went wrong. The rest comes as a new state.
    fn ask<T: 'static>(
        &mut self,
        answer: impl Future<Output = Result<T, ServiceError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Err(error) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.error = Some(match error {
                    // Without the relay, browsers have nobody to talk to.
                    ServiceError::NotFound => t(Text::BrowsersReinstall),
                    error => error_text(error),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn browser(&self, at: usize, it: &Browser, cx: &mut Context<Self>) -> AnyElement {
        let color = palette(cx).text_muted;
        let (services, id) = (self.services.clone(), it.id.clone());
        let this = cx.entity().downgrade();
        let trust = Checkbox::new(
            ("trust", at),
            named(Text::BrowsersTrust, &it.name),
            it.is_trusted,
            move |is_trusted, _, cx| {
                let answer = services.call(TrustBrowser {
                    id: id.clone(),
                    is_trusted,
                });
                let _ = this.update(cx, |this, cx| this.ask(answer, cx));
            },
        );
        let state = if it.is_connected {
            t(Text::BrowsersConnected)
        } else {
            named(Text::BrowsersLastUsed, &date(it.used_at))
        };
        let id = it.id.clone();
        let remove = named(Text::BrowsersRemove, &it.name);
        let is_removing = self.removing.as_ref() == Some(&it.id);
        div()
            .flex()
            .flex_col()
            .gap(u(space::X2))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(space::X3))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .typeset(&typography::BODY_STRONG)
                                    .child(it.name.clone()),
                            )
                            .child(
                                div()
                                    .typeset(&typography::CAPTION)
                                    .text_color(color)
                                    .child(state),
                            ),
                    )
                    .when(!is_removing, |this| {
                        let id = id.clone();
                        this.child(
                            Button::new(
                                ("remove", at),
                                t(Text::BrowsersDisconnect),
                                ButtonKind::Quiet,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.removing = Some(id.clone());
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            )
            .when(!is_removing, |this| this.child(trust))
            .when(is_removing, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(u(space::X2))
                        .child(
                            Button::new(("really", at), remove, ButtonKind::Danger).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let answer = this.services.call(RemoveBrowser(id.clone()));
                                    this.removing = None;
                                    this.ask(answer, cx);
                                }),
                            ),
                        )
                        .child(
                            Button::new(
                                ("keep", at),
                                crate::texts::m(crate::texts::Message::ActionCancel),
                                ButtonKind::Quiet,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.removing = None;
                                cx.notify();
                            })),
                        ),
                )
            })
            .into_any_element()
    }

    fn cancel(id: &'static str, label: SharedString, cx: &Context<Self>) -> Button {
        let kind = if id == "cancel-pairing" {
            ButtonKind::Secondary
        } else {
            ButtonKind::Quiet
        };
        Button::new(id, label, kind).on_click(cx.listener(|this, _, _, cx| {
            let answer = this.services.call(CancelPairing);
            this.ask(answer, cx);
        }))
    }

    fn pairing(&self, pairing: &Pairing, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let it = palette(cx);
        let say = |text: SharedString| {
            div()
                .typeset(&typography::BODY)
                .child(text)
                .into_any_element()
        };
        let cancel = |cx: &Context<Self>| {
            let label = crate::texts::m(crate::texts::Message::ActionCancel);
            div()
                .flex()
                .child(Self::cancel("cancel-pairing", label, cx))
                .into_any_element()
        };
        match pairing {
            Pairing::Waiting => vec![say(t(Text::BrowsersWaiting)), cancel(cx)],
            Pairing::Comparing {
                words,
                browser,
                is_confirmed,
            } => {
                let words = words.iter().map(|word| {
                    div()
                        .px(u(space::X3))
                        .py(u(space::X1))
                        .rounded(u(radius::MD))
                        .bg(it.surface_subtle)
                        .font_family(MONO)
                        .child(*word)
                });
                let words = div()
                    .id("words")
                    .flex()
                    .flex_wrap()
                    .gap(u(space::X2))
                    .children(words)
                    .into_any_element();
                if *is_confirmed {
                    let other = say(named(Text::BrowsersOther, browser));
                    return vec![words, other, cancel(cx)];
                }
                let buttons = div()
                    .flex()
                    .flex_wrap()
                    .gap(u(space::X2))
                    .child(
                        Button::new("same", t(Text::BrowsersSame), ButtonKind::Primary).on_click(
                            cx.listener(|this, _, _, cx| {
                                let answer = this.services.call(ConfirmPairing);
                                this.ask(answer, cx);
                            }),
                        ),
                    )
                    .child(Self::cancel("different", t(Text::BrowsersDifferent), cx));
                let question = say(named(Text::BrowsersCompare, browser));
                vec![question, words, buttons.into_any_element()]
            }
            Pairing::Ended(problem) => {
                let text = t(match problem {
                    PairingProblem::Expired => Text::BrowsersExpired,
                    PairingProblem::Failed => Text::BrowsersFailed,
                });
                vec![
                    notice("pairing-ended", text, cx).into_any_element(),
                    self.connect(cx),
                ]
            }
        }
    }

    fn connect(&self, cx: &Context<Self>) -> AnyElement {
        let button = Button::new(
            "connect-browser",
            t(Text::BrowsersConnect),
            if self.browsers.read(cx).state.browsers.is_empty() {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            },
        );
        let button = button.on_click(cx.listener(|this, _, _, cx| {
            let answer = this.services.call(StartPairing);
            this.ask(answer, cx);
        }));
        div().flex().child(button).into_any_element()
    }
}

impl Render for BrowsersCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let state = self.browsers.read(cx).state.clone();
        let paired: Vec<_> = state
            .browsers
            .iter()
            .enumerate()
            .map(|(at, it)| self.browser(at, it, cx))
            .collect();
        let rest = match (&state.problem, &state.pairing) {
            (Some(_), _) => {
                vec![notice("bridge-problem", t(Text::BrowsersProblem), cx).into_any_element()]
            }
            (None, Some(pairing)) => self.pairing(pairing, cx),
            (None, None) => vec![self.connect(cx)],
        };
        let boxed = self.installed.iter().filter(|it| it.is_boxed);
        let boxed = boxed.map(|browser| {
            div()
                .typeset(&typography::CAPTION)
                .text_color(it.text_muted)
                .child(named(Text::BrowsersBoxed, browser.name))
        });
        card(cx)
            .id("browsers")
            .role(Role::Group)
            .child(heading(
                "browsers-title",
                "action.fill",
                t(Text::BrowsersTitle),
                None,
                cx,
            ))
            .children(paired)
            .children(rest)
            .children(
                self.error
                    .clone()
                    .map(|it| notice("browsers-error", it, cx)),
            )
            .children(boxed)
    }
}
