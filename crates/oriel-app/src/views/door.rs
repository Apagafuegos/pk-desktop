//! What stands between the user and the vault: unlocking it, signing in, and creating an account.

use std::time::Duration;

use oriel_services::requests::{
    CancelBiometrics, CancelSignIn, RefuseBrowser, Register, SecondFactor, SignIn, Unlock,
    UnlockWithBiometrics, seconds_until,
};
use oriel_services::{Asking, Method, Secret, ServiceError, Shortcut, SignInStep};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, Context, Entity, Focusable, Role, SharedString, Subscription, Window, div, px,
};
use oriel_ui::{
    Button, ButtonKind, Checkbox, InputEvent, InputState, Moves, TextField, Typeset, mark,
    masked_input, motion, notice, palette, space, text_input, typography, u,
};

use super::eye;
use crate::Services;
use crate::texts::{Message, Text, error_text, m, named, seconds, t};

/// From here on there is room for the side with the logo.
pub const WIDE: f32 = 820.0;
/// How wide that side is, and the logo on it.
pub const SIDE: f32 = 360.0;
pub const MARK: f32 = 168.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// This device knows the account.
    Unlock,
    SignIn,
    Register,
    SecondFactor(Method),
    /// Goes with the fingerprint, if the user wanted one.
    Pin,
}

pub struct Door {
    services: Services,
    step: Step,
    server: Entity<InputState>,
    email: Entity<InputState>,
    password: Entity<InputState>,
    repeated: Entity<InputState>,
    code: Entity<InputState>,
    is_password_shown: bool,
    is_busy: bool,
    /// Whether the vault opens with a fingerprint, too.
    shortcut: Shortcut,
    /// The system asks for the fingerprint. The password works meanwhile.
    is_asking: bool,
    /// A browser that is unlocked together with the vault.
    asking: Option<Asking>,
    /// The user can leave that browser locked.
    unlocks_too: bool,
    error: Option<SharedString>,
    /// How often something was wrong.
    refusals: usize,
    /// When the next password is accepted.
    retry_at: Option<i64>,
    /// Goes up when the user leaves a step, so that an answer to it no longer counts.
    visit: u64,
    _enter: Vec<Subscription>,
}

/// How the door opens. The vault itself says when it is open, with an event.
pub enum Start {
    Unlock {
        email: String,
        retry_at: Option<i64>,
        shortcut: Shortcut,
        /// Asks for the fingerprint at once. Only when the user has just started the app, because
        /// after locking, the question would come while nobody is there.
        asks: bool,
    },
    /// With the server and email of the last account, if there was one.
    SignIn(Option<(String, String)>),
}

impl Door {
    pub fn new(
        services: Services,
        start: Start,
        error: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            services,
            step: Step::SignIn,
            server: text_input(window, cx),
            email: text_input(window, cx),
            password: masked_input(window, cx),
            repeated: masked_input(window, cx),
            code: text_input(window, cx),
            is_password_shown: false,
            is_busy: false,
            shortcut: Shortcut::Off,
            is_asking: false,
            asking: None,
            unlocks_too: true,
            error,
            refusals: 0,
            retry_at: None,
            visit: 0,
            _enter: Vec::new(),
        };
        let set = |field: &Entity<InputState>, text: String, window: &mut Window, cx: &mut _| {
            field.update(cx, |it, cx| it.set_value(text, window, cx));
        };
        let mut starts_asking = false;
        match start {
            Start::Unlock {
                email,
                retry_at,
                shortcut,
                asks,
            } => {
                this.step = Step::Unlock;
                this.shortcut = shortcut;
                starts_asking = asks && matches!(shortcut, Shortcut::On { .. });
                set(&this.email, email, window, cx);
                this.wait_until(retry_at, cx);
            }
            Start::SignIn(Some((server, email))) => {
                set(&this.server, server, window, cx);
                set(&this.email, email, window, cx);
            }
            Start::SignIn(None) => {}
        }
        this.server.update(cx, |it, cx| {
            it.set_placeholder("https://vault.example.com", window, cx);
        });
        this.listen(window, cx);
        this.focus_first(window, cx);
        if starts_asking {
            this.touch(window, cx);
        }
        this
    }

    pub fn set_asking(&mut self, asking: Option<Asking>, cx: &mut Context<Self>) {
        let is_same = asking.as_ref().map(|it| &it.id) == self.asking.as_ref().map(|it| &it.id);
        if !is_same {
            self.unlocks_too = true;
        }
        self.asking = asking;
        cx.notify();
    }

    /// Tells the browser no, if the user wants it to stay locked. Comes before unlocking, which
    /// would answer yes.
    fn refusal(&self) -> impl Future<Output = ()> + use<> {
        let refused = self.asking.as_ref().filter(|_| !self.unlocks_too);
        let refusal = refused.map(|it| RefuseBrowser(it.id.clone()));
        let services = self.services.clone();
        async move {
            if let Some(refusal) = refusal {
                // It may have given up already.
                let _ = services.call(refusal).await;
            }
        }
    }

    /// Who else is unlocked.
    fn companion(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let asking = self.asking.as_ref()?;
        if !matches!(self.step, Step::Unlock | Step::Pin) {
            return None;
        }
        let this = cx.entity().downgrade();
        let too = Checkbox::new(
            "too",
            named(Text::AskToo, &asking.browser),
            self.unlocks_too,
            move |unlocks_too, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.is_busy {
                        return;
                    }
                    this.unlocks_too = unlocks_too;
                    if this.is_asking {
                        // The finger may already be on its way.
                        cx.background_spawn(this.refusal()).detach();
                    }
                    cx.notify();
                });
            },
        );
        Some(too.into_any_element())
    }

    fn fields(&self) -> [&Entity<InputState>; 5] {
        [
            &self.server,
            &self.email,
            &self.password,
            &self.repeated,
            &self.code,
        ]
    }

    /// The fields of the current step, in their order.
    fn visible(&self) -> Vec<Entity<InputState>> {
        let [server, email, password, repeated, code] = self.fields().map(Entity::clone);
        match self.step {
            Step::Unlock => vec![password],
            Step::SignIn => vec![server, email, password],
            Step::Register => vec![server, email, password, repeated],
            Step::SecondFactor(_) | Step::Pin => vec![code],
        }
    }

    /// The enter key goes to the next empty field, and then does what the button does.
    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._enter = self
            .fields()
            .map(Entity::clone)
            .into_iter()
            .map(|field| {
                cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        if !this.focus_first(window, cx) {
                            this.submit(window, cx);
                        }
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                })
            })
            .collect();
    }

    /// Focuses the first field without text. Returns whether there was one.
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let visible = self.visible();
        let empty = visible.iter().find(|it| it.read(cx).value().is_empty());
        if let Some(field) = empty {
            field.update(cx, |it, cx| it.focus(window, cx));
        }
        empty.is_some()
    }

    /// Passwords and codes leave together with the fields that held them.
    fn forget_secrets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password = masked_input(window, cx);
        self.repeated = masked_input(window, cx);
        self.code = if self.step == Step::Pin {
            masked_input(window, cx)
        } else {
            text_input(window, cx)
        };
        self.is_password_shown = false;
        self.listen(window, cx);
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.step, Step::SecondFactor(_)) && !matches!(step, Step::SecondFactor(_)) {
            cx.background_spawn(self.services.call(CancelSignIn))
                .detach();
        }
        if self.is_asking {
            cx.background_spawn(self.services.call(CancelBiometrics))
                .detach();
        }
        self.step = step;
        self.visit += 1;
        self.is_busy = false;
        self.is_asking = false;
        self.error = None;
        self.retry_at = None;
        self.forget_secrets(window, cx);
        self.focus_first(window, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn go_register(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Step::Register, window, cx);
    }

    fn wait_until(&mut self, retry_at: Option<i64>, cx: &mut Context<Self>) {
        self.retry_at = retry_at;
        let Some(retry_at) = retry_at else { return };
        cx.spawn(async move |this, cx| {
            loop {
                let left = seconds_until(retry_at);
                let updated = this.update(cx, |this, cx| {
                    if left == 0 && this.retry_at == Some(retry_at) {
                        this.retry_at = None;
                        this.error = None;
                    }
                    cx.notify();
                });
                if left == 0 || updated.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
            }
        })
        .detach();
    }

    /// What is missing before the server is asked.
    fn problem(&self, cx: &Context<Self>) -> Option<SharedString> {
        let text = |field: &Entity<InputState>| field.read(cx).value();
        if !matches!(self.step, Step::SignIn | Step::Register) {
            return None;
        }
        if !text(&self.email).contains('@') {
            return Some(t(Text::AccountEmailNeeded));
        }
        let is_different = text(&self.password) != text(&self.repeated);
        (self.step == Step::Register && is_different).then(|| t(Text::AccountMismatch))
    }

    /// Asks for the PIN if there is one, and then lets the system ask for the fingerprint.
    pub fn touch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Shortcut::On { has_pin } = self.shortcut else {
            return;
        };
        if self.is_asking || self.is_busy {
            return;
        }
        if has_pin && self.step != Step::Pin {
            return self.go(Step::Pin, window, cx);
        }
        let pin = Secret::new(self.code.read(cx).value().to_string());
        let pin = has_pin.then_some(pin);
        let refusal = self.refusal();
        let services = self.services.clone();
        let answer = async move {
            refusal.await;
            services.call(UnlockWithBiometrics { pin }).await
        };
        self.is_asking = true;
        self.error = None;
        cx.notify();
        let visit = self.visit;
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.visit != visit {
                    return;
                }
                this.is_asking = false;
                cx.notify();
                let error = match answer {
                    // The shell shows the vault.
                    Ok(()) => return this.forget_secrets(window, cx),
                    // Also when the password was faster.
                    Err(ServiceError::Cancelled) => return,
                    Err(ServiceError::AuthenticationFailed) => {
                        this.refusals += 1;
                        this.forget_secrets(window, cx);
                        this.focus_first(window, cx);
                        t(Text::BiometricsWrongPin)
                    }
                    Err(ServiceError::PasswordNeeded) => {
                        this.shortcut = Shortcut::Paused;
                        this.go(Step::Unlock, window, cx);
                        return;
                    }
                    Err(error) => {
                        if this.step == Step::Pin && error == ServiceError::NoBiometrics {
                            this.go(Step::Unlock, window, cx);
                        }
                        error_text(error)
                    }
                };
                this.error = Some(error);
            });
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy || self.retry_at.is_some() || self.focus_first(window, cx) {
            return;
        }
        if self.step == Step::Pin {
            return self.touch(window, cx);
        }
        self.error = self.problem(cx);
        cx.notify();
        if self.error.is_some() {
            return;
        }
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let secret = |field: &Entity<InputState>| Secret::new(field.read(cx).value().to_string());
        let (server, email) = (text(&self.server), text(&self.email));
        let password = secret(&self.password);
        let services = self.services.clone();
        let step = self.step;
        let code = secret(&self.code);
        let refusal = self.refusal();
        let answer = async move {
            match step {
                Step::Unlock => {
                    refusal.await;
                    let done = services.call(Unlock { password }).await;
                    done.map(|()| SignInStep::Done)
                }
                Step::SignIn => {
                    services
                        .call(SignIn {
                            server,
                            email,
                            password,
                        })
                        .await
                }
                Step::Register => {
                    services
                        .call(Register {
                            server,
                            email,
                            password,
                        })
                        .await
                }
                // The fingerprint goes its own way.
                Step::Pin => Err(ServiceError::Cancelled),
                Step::SecondFactor(method) => {
                    let done = services.call(SecondFactor { method, code }).await;
                    done.map(|()| SignInStep::Done)
                }
            }
        };
        self.is_busy = true;
        let visit = self.visit;
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.visit == visit {
                    this.finish(answer, window, cx);
                }
            });
        })
        .detach();
    }

    fn finish(
        &mut self,
        answer: Result<SignInStep, ServiceError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_busy = false;
        cx.notify();
        let error = match answer {
            // The shell shows the vault as soon as it hears that it is open.
            Ok(SignInStep::Done) => return self.forget_secrets(window, cx),
            Ok(SignInStep::SecondFactor) => {
                return self.go(Step::SecondFactor(Method::App), window, cx);
            }
            Err(error) => error,
        };
        let text = match (self.step, error) {
            (Step::SignIn, ServiceError::AuthenticationFailed) => t(Text::SetupWrongPassword),
            (Step::SecondFactor(_), ServiceError::AuthenticationFailed) => t(Text::SetupWrongCode),
            (Step::SecondFactor(_), ServiceError::SignInNeeded) => {
                self.go(Step::SignIn, window, cx);
                t(Text::SetupExpired)
            }
            _ => error_text(error),
        };
        self.error = Some(text);
        match error {
            ServiceError::TooManyAttempts { retry_at } => self.wait_until(retry_at, cx),
            ServiceError::AuthenticationFailed => {
                self.refusals += 1;
                self.forget_secrets(window, cx);
            }
            _ => {}
        }
        // Otherwise the user can try again with the same text.
        if !self.focus_first(window, cx)
            && let Some(last) = self.visible().last()
        {
            last.update(cx, |it, cx| it.focus(window, cx));
        }
    }

    fn password_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        TextField::new(&self.password, m(Message::UnlockMasterPassword))
            .disabled(self.is_busy)
            .trailing(self.eye(cx))
    }

    fn eye(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_shown = self.is_password_shown;
        eye("show-password", is_shown).on_click(cx.listener(move |this, _, window, cx| {
            this.is_password_shown = !is_shown;
            let pin = (this.step == Step::Pin).then_some(&this.code);
            for field in [&this.password, &this.repeated].into_iter().chain(pin) {
                field.update(cx, |it, cx| it.set_masked(is_shown, window, cx));
            }
            cx.notify();
        }))
    }

    fn form(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let field = |state: &Entity<InputState>, label: SharedString| {
            TextField::new(state, label)
                .disabled(self.is_busy)
                .into_any_element()
        };
        let account = || {
            [
                field(&self.server, t(Text::SetupServer)),
                field(&self.email, t(Text::SetupEmail)),
                self.password_field(cx).into_any_element(),
            ]
        };
        match self.step {
            Step::Unlock => vec![self.password_field(cx).into_any_element()],
            Step::Pin => vec![
                TextField::new(&self.code, t(Text::BiometricsPin))
                    .disabled(self.is_asking)
                    .trailing(self.eye(cx))
                    .into_any_element(),
            ],
            Step::SignIn => account().into(),
            Step::Register => {
                let mut form = Vec::from(account());
                form.push(field(&self.repeated, t(Text::AccountRepeat)));
                let hint = div().typeset(&typography::CAPTION);
                form.push(
                    hint.text_color(palette(cx).text_muted)
                        .child(m(Message::UnlockNoRecovery))
                        .into_any_element(),
                );
                form
            }
            Step::SecondFactor(Method::App) => vec![field(&self.code, t(Text::SetupTotp))],
            Step::SecondFactor(Method::RecoveryCode) => {
                vec![field(&self.code, t(Text::SetupRecoveryCode))]
            }
        }
    }

    /// The other ways from here.
    fn ways(&self) -> Vec<(&'static str, SharedString, Step)> {
        let back = ("sign-in", t(Text::SetupSignIn), Step::SignIn);
        match self.step {
            Step::Unlock => vec![("other", t(Text::AccountOther), Step::SignIn)],
            Step::SignIn => vec![("register", t(Text::AccountCreate), Step::Register)],
            Step::Register => vec![back],
            Step::Pin => vec![("password", t(Text::BiometricsUsePassword), Step::Unlock)],
            Step::SecondFactor(method) => {
                let other = match method {
                    Method::App => (
                        "recovery",
                        t(Text::SetupUseRecoveryCode),
                        Step::SecondFactor(Method::RecoveryCode),
                    ),
                    Method::RecoveryCode => {
                        let step = Step::SecondFactor(Method::App);
                        ("app", t(Text::SetupUseTotp), step)
                    }
                };
                vec![other, ("back", t(Text::ItemBack), Step::SignIn)]
            }
        }
    }
}

impl Focusable for Door {
    fn focus_handle(&self, cx: &oriel_ui::gpui::App) -> oriel_ui::gpui::FocusHandle {
        self.visible()
            .first()
            .unwrap_or(&self.password)
            .read(cx)
            .focus_handle(cx)
    }
}

impl Render for Door {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let is_wide = window.viewport_size().width >= px(WIDE);
        let title = match self.step {
            Step::Unlock | Step::Pin => m(Message::UnlockTitle),
            Step::SignIn => t(Text::SetupSignIn),
            Step::Register => t(Text::AccountCreate),
            Step::SecondFactor(_) => t(Text::SetupSecondFactor),
        };
        let button = match (self.step, self.is_busy) {
            (Step::Unlock, false) => m(Message::UnlockAction),
            (Step::Unlock, true) => t(Text::AppUnlocking),
            (Step::Pin, _) if self.is_asking => t(Text::BiometricsWaiting),
            (Step::Pin, _) => t(Text::BiometricsAction),
            (Step::Register, false) => t(Text::AccountCreate),
            (Step::Register, true) => t(Text::AccountWorking),
            (_, false) => t(Text::SetupSignIn),
            (_, true) => t(Text::SetupSigningIn),
        };
        let wait = self.retry_at.map(seconds_until).filter(|it| *it > 0);
        let error = match wait {
            Some(left) => Some(seconds(Message::UnlockRetryIn, left)),
            None => self.error.clone(),
        };
        let ways = self.ways().into_iter().map(|(id, label, step)| {
            Button::new(id, label, ButtonKind::Quiet)
                .on_click(cx.listener(move |this, _, window, cx| this.go(step, window, cx)))
        });
        let is_waiting = self.step == Step::Pin && self.is_asking;
        let has_touch = self.step == Step::Unlock && matches!(self.shortcut, Shortcut::On { .. });
        let touch = has_touch.then(|| {
            let label = if self.is_asking {
                t(Text::BiometricsWaiting)
            } else {
                t(Text::BiometricsAction)
            };
            Button::new("touch", label, ButtonKind::Secondary)
                .wide()
                .disabled(self.is_asking || self.is_busy)
                .on_click(cx.listener(|this, _, window, cx| this.touch(window, cx)))
        });
        let is_paused = self.step == Step::Unlock && self.shortcut == Shortcut::Paused;
        let paused = is_paused.then(|| {
            div()
                .typeset(&typography::CAPTION)
                .text_color(it.text_muted)
                .child(t(Text::BiometricsAgain))
        });
        let fields = div()
            .id("fields")
            .flex()
            .flex_col()
            .w_full()
            .gap(u(space::X4))
            .children(self.form(cx));
        let form = div()
            .id("door")
            .role(Role::Form)
            .flex()
            .flex_col()
            .w_full()
            .max_w(u(oriel_ui::Px(360.0)))
            .gap(u(space::X4))
            .when(!is_wide, |this| {
                this.child(mark(oriel_ui::Px(56.0), it.mark_side, it.text_brand))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pb(u(space::X2))
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .typeset(&typography::DISPLAY)
                            .child(title),
                    )
                    .when(matches!(self.step, Step::Unlock | Step::Pin), |this| {
                        let email = self.email.read(cx).value();
                        this.child(div().text_color(it.text_muted).truncate().child(email))
                    }),
            )
            .child(motion::shaken(fields, self.refusals))
            .children(self.companion(cx))
            .children(paused)
            .children(error.map(|it| notice("error", it, cx)))
            .child(
                Button::new("submit", button, ButtonKind::Primary)
                    .wide()
                    .disabled(self.is_busy || wait.is_some() || is_waiting)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
            .children(touch)
            .child(div().flex().flex_col().items_center().children(ways));
        div()
            .flex()
            .size_full()
            .bg(it.surface_base)
            .when(is_wide, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(u(oriel_ui::Px(SIDE)))
                        .h_full()
                        .bg(it.rail_base)
                        .child(mark(oriel_ui::Px(MARK), it.mark_side, it.mark_middle)),
                )
            })
            .child(
                div()
                    .id("door-scroll")
                    .flex()
                    .flex_col()
                    .items_center()
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .p(u(space::X8))
                    // Centered as long as there is room for everything.
                    .child(div().flex_1())
                    .child(form.enters(("step", self.visit), space::X3))
                    .child(div().flex_1()),
            )
    }
}
