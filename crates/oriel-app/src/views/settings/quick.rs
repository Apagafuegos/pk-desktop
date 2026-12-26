//! The keys for the quick search, and whether the app stays for them.

use oriel_platform::{HotkeyState, is_hotkey};
use oriel_services::Event;
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, Context, Entity, FocusHandle, KeyDownEvent, Role, SharedString, Window, div,
};
use oriel_ui::{
    Button, ButtonKind, Checkbox, MONO, Typeset, notice, palette, radius, space, typography, u,
};

use super::{card, heading};
use crate::Services;
use crate::texts::{Message, Text, m, named, t};
use crate::windows::{Windows, shown_keys};

pub struct QuickCard {
    windows: Entity<Windows>,
    focus: FocusHandle,
    is_listening: bool,
    error: Option<SharedString>,
}

/// As the platform writes keys. `None` while only a modifier is down.
fn written(event: &KeyDownEvent) -> Option<String> {
    let pressed = &event.keystroke;
    let modifiers = [
        (pressed.modifiers.control, "ctrl"),
        (pressed.modifiers.alt, "alt"),
        (pressed.modifiers.shift, "shift"),
        (pressed.modifiers.platform, "super"),
    ];
    let is_modifier = [
        "control", "alt", "shift", "platform", "super", "cmd", "function",
    ]
    .contains(&pressed.key.as_str());
    if is_modifier || pressed.key.is_empty() {
        return None;
    }
    let mut parts: Vec<_> = modifiers
        .into_iter()
        .filter(|it| it.0)
        .map(|it| it.1)
        .collect();
    parts.push(&pressed.key);
    Some(parts.join("+"))
}

impl QuickCard {
    pub fn new(services: &Services, windows: Entity<Windows>, cx: &mut Context<Self>) -> Self {
        let mut events = services.events();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if event == Event::PreferencesChanged
                    && this.update(cx, |_, cx| cx.notify()).is_err()
                {
                    return;
                }
            }
        })
        .detach();
        let quick = Self {
            windows,
            focus: cx.focus_handle(),
            is_listening: false,
            error: None,
        };
        // The user may leave while it listens.
        cx.on_release(|this, cx| {
            if this.is_listening {
                this.windows.update(cx, |it, _| it.pause_hotkey(false));
            }
        })
        .detach();
        quick
    }

    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_listening = true;
        self.error = None;
        self.windows.update(cx, |it, _| it.pause_hotkey(true));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.is_listening = false;
        self.windows.update(cx, |it, _| it.pause_hotkey(false));
        cx.notify();
    }

    fn hear(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.is_listening {
            return;
        }
        cx.stop_propagation();
        let Some(keys) = written(event) else { return };
        if keys == "escape" {
            self.error = None;
            return self.stop(cx);
        }
        if !is_hotkey(&keys) {
            self.error = Some(t(Text::HotkeyWeak));
            return cx.notify();
        }
        self.is_listening = false;
        self.error = None;
        self.windows.update(cx, |it, _| it.set_hotkey(Some(keys)));
        cx.notify();
    }

    fn set(&mut self, keys: Option<String>, cx: &mut Context<Self>) {
        self.windows.update(cx, |it, _| it.set_hotkey(keys));
        cx.notify();
    }

    fn body(&self, state: &HotkeyState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let it = palette(cx);
        let change = |cx: &Context<Self>| {
            Button::new("change-keys", t(Text::HotkeyChange), ButtonKind::Secondary)
                .on_click(cx.listener(|this, _, window, cx| this.listen(window, cx)))
        };
        if self.is_listening {
            let field = div()
                .id("listening")
                .px(u(space::X4))
                .py(u(space::X2))
                .rounded(u(radius::MD))
                .border_2()
                .border_color(it.focus)
                .typeset(&typography::LABEL)
                .child(t(Text::HotkeyPress));
            let cancel = Button::new("cancel-keys", m(Message::ActionCancel), ButtonKind::Quiet)
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)));
            return vec![
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(space::X2))
                    .child(field)
                    .child(cancel)
                    .into_any_element(),
            ];
        }
        let buttons = div().flex().flex_wrap().gap(u(space::X2));
        match state {
            HotkeyState::Off => {
                let on = Button::new("keys-on", t(Text::BiometricsTurnOn), ButtonKind::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set(Some(oriel_platform::DEFAULT_HOTKEY.to_owned()), cx);
                    }));
                vec![buttons.child(on).into_any_element()]
            }
            HotkeyState::On(_) | HotkeyState::BySystem(_) => {
                let off = Button::new("keys-off", t(Text::BiometricsTurnOff), ButtonKind::Quiet)
                    .on_click(cx.listener(|this, _, _, cx| this.set(None, cx)));
                let is_ours = matches!(state, HotkeyState::On(_));
                let change = is_ours.then(|| change(cx));
                vec![buttons.children(change).child(off).into_any_element()]
            }
            HotkeyState::Taken(keys) => vec![
                notice("taken", named(Text::HotkeyTaken, &shown_keys(keys)), cx).into_any_element(),
                buttons.child(change(cx)).into_any_element(),
            ],
            HotkeyState::Unsupported => vec![
                div().child(t(Text::HotkeyCommand)).into_any_element(),
                div()
                    .px(u(space::X3))
                    .py(u(space::X2))
                    .rounded(u(radius::MD))
                    .bg(it.surface_subtle)
                    .font_family(MONO)
                    .child("oriel-desktop --launcher")
                    .into_any_element(),
            ],
        }
    }
}

impl Render for QuickCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (state, keeps_running) = {
            let it = self.windows.read(cx);
            (it.hotkey(), it.preferences.keeps_running)
        };
        let says = match &state {
            _ if self.is_listening => None,
            HotkeyState::Off => Some(t(Text::BiometricsOff)),
            HotkeyState::On(keys) => Some(shown_keys(keys)),
            HotkeyState::BySystem(keys) if !keys.is_empty() => Some(keys.clone().into()),
            _ => None,
        };
        let windows = self.windows.clone();
        let this = cx.entity().downgrade();
        let keeps = Checkbox::new(
            "keeps-running",
            t(Text::AppKeepRunning),
            keeps_running,
            move |keeps_running, _, cx| {
                windows.update(cx, |it, _| it.set_keeps_running(keeps_running));
                let _ = this.update(cx, |_, cx| cx.notify());
            },
        );
        card(cx)
            .id("quick")
            .role(Role::Group)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.hear(event, cx)))
            .child(heading(
                "quick-title",
                "action.search",
                t(Text::QuickSearch),
                says,
                cx,
            ))
            .children(self.body(&state, cx))
            .children(self.error.clone().map(|it| notice("keys-error", it, cx)))
            .child(keeps)
    }
}
