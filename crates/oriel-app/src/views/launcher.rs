//! The quick search, which opens over every application: finds an item, uses it, and is gone.

use std::sync::Arc;
use std::time::Duration;

use oriel_services::requests::{GetIndex, GetState};
use oriel_services::{AccountState, Event, Index, ItemKind, ItemSummary, Search};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, Context, Entity, FocusHandle, Role, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, div, uniform_list,
};
use oriel_ui::keymap::{
    CopyCode, CopyPassword, CopyUsername, GoBack, SelectNext, SelectPrevious, ShowInVault, UseItem,
};
use oriel_ui::{
    InputEvent, InputState, Px, Scrollbar, TextField, Typeset, icon, notice, palette, radius,
    space, text_input, typography, u,
};

use super::door::{Door, Start};
use super::look::{copy_label, main_field, signs, tile_of};
use crate::Services;
use crate::copying::{LookAt, Told, keys};
use crate::opening::web_address;
use crate::shared::Shared;
use crate::texts::{Text, count, error_text, field_label, t};
use crate::windows::{close_quick, open_main};

const ROW: f32 = 52.0;
/// Long enough to read where the login is opened.
const GOODBYE: Duration = Duration::from_millis(900);

enum Screen {
    Empty,
    Door(Entity<Door>),
    Search,
}

pub struct Launcher {
    services: Services,
    shared: Shared,
    screen: Screen,
    index: Arc<Index>,
    search: Search,
    is_loaded: bool,
    query: Entity<InputState>,
    /// Positions in the index.
    rows: Vec<usize>,
    at: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    error: Option<SharedString>,
    /// The last thing that it says.
    goodbye: Option<SharedString>,
    was_active: bool,
}

/// What can be done with an item, each with its keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The browser fills it in.
    Fill,
    OpenAndCopy,
    Copy(&'static str),
    Show,
}

/// What the enter key does.
fn main_use(item: &ItemSummary, has_browser: bool) -> Use {
    match main_field(&item.kind) {
        Some("password") if address_of(item).is_some() && has_browser => Use::Fill,
        Some("password") if address_of(item).is_some() => Use::OpenAndCopy,
        Some(field) => Use::Copy(field),
        None => Use::Show,
    }
}

fn address_of(item: &ItemSummary) -> Option<String> {
    item.uris.iter().find_map(|it| web_address(&it.uri))
}

impl Launcher {
    pub fn new(services: Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shared = Shared::of(&services, cx);
        let query = text_input(window, cx);
        query.update(cx, |it, cx| {
            it.set_placeholder(t(Text::SearchLabel), window, cx);
            // From the first moment on, so that nothing that is typed gets lost.
            it.focus(window, cx);
        });
        cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.at = 0;
                this.fill(cx);
            }
        })
        .detach();
        cx.subscribe_in(&shared.copying, window, |this, _, Told(_), _, cx| {
            this.leave(None, cx);
        })
        .detach();
        // It wants the master password first, for which the vault has a place.
        cx.subscribe(&shared.copying, |_, _, LookAt(id), cx| {
            open_main(Some(id.clone()), cx);
        })
        .detach();
        cx.observe(&shared.browsers, |_, _, cx| cx.notify())
            .detach();
        cx.observe_keystrokes(|this, _, _, cx| {
            this.shared.watch.update(cx, |it, _| it.touch());
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.was_active = true;
            } else if this.was_active && !matches!(this.screen, Screen::Door(_)) {
                // The system may just be asking for the fingerprint, otherwise the user has left.
                close_quick(cx);
            }
        })
        .detach();
        let mut events = services.events();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let heard = this.update_in(cx, |this, window, cx| match event {
                    Event::Unlocked => {
                        this.query.update(cx, |it, cx| it.focus(window, cx));
                        this.load(cx);
                    }
                    Event::VaultChanged => this.load(cx),
                    Event::Locked(_) | Event::SignedOut => close_quick(cx),
                    _ => {}
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
        let index = Arc::new(Index::default());
        let this = Self {
            services,
            shared,
            screen: Screen::Empty,
            search: Search::new(index.clone()),
            index,
            is_loaded: false,
            query,
            rows: Vec::new(),
            at: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            error: None,
            goodbye: None,
            was_active: false,
        };
        this.begin(window, cx);
        this
    }

    fn begin(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.services.call(GetState);
        cx.spawn_in(window, async move |this, cx| {
            let state = state.await;
            let _ = this.update_in(cx, |this, window, cx| match state {
                Ok(AccountState::Unlocked { .. }) => this.load(cx),
                Ok(AccountState::Locked {
                    email,
                    retry_at,
                    shortcut,
                    ..
                }) => {
                    let start = Start::Unlock {
                        email,
                        retry_at,
                        shortcut,
                        asks: true,
                    };
                    let services = this.services.clone();
                    let door = cx.new(|cx| Door::new(services, start, None, window, cx));
                    this.screen = Screen::Door(door);
                    // What was typed meanwhile may be part of a password.
                    this.query.update(cx, |it, cx| it.set_value("", window, cx));
                    cx.notify();
                }
                _ => open_main(None, cx),
            });
        })
        .detach();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Search;
        let index = self.services.call(GetIndex);
        cx.spawn(async move |this, cx| {
            let index = index.await;
            let _ = this.update(cx, |this, cx| {
                match index {
                    Ok(index) => {
                        this.search = Search::new(index.clone());
                        this.index = index;
                        this.is_loaded = true;
                    }
                    Err(error) => this.error = Some(error_text(error)),
                }
                this.fill(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        let items = &self.index.items;
        self.rows = self.search.find(&query);
        self.rows.retain(|it| {
            let item = items.get(*it);
            item.is_some_and(|it| it.deleted_at.is_none())
        });
        if query.is_empty() {
            self.rows.sort_by_key(|it| !items[*it].favorite);
        }
        self.at = self.at.min(self.rows.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.rows.len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by).min(last);
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn chosen(&self) -> Option<&ItemSummary> {
        self.index.items.get(*self.rows.get(self.at)?)
    }

    /// Everything that can be done with the chosen item, and the keys for it.
    fn uses(&self, cx: &Context<Self>) -> Vec<(Use, SharedString)> {
        let Some(item) = self.chosen() else {
            return Vec::new();
        };
        let main = main_use(item, self.shared.browsers.read(cx).is_connected());
        let mut all = vec![(main, t(Text::KeyEnter))];
        let login = item.kind == ItemKind::Login;
        if login && item.subtitle.as_ref().is_some_and(|it| !it.is_empty()) {
            all.push((Use::Copy("username"), keys("U", cx)));
        }
        if login && !matches!(main, Use::Copy("password") | Use::OpenAndCopy) {
            all.push((Use::Copy("password"), keys("P", cx)));
        }
        if item.has_totp {
            all.push((Use::Copy("totp"), keys("T", cx)));
        }
        if main != Use::Show {
            all.push((Use::Show, keys("Enter", cx)));
        }
        all
    }

    fn run(&mut self, what: Use, cx: &mut Context<Self>) {
        let Some(item) = self.chosen().cloned() else {
            return;
        };
        match what {
            Use::Show => open_main(Some(item.id), cx),
            Use::Copy(field) => self.copy(&item.id, field, cx),
            Use::OpenAndCopy => {
                if let Some(address) = address_of(&item) {
                    self.copy(&item.id, "password", cx);
                    cx.open_url(&address);
                }
            }
            Use::Fill => {
                let Some(address) = address_of(&item) else {
                    return;
                };
                let told = crate::opening::open(&self.services, &item.id, address, cx);
                cx.spawn(async move |this, cx| {
                    let told = told.await;
                    let _ = this.update(cx, |this, cx| this.leave(told, cx));
                })
                .detach();
            }
        }
    }

    fn copy(&self, item_id: &str, field: &str, cx: &mut Context<Self>) {
        let is_secret = !matches!(field, "username" | "public_key");
        self.shared.copying.update(cx, |it, cx| {
            it.copy(item_id, field, field_label(field), is_secret, cx);
        });
    }

    /// Closes, after a moment for the last words.
    fn leave(&mut self, words: Option<SharedString>, cx: &mut Context<Self>) {
        if words.is_none() {
            return close_quick(cx);
        }
        self.goodbye = words;
        cx.notify();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(GOODBYE).await;
            cx.update(close_quick);
        })
        .detach();
    }

    fn row(&self, at: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let item = self.index.items.get(*self.rows.get(at)?)?;
        let it = palette(cx);
        let is_chosen = at == self.at;
        let subtitle = item.subtitle.clone().filter(|it| !it.is_empty());
        let row = div()
            .id(at)
            .role(Role::ListBoxOption)
            .aria_label(item.name.clone())
            .aria_selected(is_chosen)
            .aria_position_in_set(at + 1)
            .aria_size_of_set(self.rows.len())
            .flex()
            .items_center()
            .gap(u(space::X3))
            .w_full()
            .h(u(Px(ROW)))
            .px(u(space::X3))
            .rounded(u(radius::LG))
            .cursor_pointer()
            .map(|this| {
                if is_chosen {
                    this.bg(it.surface_selected)
                } else {
                    this.hover(move |this| this.bg(it.surface_subtle))
                }
            })
            .child(tile_of(item, Px(34.0), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(space::X1))
                            .typeset(&typography::BODY_STRONG)
                            .child(div().min_w_0().truncate().child(item.name.clone()))
                            .children(signs(item, cx)),
                    )
                    .children(subtitle.map(|text| {
                        div()
                            .typeset(&typography::CAPTION)
                            .text_color(it.text_muted)
                            .truncate()
                            .child(text)
                    })),
            )
            .on_click(
                cx.listener(move |this, event: &oriel_ui::gpui::ClickEvent, _, cx| {
                    this.at = at;
                    cx.notify();
                    if event.click_count() > 1 {
                        let uses = this.uses(cx);
                        if let Some((main, _)) = uses.first() {
                            this.run(*main, cx);
                        }
                    }
                }),
            );
        Some(row.into_any_element())
    }

    fn footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let line = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(space::X1))
            .p(u(space::X2))
            .border_t_1()
            .border_color(it.border_divider)
            .bg(it.surface_raised);
        if let Some(words) = &self.goodbye {
            return line
                .id("goodbye")
                .role(Role::Status)
                .aria_label(words.clone())
                .px(u(space::X4))
                .min_h(u(Px(48.0)))
                .typeset(&typography::LABEL)
                .child(words.clone())
                .into_any_element();
        }
        let uses = self.uses(cx).into_iter().enumerate();
        let buttons = uses.map(|(at, (what, keys))| {
            let label = match what {
                Use::Fill => t(Text::LauncherFill),
                Use::OpenAndCopy => t(Text::LauncherOpenCopy),
                Use::Copy("username") => t(Text::CopyUsername),
                Use::Copy("totp") => t(Text::CopyTotp),
                Use::Copy(field) => copy_label(field),
                Use::Show => t(Text::LauncherShow),
            };
            div()
                .id(("use", at))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_keyshortcuts(keys.clone())
                .flex()
                .items_center()
                .gap(u(space::X2))
                .px(u(space::X2))
                .py(u(space::X1))
                .rounded(u(radius::MD))
                .typeset(&typography::CAPTION)
                .cursor_pointer()
                .hover(move |this| this.bg(it.surface_subtle))
                .when(at == 0, |this| {
                    this.font_weight(oriel_ui::gpui::FontWeight::SEMIBOLD)
                })
                .min_w_0()
                .map(|this| match what {
                    // With the image, the name of what is copied is enough.
                    Use::Copy(field) if at > 0 => this
                        .child(icon("action.copy", it.text_muted).size(u(Px(14.0))))
                        .child(div().min_w_0().truncate().child(field_label(field))),
                    _ => this.child(div().min_w_0().truncate().child(label)),
                })
                .child(
                    div()
                        .flex_none()
                        .px(u(Px(5.0)))
                        .rounded(u(radius::SM))
                        .border_1()
                        .border_color(it.border_divider)
                        .text_color(it.text_muted)
                        .child(keys),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.run(what, cx)))
        });
        line.min_h(u(Px(48.0))).children(buttons).into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        if self.is_loaded && self.rows.is_empty() {
            let text = if self.index.items.is_empty() {
                Text::SearchEmpty
            } else {
                Text::SearchNone
            };
            return div()
                .flex_1()
                .p(u(space::X5))
                .text_color(it.text_muted)
                .child(t(text))
                .into_any_element();
        }
        let rows = uniform_list(
            "found",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|at| this.row(at, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .id("results")
            .role(Role::ListBox)
            .aria_label(count(Text::SearchResults, self.rows.len()))
            .relative()
            .flex_1()
            .min_h_0()
            .p(u(space::X2))
            .child(rows)
            .child(Scrollbar::vertical(&self.scroll).viewport_from_layout())
            .into_any_element()
    }
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let this = div()
            .key_context("Launcher")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .typeset(&typography::BODY)
            .bg(it.surface_base)
            .text_color(it.text_default)
            .border_1()
            .border_color(it.border_control)
            .on_action(cx.listener(|_, _: &GoBack, _, cx| close_quick(cx)));
        if let Screen::Door(door) = &self.screen {
            return this.child(door.clone());
        }
        this.on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &UseItem, _, cx| {
                if let Some((main, _)) = this.uses(cx).first() {
                    this.run(*main, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowInVault, _, cx| this.run(Use::Show, cx)))
            .on_action(
                cx.listener(|this, _: &CopyUsername, _, cx| this.run(Use::Copy("username"), cx)),
            )
            .on_action(
                cx.listener(|this, _: &CopyPassword, _, cx| this.run(Use::Copy("password"), cx)),
            )
            .on_action(cx.listener(|this, _: &CopyCode, _, cx| this.run(Use::Copy("totp"), cx)))
            .child(
                div()
                    .flex_none()
                    .p(u(space::X3))
                    .border_b_1()
                    .border_color(it.border_divider)
                    .child(
                        TextField::new(&self.query, t(Text::SearchLabel))
                            .label_hidden()
                            .leading(icon("action.search", it.text_muted)),
                    ),
            )
            .children(
                self.error
                    .clone()
                    .map(|it| notice("quick-error", it, cx).p(u(space::X4))),
            )
            .child(self.list(cx))
            .child(self.footer(cx))
    }
}
