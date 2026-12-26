//! One item: all its fields, with the secret ones concealed until the user asks for them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use oriel_services::requests::{Confirm, GetCode, GetDetail, GetDraft, Restore, Reveal, Trash};
use oriel_services::{
    Draft, Field, FieldValue, Index, ItemDetail, ItemKind, ItemSummary, Secret, ServiceError,
};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    Animation, AnimationExt, AnyElement, Context, Entity, EventEmitter, Role, ScrollHandle,
    SharedString, Subscription, Task, Window, div,
};
use oriel_ui::{
    Button, ButtonKind, IconButton, InputEvent, InputState, Moves, Px, Scrollbar, TextField,
    Typeset, conceal_later, concealed, icon, mark, masked_input, notice, palette, radius, ring,
    space, typography, u,
};

use super::eye;
use super::look::{copy_label, labels, main_field, signs, tile_of};
use crate::Services;
use crate::copying::{Copying, LookAt, Told, keys};
use crate::opening::{self, web_address};
use crate::shared::Shared;
use crate::texts::{Message, Text, error_text, field_label, m, named, seconds, t};

/// Longer lines are hard to read, and take the buttons far from their values.
const WIDTH: f32 = 720.0;
/// The width of the label column.
const LABEL_WIDTH: f32 = 176.0;
/// As wide as the form that unlocks the vault.
const FORM_WIDTH: f32 = 360.0;
const TILE: f32 = 60.0;
/// A bank card is this wide, and as high as real ones are.
const CARD: f32 = 340.0;
const CARD_HEIGHT: f32 = 214.0;

pub enum DetailEvent {
    Back,
    /// Needs the user, so it has to be on the screen.
    Show,
    /// The user wants to change the item.
    Edit(Box<Draft>),
}
impl EventEmitter<DetailEvent> for Detail {}

pub struct Detail {
    services: Services,
    copying: Entity<Copying>,
    /// What the list knows. It is there from the start.
    summary: ItemSummary,
    index: Arc<Index>,
    item: Option<ItemDetail>,
    error: Option<SharedString>,
    /// Shows a button that goes back to the list.
    pub can_go_back: bool,
    /// There is room for the labels beside the values.
    pub is_wide: bool,
    /// The master password, for an item that asks for it.
    password: Entity<InputState>,
    is_password_shown: bool,
    /// Below the password, where the user is looking.
    password_error: Option<SharedString>,
    is_busy: bool,
    /// The user has to say yes before the item goes to the trash.
    is_deleting: bool,
    scroll: ScrollHandle,
    /// The secrets that are shown right now, each with the task that hides it again.
    revealed: HashMap<String, (Secret, Task<()>)>,
    /// The one-time code of this moment.
    code: Option<Secret>,
    /// The seconds left on it.
    code_left: u64,
    code_period: u64,
    /// How many codes there have been.
    code_count: usize,
    code_error: Option<SharedString>,
    /// Goes up when the item is read, so that an answer to an older read no longer counts.
    visit: u64,
    /// Goes up when everything is concealed, so that a reveal in flight no longer counts.
    hide: u64,
    /// Goes up when the code task is replaced.
    code_visit: u64,
    _enter: Vec<Subscription>,
    _activation: Vec<Subscription>,
}

impl Detail {
    pub fn new(
        services: Services,
        copying: Entity<Copying>,
        summary: ItemSummary,
        index: Arc<Index>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            services,
            copying,
            summary,
            index,
            item: None,
            error: None,
            can_go_back: false,
            is_wide: true,
            password: masked_input(window, cx),
            is_password_shown: false,
            password_error: None,
            is_busy: false,
            is_deleting: false,
            scroll: ScrollHandle::new(),
            revealed: HashMap::new(),
            code: None,
            code_left: 0,
            code_period: 30,
            code_count: 0,
            code_error: None,
            visit: 0,
            hide: 0,
            code_visit: 0,
            _enter: Vec::new(),
            _activation: Vec::new(),
        };
        this.listen(window, cx);
        this.load(cx);
        cx.subscribe(&this.copying, |this, _, LookAt(item_id), cx| {
            if *item_id == this.summary.id {
                this.load(cx);
            }
        })
        .detach();
        cx.observe(&this.copying, |_, _, cx| cx.notify()).detach();
        // What the button for the website does depends on them.
        let browsers = Shared::of(&this.services, cx).browsers;
        cx.observe(&browsers, |_, _, cx| cx.notify()).detach();
        this._activation = vec![cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.conceal_all(cx);
            }
        })];
        this
    }

    /// The enter key in the password field confirms the item.
    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.password.clone();
        self._enter = vec![
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.confirm(window, cx);
                }
            }),
        ];
    }

    /// After a change of the vault.
    pub fn renew(&mut self, summary: ItemSummary, index: Arc<Index>, cx: &mut Context<Self>) {
        self.summary = summary;
        self.index = index;
        self.load(cx);
    }

    /// Reads the item again.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.visit += 1;
        self.hide += 1;
        self.revealed.clear();
        self.code = None;
        self.code_left = 0;
        self.code_error = None;
        self.error = None;
        self.password_error = None;
        if self.is_in_trash() {
            // There is nothing to see until it is taken out.
            self.item = None;
            return cx.notify();
        }
        let item = self.services.call(GetDetail(self.summary.id.clone()));
        let visit = self.visit;
        cx.spawn(async move |this, cx| {
            let item = item.await;
            let _ = this.update(cx, |this, cx| {
                if this.visit != visit {
                    return;
                }
                match item {
                    Ok(item) => {
                        let has_code = item.fields.iter().any(|it| it.value == FieldValue::Code);
                        let is_open = !item.needs_confirmation;
                        this.item = Some(item);
                        if has_code && is_open {
                            this.start_code(cx);
                        }
                    }
                    // The shell is about to show the door.
                    Err(ServiceError::VaultLocked) => {}
                    Err(error) => {
                        this.item = None;
                        this.error = Some(error_text(error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    const fn is_in_trash(&self) -> bool {
        self.summary.deleted_at.is_some()
    }

    /// Asks for everything in the item, to change it.
    pub fn edit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = &self.item else { return };
        if matches!(item.kind, ItemKind::Other(_)) {
            return;
        }
        if item.needs_confirmation {
            cx.emit(DetailEvent::Show);
            return self.password.update(cx, |it, cx| it.focus(window, cx));
        }
        let draft = self.services.call(GetDraft(self.summary.id.clone()));
        let visit = self.visit;
        cx.spawn(async move |this, cx| {
            let draft = draft.await;
            let _ = this.update(cx, |this, cx| match draft {
                _ if this.visit != visit => {}
                Ok(draft) => cx.emit(DetailEvent::Edit(Box::new(draft))),
                Err(ServiceError::ConfirmationNeeded) => this.load(cx),
                Err(error) => {
                    this.error = Some(error_text(error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub fn id(&self) -> &str {
        &self.summary.id
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.item.is_some()
    }

    /// Moves the item to the trash, or takes it out again. The list hears of it by itself.
    pub fn move_item(&mut self, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        let id = self.summary.id.clone();
        let (services, is_in_trash) = (self.services.clone(), self.is_in_trash());
        self.is_busy = true;
        self.is_deleting = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = if is_in_trash {
                services.call(Restore(id)).await
            } else {
                services.call(Trash(id)).await
            };
            let _ = this.update(cx, |this, cx| {
                this.is_busy = false;
                this.error = answer.err().map(error_text);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks before the item goes to the trash.
    fn delete_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_deleting {
            return None;
        }
        let it = palette(cx);
        let question = div()
            .id("delete-question")
            .role(Role::Alert)
            .flex()
            .flex_col()
            .gap(u(space::X3))
            .p(u(space::X4))
            .mb(u(space::X4))
            .rounded(u(radius::XL))
            .border_1()
            .border_color(it.border_control)
            .bg(it.surface_raised)
            .child(
                div()
                    .typeset(&typography::BODY_STRONG)
                    .child(named(Text::ItemDeleteConfirm, &self.summary.name)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(space::X2))
                    .child(
                        Button::new("delete-yes", t(Text::ItemToTrash), ButtonKind::Danger)
                            .on_click(cx.listener(|this, _, _, cx| this.move_item(cx))),
                    )
                    .child(
                        Button::new("delete-no", m(Message::ActionCancel), ButtonKind::Quiet)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.is_deleting = false;
                                cx.notify();
                            })),
                    ),
            );
        Some(question.into_any_element())
    }

    /// Asks for the code now, and again whenever it has run out.
    fn start_code(&mut self, cx: &mut Context<Self>) {
        self.code_visit += 1;
        let (visit, code_visit) = (self.visit, self.code_visit);
        let item_id = self.summary.id.clone();
        let services = self.services.clone();
        cx.spawn(async move |this, cx| {
            let mut left = 0;
            loop {
                if left == 0 {
                    let answer = services.call(GetCode(item_id.clone())).await;
                    let state = this.update(cx, |this, cx| {
                        if this.visit != visit || this.code_visit != code_visit {
                            return None;
                        }
                        cx.notify();
                        match answer {
                            Ok(code) => {
                                this.code_left = code.remaining_secs;
                                this.code_period = code.period_secs.max(1);
                                this.code_count += 1;
                                this.code = Some(code.text);
                                this.code_error = None;
                                Some(this.code_left)
                            }
                            Err(error) => {
                                this.code = None;
                                this.code_error = Some(error_text(error));
                                None
                            }
                        }
                    });
                    match state {
                        Ok(Some(it)) => left = it,
                        _ => return,
                    }
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                left = left.saturating_sub(1);
                let state = this.update(cx, |this, cx| {
                    if this.visit != visit || this.code_visit != code_visit {
                        return false;
                    }
                    this.code_left = left;
                    cx.notify();
                    true
                });
                if !matches!(state, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Proves the master password of an item that asks for it.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        let password = Secret::new(self.password.read(cx).value().to_string());
        let answer = self.services.call(Confirm {
            item_id: self.summary.id.clone(),
            password,
        });
        self.is_busy = true;
        self.password_error = None;
        let visit = self.visit;
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                // The password does not stay for another try.
                this.password = masked_input(window, cx);
                this.is_password_shown = false;
                this.listen(window, cx);
                if this.visit == visit {
                    match answer {
                        Ok(()) => this.load(cx),
                        Err(ServiceError::AuthenticationFailed) => {
                            this.password_error = Some(m(Message::UnlockWrongPassword));
                            this.password.update(cx, |it, cx| it.focus(window, cx));
                        }
                        Err(error) => this.password_error = Some(error_text(error)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the secret of a field, or hides it again if it is already shown.
    fn toggle(&mut self, field: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.revealed.remove(field).is_some() {
            cx.notify();
            return;
        }
        let answer = self.services.call(Reveal {
            item_id: self.summary.id.clone(),
            field: field.to_owned(),
        });
        let (visit, hide) = (self.visit, self.hide);
        let field = field.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.visit != visit || this.hide != hide {
                    return;
                }
                let secret = match answer {
                    Ok(secret) => secret,
                    // The last confirmation no longer counts, so the item asks again.
                    Err(ServiceError::ConfirmationNeeded) => return this.load(cx),
                    Err(error) => {
                        this.error = Some(error_text(error));
                        return cx.notify();
                    }
                };
                // The secret hides itself again after a while.
                let id = field.clone();
                let task = conceal_later(cx, move |this, cx| {
                    this.revealed.remove(&id);
                    cx.notify();
                });
                this.revealed.insert(field, (secret, task));
                cx.notify();
            });
        })
        .detach();
    }

    /// Hides every secret at once, as when the window goes to the back.
    fn conceal_all(&mut self, cx: &mut Context<Self>) {
        // Also without any, because one may be on its way.
        self.hide += 1;
        self.revealed.clear();
        cx.notify();
    }

    /// Copies one field.
    fn copy(&self, field_id: String, label: SharedString, is_secret: bool, cx: &mut Context<Self>) {
        let item_id = self.summary.id.clone();
        self.copying.update(cx, |it, cx| {
            it.copy(&item_id, &field_id, label, is_secret, cx);
        });
    }

    /// Copies the first of these fields that the item has.
    pub fn copy_first(&self, fields: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = &self.item else {
            return;
        };
        let found = fields
            .iter()
            .find_map(|name| item.fields.iter().find(|it| it.id == *name));
        let Some(field) = found else {
            return;
        };
        if item.needs_confirmation && field.value.is_secret() {
            cx.emit(DetailEvent::Show);
            return self.password.update(cx, |it, cx| it.focus(window, cx));
        }
        let label = label_of(field);
        let (field_id, is_secret) = (field.id.clone(), field.value.is_secret());
        self.copy(field_id, label, is_secret, cx);
    }

    /// The name of the item, what it is sorted under, and the way back.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let item = &self.summary;
        let back = self.can_go_back.then(|| {
            IconButton::new("back", "action.back", t(Text::ItemBack))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(DetailEvent::Back)))
        });
        let name = div()
            .flex()
            .items_center()
            .gap(u(space::X2))
            .child(
                div()
                    .id("detail-name")
                    .role(Role::Heading)
                    .typeset(&typography::HEADING)
                    .min_w_0()
                    .child(item.name.clone()),
            )
            .children(signs(item, cx));
        div()
            .flex()
            .items_center()
            .gap(u(space::X4))
            .pb(u(space::X5))
            .children(back)
            .child(tile_of(item, Px(TILE), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(u(space::X1))
                    .typeset(&typography::LABEL)
                    .text_color(it.text_muted)
                    .child(name.text_color(it.text_default))
                    .children(labels(item, &self.index, cx)),
            )
            .children(self.item.as_ref().map(|item| {
                let is_known = !matches!(item.kind, ItemKind::Other(_));
                div()
                    .flex()
                    .flex_none()
                    .gap(u(space::X1))
                    .when(is_known, |this| {
                        this.child(
                            IconButton::new("edit", "action.edit", t(Text::ItemEdit))
                                .keys(keys("E", cx))
                                .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                        )
                    })
                    .child(
                        IconButton::new("delete", "vault.trash", t(Text::ItemToTrash)).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.is_deleting = !this.is_deleting;
                                this.scroll.set_offset(Default::default());
                                cx.notify();
                            }),
                        ),
                    )
            }))
            .enters("header", space::X2)
            .into_any_element()
    }

    fn open(&self, address: String, cx: &mut Context<Self>) {
        let told = opening::open(&self.services, &self.summary.id, address, cx);
        let copying = self.copying.clone();
        cx.spawn(async move |_, cx| {
            if let Some(told) = told.await {
                copying.update(cx, |_, cx| cx.emit(Told(told)));
            }
        })
        .detach();
    }

    /// What people mostly come for.
    fn main_actions(&self, item: &ItemDetail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut buttons = Vec::new();
        if let Some(id) = main_field(&item.kind)
            && let Some(field) = item.fields.iter().find(|it| it.id == id)
        {
            let image = self.copy_image(id, cx);
            buttons.push(
                Button::new("copy-main", copy_label(&field.id), ButtonKind::Primary)
                    .icon(image)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.copy_first(&[id], window, cx)),
                    )
                    .into_any_element(),
            );
        }
        let addresses = item.fields.iter().filter_map(|it| match &it.value {
            FieldValue::Address(value) => web_address(value),
            _ => None,
        });
        if let Some(address) = addresses.into_iter().next() {
            buttons.push(
                Button::new(
                    "open",
                    opening::label(&self.services, cx),
                    ButtonKind::Secondary,
                )
                .icon("action.openExternal")
                .on_click(cx.listener(move |this, _, _, cx| this.open(address.clone(), cx)))
                .into_any_element(),
            );
        }
        if buttons.is_empty() {
            return None;
        }
        let row = div().flex().flex_wrap().gap(u(space::X2));
        Some(row.children(buttons).into_any_element())
    }

    fn copy_image(&self, field: &str, cx: &Context<Self>) -> &'static str {
        if self.copying.read(cx).is_done(&self.summary.id, field) {
            "action.copied"
        } else {
            "action.copy"
        }
    }

    /// A payment card as it looks in a wallet. The fields below it say the same.
    fn bank_card(&self, item: &ItemDetail, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let text = |id: &str| {
            item.fields.iter().find_map(|it| match &it.value {
                FieldValue::Text(value) if it.id == id => Some(value.clone()),
                _ => None,
            })
        };
        let subtitle = self.summary.subtitle.as_deref().unwrap_or_default();
        let last = subtitle.split_once('*').map_or("••••", |it| it.1);
        let number = match self.revealed.get("number") {
            Some((number, _)) => grouped(number.as_str()),
            None => format!("•••• •••• •••• {last}"),
        };
        let faint = it.mark_middle.opacity(0.07);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .justify_between()
            .w(u(Px(CARD)))
            .max_w_full()
            .h(u(Px(CARD_HEIGHT)))
            .p(u(space::X5))
            .rounded(u(radius::XL))
            .overflow_hidden()
            .bg(it.brand)
            .border_1()
            .border_color(it.brand_active)
            .text_color(it.mark_middle)
            .child(
                div()
                    .absolute()
                    .left(u(Px((CARD - 400.0) / 2.0)))
                    .top(u(Px((CARD_HEIGHT - 400.0) / 2.0)))
                    .child(mark(Px(400.0), faint, faint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .typeset(&typography::TITLE)
                    .child(text("brand").unwrap_or_default())
                    .child(mark(Px(30.0), it.mark_side, it.mark_middle)),
            )
            .child(
                div()
                    .typeset(&typography::SECRET)
                    .text_size(u(Px(20.0)))
                    .child(number),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(u(space::X4))
                    .typeset(&typography::LABEL)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(text("cardholder_name").unwrap_or_default()),
                    )
                    .child(
                        div()
                            .typeset(&typography::SECRET)
                            .child(text("expires").map_or_else(String::new, |it| short_date(&it))),
                    ),
            )
            .into_any_element()
    }

    /// The master password, for an item that asks for it.
    fn confirm_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_shown = self.is_password_shown;
        let show =
            eye("show-password", is_shown).on_click(cx.listener(move |this, _, window, cx| {
                this.is_password_shown = !is_shown;
                let field = &this.password;
                field.update(cx, |it, cx| it.set_masked(is_shown, window, cx));
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .max_w(u(Px(FORM_WIDTH)))
            .gap(u(space::X3))
            .pb(u(space::X3))
            .child(
                TextField::new(&self.password, m(Message::UnlockMasterPassword))
                    .disabled(self.is_busy)
                    .trailing(show),
            )
            .children(
                self.password_error
                    .clone()
                    .map(|text| notice("confirm-error", text, cx)),
            )
            .child(
                Button::new("confirm", m(Message::UnlockAction), ButtonKind::Primary)
                    .disabled(self.is_busy)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
            )
            .into_any_element()
    }

    /// One field, with its label, its value and its buttons.
    fn row(&self, at: usize, field: &Field, is_wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        let (value, actions) = self.value(at, field, cx);
        let label = div()
            .typeset(&typography::LABEL)
            .text_color(it.text_muted)
            .when(is_wide, |this| this.py(u(Px(6.0))))
            .child(label_of(field));
        // As high as the buttons, so that one line of text is level with them.
        let is_large = field.value == FieldValue::Code;
        let value = div()
            .flex_1()
            .min_w_0()
            .when(!is_large, |this| this.py(u(Px(5.0))))
            .child(value);
        let buttons = div().flex().flex_none().gap(u(space::X1)).children(actions);
        let body = if is_wide {
            div()
                .flex()
                .items_start()
                .gap(u(space::X3))
                .child(label.w(u(Px(LABEL_WIDTH))).flex_none())
                .child(value)
                .child(buttons)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(u(space::X1))
                .child(label)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(u(space::X2))
                        .child(value)
                        .child(buttons),
                )
        };
        body.py(u(space::X2)).into_any_element()
    }

    /// What a field shows, and the buttons that go with it.
    fn value(
        &self,
        at: usize,
        field: &Field,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let it = palette(cx);
        let mut actions = Vec::new();
        let is_locked = self.item.as_ref().is_some_and(|it| it.needs_confirmation);
        if is_locked && field.value.is_secret() {
            let lock = div()
                .id(("locked", at))
                .role(Role::Image)
                .aria_label(t(Text::ItemProtected))
                .flex()
                .items_center()
                .justify_center()
                .size(u(space::X8))
                .child(icon("state.locked", it.text_muted).size(u(Px(16.0))));
            return (self.secret_text(field, cx), vec![lock.into_any_element()]);
        }
        let text = |text: String| {
            div()
                .typeset(&typography::BODY)
                .text_color(it.text_default)
                .child(text)
                .into_any_element()
        };
        let value = match &field.value {
            // Letters that look alike matter in these.
            FieldValue::Text(value) if matches!(&*field.id, "fingerprint" | "public_key") => div()
                .typeset(&typography::SECRET)
                .text_color(it.text_default)
                .child(value.clone())
                .into_any_element(),
            FieldValue::Text(value) => text(value.clone()),
            FieldValue::Address(value) => {
                if let Some(address) = web_address(value) {
                    actions.push(
                        IconButton::new(("open", at), "action.openExternal", t(Text::ItemOpen))
                            .on_click(move |_, _, cx| cx.open_url(&address))
                            .into_any_element(),
                    );
                }
                text(display_address(value))
            }
            FieldValue::Flag(is_set) => {
                let text = if *is_set {
                    t(Text::ValueYes)
                } else {
                    t(Text::ValueNo)
                };
                div()
                    .typeset(&typography::BODY)
                    .child(text)
                    .into_any_element()
            }
            FieldValue::Secret | FieldValue::SecretText => {
                actions.push(self.reveal_button(at, field, cx));
                self.secret_text(field, cx)
            }
            FieldValue::Code => {
                actions.extend(self.countdown(cx));
                self.code_text(cx)
            }
        };
        if !matches!(field.value, FieldValue::Flag(_)) {
            actions.push(self.copy_button(at, field, cx));
        }
        (value, actions)
    }

    fn reveal_button(&self, at: usize, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let (image, label) = if self.revealed.contains_key(&field.id) {
            ("action.conceal", m(Message::ActionConceal))
        } else {
            ("action.reveal", m(Message::ActionReveal))
        };
        let id = field.id.clone();
        IconButton::new(("reveal", at), image, label)
            .on_click(cx.listener(move |this, _, window, cx| this.toggle(&id, window, cx)))
            .into_any_element()
    }

    fn copy_button(&self, at: usize, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let id = field.id.clone();
        let target = label_of(field);
        let is_secret = field.value.is_secret();
        let label = format!("{}: {}", m(Message::ActionCopy), target);
        IconButton::new(("copy", at), self.copy_image(&field.id, cx), label)
            .tip(m(Message::ActionCopy))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.copy(id.clone(), target.clone(), is_secret, cx)
            }))
            .into_any_element()
    }

    fn secret_text(&self, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        match self.revealed.get(&field.id) {
            Some((secret, _)) => div()
                .typeset(&typography::SECRET)
                .child(secret.as_str().to_owned())
                .into_any_element(),
            None => div()
                .typeset(&typography::BODY)
                .text_color(it.text_muted)
                .child(concealed())
                .into_any_element(),
        }
    }

    /// The time that the code is still good for.
    fn countdown(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.code.as_ref()?;
        let it = palette(cx);
        let (left, period) = (self.code_left, self.code_period);
        let part = |left: u64| {
            let left = Duration::from_secs(left).as_secs_f32();
            left / Duration::from_secs(period).as_secs_f32()
        };
        let place = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center();
        let (color, ground) = (it.text_brand, it.surface_subtle);
        let circle = if cx.reduce_motion() {
            place
                .child(ring(part(left), color, ground))
                .into_any_element()
        } else {
            // From one second to the next, so that it is right again after the computer has slept.
            let second = Animation::new(Duration::from_secs(1)).with_max_fps(20.0);
            let (from, to) = (part(left), part(left.saturating_sub(1)));
            place
                .with_animation(("ring", left), second, move |this, at| {
                    this.child(ring(from + (to - from) * at, color, ground))
                })
                .into_any_element()
        };
        Some(
            div()
                .id("countdown")
                .role(Role::Image)
                .aria_label(seconds(Message::TotpExpiresIn, left))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(u(space::X8))
                .child(circle)
                .child(
                    div()
                        .relative()
                        .typeset(&typography::CAPTION)
                        .text_size(u(Px(11.0)))
                        .text_color(it.text_muted)
                        .child(left.to_string()),
                )
                .into_any_element(),
        )
    }

    fn code_text(&self, cx: &mut Context<Self>) -> AnyElement {
        let it = palette(cx);
        match (&self.code, &self.code_error) {
            (Some(code), _) => div()
                .typeset(&typography::SECRET_LARGE)
                .child(spaced(code.as_str()))
                .enters(("code", self.code_count), space::X2)
                .into_any_element(),
            (None, Some(error)) => div()
                .typeset(&typography::BODY)
                .text_color(it.danger)
                .child(error.clone())
                .into_any_element(),
            (None, None) => div()
                .typeset(&typography::BODY)
                .text_color(it.text_muted)
                .child(concealed())
                .into_any_element(),
        }
    }
}

/// What the user calls the field.
fn label_of(field: &Field) -> SharedString {
    match field.name.as_deref() {
        Some(name) if !name.is_empty() => name.to_owned().into(),
        _ => field_label(&field.id),
    }
}

/// Fields that belong together are on one card.
fn group_of(field: &Field) -> u8 {
    match field.id.split('/').next() {
        Some("uri") => 1,
        Some("custom") => 2,
        Some("notes") => 3,
        _ => 0,
    }
}

/// The number of a card as it is on the card, such as `4111 1111 1111 1111`.
fn grouped(number: &str) -> String {
    let digits: Vec<_> = number
        .chars()
        .filter(|it| !matches!(it, ' ' | '-'))
        .collect();
    // American Express has its own: `3782 822463 10005`.
    let gaps: &[usize] = if digits.len() == 15 {
        &[4, 10]
    } else {
        &[4, 8, 12, 16]
    };
    let mut text = String::new();
    for (at, digit) in digits.into_iter().enumerate() {
        if gaps.contains(&at) {
            text.push(' ');
        }
        text.push(digit);
    }
    text
}

/// `04 / 2029` as it is on a card.
fn short_date(text: &str) -> String {
    match text.split_once(" / ") {
        Some((month, year)) if year.len() == 4 && year.is_ascii() => {
            format!("{month}/{}", &year[2..])
        }
        _ => text.to_owned(),
    }
}

/// A web address without its scheme and its last slash, for showing only.
fn display_address(text: &str) -> String {
    let text = text.strip_prefix("https://").unwrap_or(text);
    text.strip_suffix('/').unwrap_or(text).to_owned()
}

/// A one-time code with one space in the middle, such as `123 456`.
fn spaced(text: &str) -> String {
    let count = text.chars().count();
    if count < 2 {
        return text.to_owned();
    }
    let at = text
        .char_indices()
        .nth(count / 2)
        .map_or(text.len(), |it| it.0);
    let (head, tail) = text.split_at(at);
    format!("{head} {tail}")
}

impl Render for Detail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let mut body: Vec<AnyElement> = Vec::new();
        if let Some(item) = &self.item {
            if item.needs_confirmation {
                body.push(self.confirm_form(cx));
            } else {
                body.extend(self.main_actions(item, cx));
            }
            if item.kind == ItemKind::PaymentCard {
                body.push(self.bank_card(item, cx));
            }
            let card = || {
                div()
                    .flex()
                    .flex_col()
                    .px(u(space::X4))
                    .py(u(space::X2))
                    .rounded(u(radius::XL))
                    .border_1()
                    .border_color(it.border_divider)
                    .bg(it.surface_raised)
            };
            let mut at = 0;
            for group in item.fields.chunk_by(|a, b| group_of(a) == group_of(b)) {
                let mut rows = Vec::new();
                for field in group {
                    rows.push(self.row(at, field, self.is_wide, cx));
                    at += 1;
                }
                body.push(card().children(rows).into_any_element());
            }
        }
        let content = div()
            .id("detail")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(u(space::X6))
            // Room for a message, so that it does not cover the last field.
            .pb(u(Px(80.0)))
            .bg(it.surface_base)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(u(Px(WIDTH)))
                    .child(self.header(cx))
                    .children(
                        self.error
                            .clone()
                            .map(|text| notice("detail-error", text, cx)),
                    )
                    .children(self.delete_question(cx))
                    .when(self.is_in_trash(), |this| {
                        let restore =
                            Button::new("restore", t(Text::ItemRestore), ButtonKind::Primary)
                                .icon("action.restore")
                                .disabled(self.is_busy)
                                .on_click(cx.listener(|this, _, _, cx| this.move_item(cx)));
                        this.child(div().flex().child(restore))
                    })
                    .when(self.item.is_some(), |this| {
                        let body = div().flex().flex_col().gap(u(space::X3)).children(body);
                        this.child(body.enters("body", space::X3))
                    }),
            );
        div()
            .relative()
            .size_full()
            .child(content)
            .child(Scrollbar::vertical(&self.scroll).viewport_from_layout())
    }
}
