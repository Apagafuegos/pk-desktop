//! The open vault: its places, the items of one of them, and one item.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use oriel_services::requests::{DeclineBiometrics, GetBiometrics, GetIndex, TurnOnBiometrics};
use oriel_services::{BiometricSetup, Draft, Index, ItemKind, ItemSummary, Search, ServiceError};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Role, ScrollHandle,
    ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window, div, px, uniform_list,
};
use oriel_ui::{
    Button, ButtonKind, IconButton, InputEvent, InputState, Moves, Px, Scrollbar, TextField,
    Typeset, icon, mark, notice, palette, radius, space, text_input, typography, u,
};

use super::detail::{Detail, DetailEvent};
use super::form::{FormEvent, ItemForm};
use super::look::{copy_label, main_field, short_labels, signs, tile_of};
use super::nav::{KINDS, NARROW_RAIL, Nav, Place, RAIL, icon_of, type_name};
use super::settings::{Changed, Settings};
use crate::Services;
use crate::copying::{Copying, LookAt, Told, keys};
use crate::texts::{Message, Text, count, error_text, field_label, m, t};
use oriel_ui::keymap::{
    CopyCode, CopyPassword, CopyUsername, EditItem, FocusSearch, GoBack, LockVault, NewItem,
    OpenItem, SaveItem, SelectNext, SelectPrevious,
};

/// Below this, the rail shows only icons.
const WIDE: f32 = 1000.0;
/// Below this, either the list or an item is there.
const TWO_PANES: f32 = 720.0;
const LIST: f32 = 344.0;
const ROW: f32 = 60.0;
/// Below this, the labels of an item are above their values.
const DETAIL_WIDE: f32 = 480.0;
const TOLD_FOR: Duration = Duration::from_secs(4);

/// Asks the shell to sign in again.
pub struct SignInAgain;
impl EventEmitter<SignInAgain> for Workspace {}

/// What is in the place of the item.
enum Adding {
    No,
    /// The user chooses what to add.
    Kind,
    /// Also for changing an item.
    Form(Entity<ItemForm>),
}

pub struct Workspace {
    services: Services,
    copying: Entity<Copying>,
    index: Arc<Index>,
    search: Search,
    is_loaded: bool,
    error: Option<ServiceError>,
    place: Place,
    query: Entity<InputState>,
    /// Positions in the index.
    rows: Vec<usize>,
    selected: Option<String>,
    detail: Option<Entity<Detail>>,
    adding: Adding,
    /// An item that was just saved, to be shown once the list has it.
    wanted: Option<String>,
    /// Matters only where there is room for one pane.
    is_item_open: bool,
    focus: FocusHandle,
    list_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Of the rail.
    places: ScrollHandle,
    is_online: bool,
    needs_sign_in: bool,
    told: Option<(SharedString, Task<()>)>,
    /// How many messages there have been, and how often the list has started anew.
    messages: usize,
    lists: usize,
    /// `None` until the services have answered.
    setup: Option<BiometricSetup>,
    settings: Option<Entity<Settings>>,
}

impl Workspace {
    pub fn new(
        services: Services,
        copying: Entity<Copying>,
        needs_sign_in: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = text_input(window, cx);
        query.update(cx, |it, cx| {
            it.set_placeholder(t(Text::SearchLabel), window, cx);
            it.focus(window, cx);
        });
        cx.subscribe_in(&query, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected = None;
                // It searches the whole vault, whatever was on the screen before. Only the trash
                // stays apart.
                let is_searching = !this.query.read(cx).value().is_empty();
                if is_searching && this.place != Place::Trash {
                    this.place = Place::All;
                }
                this.fill(window, cx);
            }
        })
        .detach();
        cx.subscribe(&copying, |this, _, Told(text), cx| {
            this.tell(text.clone(), cx)
        })
        .detach();
        cx.subscribe_in(&copying, window, |this, _, LookAt(id), window, cx| {
            if this.selected.as_ref() != Some(id) {
                this.select(Some(id.clone()), window, cx);
            }
            this.is_item_open = true;
            cx.notify();
        })
        .detach();
        cx.observe(&copying, |_, _, cx| cx.notify()).detach();
        // What had the focus may be gone, such as a password field. Without a focus here, no
        // shortcut would work.
        cx.on_focus_lost(window, |this, window, cx| this.rest(window, cx))
            .detach();
        let index = Arc::new(Index::default());
        let mut this = Self {
            services,
            copying,
            search: Search::new(index.clone()),
            index,
            is_loaded: false,
            error: None,
            place: Place::All,
            query,
            rows: Vec::new(),
            selected: None,
            detail: None,
            adding: Adding::No,
            wanted: None,
            is_item_open: false,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            places: ScrollHandle::new(),
            is_online: true,
            needs_sign_in,
            told: None,
            messages: 0,
            lists: 0,
            setup: None,
            settings: None,
        };
        this.load(window, cx);
        this.load_setup(cx);
        this
    }

    pub fn set_online(&mut self, is_online: bool, cx: &mut Context<Self>) {
        self.is_online = is_online;
        cx.notify();
    }

    fn tell(&mut self, text: SharedString, cx: &mut Context<Self>) {
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOLD_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.told = None;
                cx.notify();
            });
        });
        self.told = Some((text, hide));
        self.messages += 1;
        cx.notify();
    }

    /// Shows one item, or does so once the list has it.
    pub fn look_at(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            this.settings = None;
            this.wanted = Some(id.clone());
            this.show_wanted(window, cx);
            this.rest(window, cx);
        });
    }

    /// Asks what the user can decide about the fingerprint.
    fn load_setup(&mut self, cx: &mut Context<Self>) {
        let setup = self.services.call(GetBiometrics);
        cx.spawn(async move |this, cx| {
            let Ok(setup) = setup.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.setup = Some(setup);
                if let Some(settings) = &this.settings {
                    settings.update(cx, |it, cx| it.set_setup(setup, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The answer to the offer. Where the user has to know something before, the settings say it.
    pub fn accept_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.setup else { return };
        if setup.is_weak {
            self.go(Place::Settings, window, cx);
            if let Some(settings) = &self.settings {
                settings.update(cx, |it, cx| it.start(window, cx));
            }
            return;
        }
        setup.is_offered = false;
        cx.notify();
        let answer = self.services.call(TurnOnBiometrics {
            password: None,
            pin: None,
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(()) | Err(ServiceError::Cancelled) => {}
                    Err(error) => this.tell(error_text(error), cx),
                }
                this.load_setup(cx);
            });
        })
        .detach();
    }

    fn decline_offer(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.setup {
            setup.is_offered = false;
        }
        let answer = self.services.call(DeclineBiometrics);
        cx.background_spawn(answer).detach();
        cx.notify();
    }

    fn offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.setup.filter(|it| it.is_offered)?;
        let it = palette(cx);
        let offer = div()
            .id("offer")
            .role(Role::Group)
            .flex()
            .flex_col()
            .flex_none()
            .gap(u(space::X3))
            .m(u(space::X3))
            .p(u(space::X4))
            .rounded(u(radius::LG))
            .border_1()
            .border_color(it.border_divider)
            .bg(it.surface_raised)
            .child(
                div()
                    .flex()
                    .gap(u(space::X3))
                    .child(icon("action.biometricFingerprint", it.text_muted))
                    .child(
                        div()
                            .typeset(&typography::BODY_STRONG)
                            .flex_1()
                            .min_w_0()
                            .child(t(Text::BiometricsOffer)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(space::X2))
                    .child(
                        Button::new("accept", t(Text::BiometricsTurnOn), ButtonKind::Primary)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.accept_offer(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("decline", t(Text::BiometricsNotNow), ButtonKind::Quiet)
                            .on_click(cx.listener(|this, _, _, cx| this.decline_offer(cx))),
                    ),
            );
        Some(offer.into_any_element())
    }

    /// Reads the vault again.
    pub fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.services.call(GetIndex);
        cx.spawn_in(window, async move |this, cx| {
            let index = index.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match index {
                    Ok(index) => {
                        this.search = Search::new(index.clone());
                        this.index = index;
                        this.is_loaded = true;
                        this.error = None;
                        if !this.place.is_in(&this.index) {
                            this.place = Place::All;
                        }
                        this.show_wanted(window, cx);
                        this.fill(window, cx);
                        if let Adding::Form(form) = &this.adding {
                            let index = this.index.clone();
                            form.update(cx, |it, cx| it.set_index(index, cx));
                        }
                        let selected = this.selected.as_deref();
                        if let (Some(detail), Some(item)) =
                            (&this.detail, selected.and_then(|it| this.item(it)))
                        {
                            let (item, index) = (item.clone(), this.index.clone());
                            detail.update(cx, |it, cx| it.renew(item, index, cx));
                        }
                    }
                    // The shell is about to show the door.
                    Err(ServiceError::VaultLocked) => {}
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Finds the rows for the place and the query, and keeps the selection where it is still there.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        let found = self.search.find(&query);
        let has = |at: &usize| {
            let item = self.index.items.get(*at);
            item.is_some_and(|it| self.place.has(it))
        };
        self.rows = found.into_iter().filter(has).collect();
        let selected = self.selected.as_ref();
        if !self
            .rows
            .iter()
            .any(|it| Some(&self.index.items[*it].id) == selected)
        {
            let first = self.rows.first().map(|it| self.index.items[*it].id.clone());
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            // A form stays, whatever happens to the list beside it.
            self.is_item_open &= matches!(self.adding, Adding::Form(_));
            self.select(first, window, cx);
        }
        cx.notify();
    }

    /// Goes to the item that was just saved.
    fn show_wanted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_loaded {
            return;
        }
        let Some(id) = self.wanted.take() else { return };
        let Some(item) = self.item(&id) else { return };
        if !self.place.has(item) {
            self.place = Place::All;
        }
        self.query.update(cx, |it, cx| it.set_value("", window, cx));
        self.select(Some(id.clone()), window, cx);
        self.fill(window, cx);
        self.is_item_open = true;
        let mut rows = self.rows.iter();
        if let Some(at) = rows.position(|it| self.index.items[*it].id == id) {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    /// Does something that takes the place of the form. Asks first if that loses changes.
    fn leave(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Adding::Form(form) = &self.adding else {
            self.adding = Adding::No;
            return then(self, window, cx);
        };
        let this = cx.entity().downgrade();
        let then = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| then(this, window, cx));
        });
        form.update(cx, |it, cx| it.leave(then, window, cx));
        self.is_item_open = true;
        cx.notify();
    }

    fn open_form(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let (services, index) = (self.services.clone(), self.index.clone());
        let form = cx.new(|cx| ItemForm::new(services, index, draft, window, cx));
        cx.subscribe_in(&form, window, |this, _, event, window, cx| {
            this.adding = Adding::No;
            this.rest(window, cx);
            match event {
                FormEvent::Saved(id) => {
                    this.wanted = Some(id.clone());
                    this.load(window, cx);
                }
                // In a narrow window, there may be no item behind the form.
                FormEvent::Closed => this.is_item_open &= this.detail.is_some(),
            }
            cx.notify();
        })
        .detach();
        self.adding = Adding::Form(form);
        self.is_item_open = true;
        cx.notify();
    }

    /// Adds an item. In a place of one kind, it is of that kind.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, |this, window, cx| {
            if this.settings.is_some() {
                this.go(Place::All, window, cx);
            }
            if let Place::Kind(kind) = this.place.clone() {
                return this.add_kind(&kind, window, cx);
            }
            this.adding = Adding::Kind;
            this.is_item_open = true;
            window.focus(&this.focus, cx);
            cx.notify();
        });
    }

    fn add_kind(&mut self, kind: &ItemKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut draft) = Draft::new(kind) else {
            return;
        };
        if let Place::Folder(id) = &self.place {
            draft.item.folder_id = Some(id.clone());
        }
        self.open_form(draft, window, cx);
    }

    /// What the user can add.
    fn kinds(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let kinds = KINDS.iter().enumerate().map(|(at, (kind, ..))| {
            div()
                .id(("add", at))
                .role(Role::Button)
                .aria_label(type_name(kind))
                .flex()
                .items_center()
                .gap(u(space::X3))
                .w(u(Px(200.0)))
                .p(u(space::X4))
                .rounded(u(radius::LG))
                .border_1()
                .border_color(it.border_divider)
                .bg(it.surface_raised)
                .typeset(&typography::BODY_STRONG)
                .tab_index(0)
                .cursor_pointer()
                .hover(move |this| this.bg(it.surface_subtle))
                .focus_visible(move |this| {
                    this.shadow(oriel_ui::focus_ring(it.focus, it.surface_base))
                })
                .child(icon(icon_of(kind), it.text_muted))
                .child(div().flex_1().min_w_0().child(type_name(kind)))
                .on_click(cx.listener(move |this, _, window, cx| this.add_kind(kind, window, cx)))
        });
        let title = div()
            .flex()
            .items_center()
            .gap(u(space::X3))
            .child(
                div()
                    .id("add-title")
                    .role(Role::Heading)
                    .typeset(&typography::HEADING)
                    .flex_1()
                    .child(t(Text::ItemNew)),
            )
            .child(
                IconButton::new("add-close", "action.close", m(Message::ActionCancel))
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            );
        div()
            .id("kinds")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(u(space::X5))
            .p(u(space::X6))
            .child(title)
            .child(div().flex().flex_wrap().gap(u(space::X3)).children(kinds))
            .into_any_element()
    }

    fn item(&self, id: &str) -> Option<&ItemSummary> {
        self.index.items.iter().find(|it| it.id == id)
    }

    fn select(&mut self, item_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == item_id && self.detail.is_some() == item_id.is_some() {
            return;
        }
        let item = item_id.as_deref().and_then(|it| self.item(it)).cloned();
        self.detail = item.map(|item| {
            let (services, copying) = (self.services.clone(), self.copying.clone());
            let index = self.index.clone();
            let detail = cx.new(|cx| Detail::new(services, copying, item, index, window, cx));
            cx.subscribe_in(&detail, window, |this, _, event, window, cx| match event {
                DetailEvent::Back => this.go_back(window, cx),
                DetailEvent::Edit(draft) => this.open_form((**draft).clone(), window, cx),
                DetailEvent::Show => {
                    this.is_item_open = true;
                    cx.notify();
                }
            })
            .detach();
            detail
        });
        self.selected = item_id;
        // It was about the other item.
        self.told = None;
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected.as_ref();
        let rows = self.rows.iter();
        let now = rows
            .map(|it| Some(&self.index.items[*it].id))
            .position(|it| it == selected);
        let next = now.map_or(0, |it| it.saturating_add_signed(by));
        let next = next.min(self.rows.len().saturating_sub(1));
        if let Some(at) = self.rows.get(next) {
            let id = self.index.items[*at].id.clone();
            self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            self.leave(window, cx, move |this, window, cx| {
                this.select(Some(id.clone()), window, cx);
            });
        }
    }

    pub fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        if place == Place::Settings
            && let Some(setup) = self.setup
        {
            let services = self.services.clone();
            let settings = cx.new(|cx| Settings::new(services, setup, window, cx));
            cx.subscribe(&settings, |this, _, _: &Changed, cx| this.load_setup(cx))
                .detach();
            self.settings = Some(settings);
            // Otherwise the hidden search would keep the focus, and no shortcut would work.
            window.focus(&self.focus, cx);
            // Something may have changed since, such as the fingers that the computer knows.
            self.load_setup(cx);
        }
        self.place = place;
        self.lists += 1;
        self.selected = None;
        self.query.update(cx, |it, cx| it.set_value("", window, cx));
        self.fill(window, cx);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.adding {
            Adding::No => {}
            Adding::Form(_) => return self.leave(window, cx, |_, _, _| ()),
            Adding::Kind => {
                self.adding = Adding::No;
                self.is_item_open = false;
                self.rest(window, cx);
                return cx.notify();
            }
        }
        if self.settings.is_some() {
            self.go(Place::All, window, cx);
        }
        if self.is_item_open {
            self.is_item_open = false;
        } else {
            self.query.update(cx, |it, cx| it.set_value("", window, cx));
            self.fill(window, cx);
        }
        self.query.update(cx, |it, cx| it.focus(window, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub fn form(&self) -> Option<Entity<ItemForm>> {
        match &self.adding {
            Adding::Form(form) => Some(form.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn is_offering(&self) -> bool {
        self.setup.is_some_and(|it| it.is_offered)
    }
    #[cfg(test)]
    pub fn has_form(&self) -> bool {
        matches!(self.adding, Adding::Form(_))
    }
    #[cfg(test)]
    pub fn selected(&self) -> Option<Entity<Detail>> {
        self.detail.clone()
    }
    #[cfg(test)]
    pub fn settings(&self) -> Option<Entity<Settings>> {
        self.settings.clone()
    }

    #[cfg(test)]
    pub fn shown(&self) -> Vec<String> {
        let rows = self.rows.iter();
        rows.map(|it| self.index.items[*it].name.clone()).collect()
    }

    /// Puts the focus where the keys for the list work.
    pub fn rest(&self, window: &mut Window, cx: &mut Context<Self>) {
        // The list may not be there, as in a narrow window.
        let is_list_shown = self.settings.is_none()
            && (!self.is_item_open || window.viewport_size().width >= px(TWO_PANES));
        let place = if is_list_shown {
            &self.list_focus
        } else {
            &self.focus
        };
        window.focus(place, cx);
    }

    fn copy(&self, fields: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(detail), Adding::No) = (&self.detail, &self.adding) {
            detail.update(cx, |it, cx| it.copy_first(fields, window, cx));
        }
    }

    fn row(&self, at: usize, has_keys: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let item: &ItemSummary = self.index.items.get(*self.rows.get(at)?)?;
        let it = palette(cx);
        let is_adding = match &self.adding {
            Adding::No => false,
            Adding::Kind => true,
            Adding::Form(form) => form.read(cx).is_new(),
        };
        let is_selected = !is_adding && self.selected.as_ref() == Some(&item.id);
        let id = item.id.clone();
        let subtitle = item.subtitle.clone().filter(|it| !it.is_empty());
        let is_copyable = main_field(&item.kind).is_some() && item.deleted_at.is_none();
        let labels = short_labels(item, &self.index, cx).map(|it| {
            it.max_w(u(Px(112.0)))
                // The button takes their place.
                .when(is_copyable, |this| {
                    this.group_hover("row", Styled::invisible)
                })
        });
        let row = div()
            .id(at)
            .group("row")
            .relative()
            .role(Role::ListBoxOption)
            .aria_label(item.name.clone())
            .aria_selected(is_selected)
            .aria_position_in_set(at + 1)
            .aria_size_of_set(self.rows.len())
            .flex()
            .items_center()
            .gap(u(space::X3))
            .w_full()
            .h(u(Px(ROW)))
            .px(u(space::X3))
            .rounded(u(radius::LG))
            .border_2()
            .border_color(oriel_ui::gpui::transparent_black())
            .when(is_selected && has_keys, |this| this.border_color(it.focus))
            .cursor_pointer()
            .when(is_selected, |this| this.bg(it.surface_selected))
            .when(!is_selected, |this| {
                this.hover(move |this| this.bg(it.surface_subtle))
            })
            .child(
                // Its own ground would be the one of the row.
                tile_of(item, Px(38.0), cx),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(u(Px(2.0)))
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
            .children(labels)
            .children(self.row_copy(at, item, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                let id = id.clone();
                this.leave(window, cx, move |this, window, cx| {
                    this.is_item_open = true;
                    this.select(Some(id.clone()), window, cx);
                    this.rest(window, cx);
                    cx.notify();
                });
            }));
        Some(row.into_any_element())
    }

    /// Copies what the item is mostly for. Appears under the pointer.
    fn row_copy(&self, at: usize, item: &ItemSummary, cx: &Context<Self>) -> Option<AnyElement> {
        let field = main_field(&item.kind).filter(|_| item.deleted_at.is_none())?;
        let is_done = self.copying.read(cx).is_done(&item.id, field);
        let image = if is_done {
            "action.copied"
        } else {
            "action.copy"
        };
        let label = copy_label(field);
        let id = item.id.clone();
        let button = IconButton::new(("row-copy", at), image, label).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                this.copying.update(cx, |it, cx| {
                    it.copy(&id, field, field_label(field), field != "public_key", cx);
                });
            },
        ));
        let place = div()
            .absolute()
            .right(u(space::X2))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .when(!is_done, |this| {
                this.invisible().group_hover("row", Styled::visible)
            });
        Some(place.child(button).into_any_element())
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let is_searching = !self.query.read(cx).value().is_empty();
        let nothing = match (self.is_loaded, self.rows.is_empty(), is_searching) {
            (false, ..) | (_, false, _) => None,
            (_, _, true) => Some(t(Text::SearchNone)),
            (_, _, false) if self.index.items.is_empty() => Some(t(Text::SearchEmpty)),
            _ => Some(t(Text::ListNone)),
        };
        let label = count(Text::SearchResults, self.rows.len());
        let rows = uniform_list(
            "items",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                // Keys move the selection, so that is where the focus shows.
                let has_keys =
                    this.list_focus.is_focused(window) && window.last_input_was_keyboard();
                range
                    .filter_map(|at| this.row(at, has_keys, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .id("list")
            .key_context("List")
            .role(Role::ListBox)
            .aria_label(label)
            .track_focus(&self.list_focus)
            .tab_index(0)
            .relative()
            .flex_1()
            .min_h_0()
            .p(u(space::X2))
            .map(|this| match nothing {
                Some(text) => {
                    this.child(div().p(u(space::X3)).text_color(it.text_muted).child(text))
                }
                None => this
                    .child(
                        div()
                            .size_full()
                            .child(rows)
                            .enters(("rows", self.lists), space::X2),
                    )
                    .child(Scrollbar::vertical(&self.scroll).viewport_from_layout()),
            })
            .into_any_element()
    }

    /// The message of the moment, at the bottom of a pane.
    fn message(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let it = palette(cx);
        let (text, _) = self.told.as_ref()?;
        let message = div()
            .id("told")
            .role(Role::Status)
            .aria_label(text.clone())
            .max_w(u(Px(440.0)))
            .px(u(space::X4))
            .py(u(space::X3))
            .rounded(u(radius::LG))
            .shadow_lg()
            .bg(it.primary_bg)
            .text_color(it.primary_fg)
            .typeset(&typography::LABEL)
            .child(text.clone())
            .enters(("told", self.messages), space::X5);
        let place = div()
            .absolute()
            .bottom(u(space::X5))
            .left_0()
            .right_0()
            .px(u(space::X3))
            .flex()
            .justify_center();
        Some(place.child(message).into_any_element())
    }

    /// What the user should know about the vault as a whole.
    fn states(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let it = palette(cx);
        let line = |image, text: SharedString| {
            div()
                .flex()
                .flex_none()
                .gap(u(space::X2))
                .px(u(space::X5))
                .pb(u(space::X3))
                .typeset(&typography::CAPTION)
                .text_color(it.text_muted)
                .child(icon(image, it.text_muted).size(u(Px(16.0))))
                .child(div().flex_1().min_w_0().child(text))
        };
        let mut states = Vec::new();
        if self.needs_sign_in {
            states.push(
                line("state.warning", m(Message::ErrorSessionExpired))
                    .items_center()
                    .child(
                        Button::new("sign-in-again", t(Text::SetupSignIn), ButtonKind::Quiet)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SignInAgain))),
                    )
                    .into_any_element(),
            );
        } else if !self.is_online {
            states.push(line("state.offline", m(Message::VaultOffline)).into_any_element());
        }
        if self.index.damaged > 0 {
            let text = count(Text::ListUnreadable, self.index.damaged);
            states.push(line("state.warning", text).into_any_element());
        }
        if let Some(error) = self.error {
            let error = notice("load-error", error_text(error), cx);
            states.push(error.p(u(space::X4)).into_any_element());
        }
        states
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let width = window.viewport_size().width;
        let has_two_panes = width >= px(TWO_PANES);
        let is_narrow = width < px(WIDE);
        let this = cx.entity().downgrade();
        let nav = Nav::new(
            self.index.clone(),
            self.place.clone(),
            is_narrow,
            self.setup.is_some(),
            self.places.clone(),
            move |place, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.leave(window, cx, move |this, window, cx| {
                        this.go(place.clone(), window, cx);
                    });
                });
            },
            |_, window, cx| window.dispatch_action(Box::new(LockVault), cx),
        )
        .render(cx);
        let states = self.states(cx);
        let is_detail_shown = has_two_panes || self.is_item_open;
        let place = self.place.name(&self.index);
        let list = div()
            .relative()
            .flex()
            .flex_col()
            .h_full()
            .min_w_0()
            .map(|this| {
                if has_two_panes {
                    this.w(u(Px(LIST))).flex_none().border_r_1()
                } else {
                    this.flex_1()
                }
            })
            .border_color(it.border_divider)
            // The rail shows only icons then.
            .when(is_narrow, |this| {
                this.child(
                    div()
                        .id("place")
                        .role(Role::Heading)
                        .flex_none()
                        .px(u(space::X5))
                        .pt(u(space::X4))
                        .typeset(&typography::TITLE)
                        .truncate()
                        .child(place),
                )
            })
            .child(
                div()
                    .key_context("Search")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(u(space::X2))
                    .p(u(space::X3))
                    .pb(u(space::X1))
                    .child(
                        TextField::new(&self.query, t(Text::SearchLabel))
                            .label_hidden()
                            .leading(icon("action.search", it.text_muted)),
                    )
                    .child(
                        IconButton::new("new-item", "action.add", t(Text::ItemNew))
                            .keys(keys("N", cx))
                            .size(u(Px(40.0)))
                            .border_1()
                            .border_color(it.border_control)
                            .bg(it.surface_raised)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .child(self.list(cx))
            .children(states)
            .children(self.offer(cx))
            .when(!is_detail_shown, |this| this.children(self.message(cx)));
        let detail = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .map(|this| match (&self.adding, &self.detail) {
                (Adding::Form(form), _) => this.child(form.clone()),
                (Adding::Kind, _) => this.child(self.kinds(cx)),
                (Adding::No, Some(detail)) => {
                    detail.update(cx, |it, _| it.can_go_back = !has_two_panes);
                    // At a larger scale, the panes beside it take more of the window.
                    let scale = f32::from(window.rem_size()) / 16.0;
                    let rail = if is_narrow { NARROW_RAIL } else { RAIL };
                    let list = if has_two_panes { LIST } else { 0.0 };
                    let width = f32::from(width) / scale - rail - list;
                    detail.update(cx, |it, _| it.is_wide = width >= DETAIL_WIDE);
                    this.child(detail.clone())
                }
                (Adding::No, None) => this.flex().items_center().justify_center().child(mark(
                    Px(96.0),
                    it.border_divider,
                    it.border_divider,
                )),
            })
            .children(self.message(cx));
        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .size_full()
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                if this.settings.is_some() {
                    this.go(Place::All, window, cx);
                }
                // In a narrow window, the form would vanish with its changes.
                if matches!(this.adding, Adding::Form(_))
                    && window.viewport_size().width < px(TWO_PANES)
                {
                    return;
                }
                this.is_item_open = false;
                this.query.update(cx, |it, cx| it.focus(window, cx));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| this.step(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &SelectPrevious, window, cx| this.step(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenItem, window, cx| {
                if this.detail.is_some() {
                    this.is_item_open = true;
                    this.rest(window, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewItem, window, cx| this.add(window, cx)))
            .on_action(cx.listener(|this, _: &EditItem, window, cx| {
                if let (Some(detail), Adding::No) = (&this.detail, &this.adding) {
                    detail.update(cx, |it, cx| it.edit(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &SaveItem, window, cx| {
                if let Adding::Form(form) = &this.adding {
                    form.update(cx, |it, cx| it.save(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &CopyUsername, window, cx| {
                this.copy(&["username", "email", "cardholder_name"], window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPassword, window, cx| {
                this.copy(&["password", "key", "number", "private_key"], window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &CopyCode, window, cx| this.copy(&["totp"], window, cx)),
            )
            .child(nav)
            .map(|this| match &self.settings {
                Some(settings) => {
                    this.child(div().flex_1().min_w_0().h_full().child(settings.clone()))
                }
                None => this
                    .when(has_two_panes || !self.is_item_open, |this| this.child(list))
                    .when(is_detail_shown, |this| this.child(detail)),
            })
    }
}
