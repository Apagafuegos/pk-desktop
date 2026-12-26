//! Adds an item, or changes one.

use std::rc::Rc;
use std::sync::Arc;

use oriel_services::generator::{
    PassphraseOptions, PasswordOptions, generate_passphrase, generate_password,
};
use oriel_services::models::{CustomField, CustomFieldKind, ItemData, LoginUri};
use oriel_services::requests::{Confirm, Save};
use oriel_services::{Draft, Index, InputKind, PublicKey, Secret, ServiceError};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, Point, Role, ScrollHandle, SharedString,
    Window, div,
};
use oriel_ui::{
    Button, ButtonKind, Checkbox, Choices, IconButton, InputEvent, InputState, Px, Scrollbar,
    TextArea, TextField, TextareaState, Typeset, concealed, masked_input, notice, palette, radius,
    space, text_area, text_input, typography, u,
};

use super::nav::{icon_of, type_name};
use crate::Services;
use crate::texts::{Message, Text, error_text, input_label, m, named, t};

const WIDTH: f32 = 560.0;
const LENGTHS: [usize; 6] = [12, 16, 20, 24, 32, 64];
const WORDS: [usize; 5] = [4, 5, 6, 7, 8];
const KINDS: [(CustomFieldKind, Text); 3] = [
    (CustomFieldKind::Text, Text::EditKindText),
    (CustomFieldKind::Hidden, Text::EditKindHidden),
    (CustomFieldKind::Boolean, Text::EditKindBoolean),
];

type Then = Rc<dyn Fn(&mut Window, &mut oriel_ui::gpui::App)>;

pub enum FormEvent {
    /// The item with this id is stored.
    Saved(String),
    Closed,
}
impl EventEmitter<FormEvent> for ItemForm {}

#[derive(Clone)]
enum State {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

/// One value of the item.
struct Input {
    name: &'static str,
    kind: InputKind,
    state: State,
    is_shown: bool,
}

struct Site {
    /// Its rule is kept as it is.
    uri: LoginUri,
    state: Entity<InputState>,
}

struct Custom {
    /// Kinds that the form does not know are kept as they are.
    field: CustomField,
    name: Entity<InputState>,
    value: Entity<InputState>,
    is_shown: bool,
}

/// Makes passwords while the form is open. A field that was empty has what it shows. A password that
/// is already there stays until the user takes the new one.
struct Generator {
    /// What was in the field before.
    before: Secret,
    is_passphrase: bool,
    length: usize,
    words: usize,
    has_capitals: bool,
    has_digits: bool,
    has_symbols: bool,
    value: Secret,
}

impl Generator {
    fn new(before: Secret) -> Self {
        let mut this = Self {
            before,
            is_passphrase: false,
            length: 20,
            words: 6,
            has_capitals: true,
            has_digits: true,
            has_symbols: true,
            value: Secret::default(),
        };
        this.again();
        this
    }

    fn is_live(&self) -> bool {
        self.before.is_empty()
    }

    fn again(&mut self) {
        let made = if self.is_passphrase {
            generate_passphrase(&PassphraseOptions {
                words: self.words,
                ..PassphraseOptions::default()
            })
        } else {
            let least = usize::from;
            generate_password(&PasswordOptions {
                length: self.length,
                uppercase: self.has_capitals,
                min_uppercase: least(self.has_capitals),
                digits: self.has_digits,
                min_digits: least(self.has_digits),
                symbols: self.has_symbols,
                min_symbols: least(self.has_symbols),
                ..PasswordOptions::default()
            })
        };
        // Only fails when the system has no random numbers. Then there is nothing to use.
        self.value = Secret::new(made.map(|it| it.expose().to_owned()).unwrap_or_default());
    }
}

pub struct ItemForm {
    services: Services,
    index: Arc<Index>,
    draft: Draft,
    name: Entity<InputState>,
    inputs: Vec<Input>,
    sites: Vec<Site>,
    customs: Vec<Custom>,
    notes: Entity<TextareaState>,
    /// What the user has chosen, if anything.
    folder: Option<Option<String>>,
    reprompt: Option<bool>,
    is_favorite: bool,
    tags: Vec<String>,
    /// A tag that is being typed. Saving adds it too.
    new_tag: Entity<InputState>,
    generator: Option<Generator>,
    name_error: bool,
    key_error: bool,
    error: Option<SharedString>,
    is_busy: bool,
    /// The master password, once it has to be entered again before saving.
    password: Option<Entity<InputState>>,
    /// What the user wanted to do instead, while there are changes that are not saved.
    leaving: Option<Then>,
    scroll: ScrollHandle,
}

impl ItemForm {
    pub fn new(
        services: Services,
        index: Arc<Index>,
        mut draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_new = draft.is_new();
        let inputs = draft
            .inputs()
            .iter()
            .map(|(name, kind)| {
                let text = draft.text(name);
                let state = match kind {
                    InputKind::Line | InputKind::Secret => {
                        State::Line(line(&text, *kind == InputKind::Secret, window, cx))
                    }
                    InputKind::Lines | InputKind::SecretLines => {
                        State::Lines(lines(&text, window, cx))
                    }
                };
                // Several lines cannot be concealed while they are being entered.
                let is_shown = *kind == InputKind::SecretLines && text.is_empty();
                Input {
                    name,
                    kind: *kind,
                    state,
                    is_shown,
                }
            })
            .collect();
        let mut sites = Vec::new();
        if let ItemData::Login(login) = &draft.item.data {
            for uri in &login.uris {
                sites.push(site(uri.clone(), window, cx));
            }
            if is_new {
                sites.push(site(LoginUri::default(), window, cx));
            }
        }
        let fields = draft.item.fields.clone();
        let customs = fields.into_iter().map(|it| custom(it, window, cx));
        let customs = customs.collect();
        let new_tag = tag_input(window, cx);
        let (name, notes) = (draft.item.name.clone(), draft.text("notes"));
        let this = Self {
            services,
            index,
            name: line(&name, false, window, cx),
            inputs,
            sites,
            customs,
            notes: lines(&notes, window, cx),
            is_favorite: draft.item.favorite,
            tags: draft.item.tags.clone(),
            new_tag,
            draft,
            folder: None,
            reprompt: None,
            generator: None,
            name_error: false,
            key_error: false,
            error: None,
            is_busy: false,
            password: None,
            leaving: None,
            scroll: ScrollHandle::new(),
        };
        this.name.update(cx, |it, cx| it.focus(window, cx));
        this
    }

    pub fn set_index(&mut self, index: Arc<Index>, cx: &mut Context<Self>) {
        self.index = index;
        cx.notify();
    }

    /// The draft with everything that is in the fields now.
    fn entered(&self, cx: &Context<Self>) -> Draft {
        let mut draft = self.draft.clone();
        self.name
            .read(cx)
            .value()
            .trim()
            .clone_into(&mut draft.item.name);
        for input in &self.inputs {
            let text = match &input.state {
                State::Line(it) => it.read(cx).value(),
                State::Lines(it) => it.read(cx).value(),
            };
            draft.set_text(input.name, &text);
        }
        draft.set_text("notes", &self.notes.read(cx).value());
        if let Some(folder) = &self.folder {
            draft.item.folder_id.clone_from(folder);
        }
        if let Some(is_protected) = self.reprompt {
            draft.item.reprompt = is_protected;
        }
        draft.item.favorite = self.is_favorite;
        draft.item.tags.clone_from(&self.tags);
        draft.item.tags.extend(self.typed_tag(cx));
        if let ItemData::Login(login) = &mut draft.item.data {
            let sites = self.sites.iter().map(|it| LoginUri {
                uri: it.state.read(cx).value().trim().to_owned(),
                ..it.uri.clone()
            });
            login.uris = sites.filter(|it| !it.uri.is_empty()).collect();
        }
        let customs = self.customs.iter().filter_map(|it| {
            let mut field = it.field.clone();
            if !is_known(&field.kind) {
                return Some(field);
            }
            let (name, value) = (it.name.read(cx).value(), it.value.read(cx).value());
            if field.name.as_deref().unwrap_or_default() != &*name {
                field.name = Some(name.to_string());
            }
            if field.kind != CustomFieldKind::Boolean
                && field.value.as_ref().map_or("", |it| it.expose()) != &*value
            {
                field.value = Some((&*value).into());
            }
            let has_text = !name.trim().is_empty() || !value.trim().is_empty();
            has_text.then_some(field)
        });
        draft.item.fields = customs.collect();
        draft
    }

    pub fn is_new(&self) -> bool {
        self.draft.is_new()
    }

    pub fn is_changed(&self, cx: &Context<Self>) -> bool {
        self.entered(cx).item != self.draft.item
    }

    /// Runs `then` at once, or after the user has decided what becomes of the changes.
    pub fn leave(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_changed(cx) {
            self.leaving = Some(then);
            cx.notify();
        } else {
            cx.emit(FormEvent::Closed);
            window.defer(cx, move |window, cx| then(window, cx));
        }
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let then = self.leaving.take();
        cx.emit(FormEvent::Closed);
        if let Some(then) = then {
            window.defer(cx, move |window, cx| then(window, cx));
        }
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy {
            return;
        }
        if self.password.is_some() {
            return self.confirm(window, cx);
        }
        self.leaving = None;
        self.error = None;
        let draft = self.entered(cx);
        self.name_error = draft.item.name.is_empty();
        self.key_error = match (&draft.item.data, &self.draft.item.data) {
            (ItemData::SshKey(now), ItemData::SshKey(before)) => {
                (now.public_key != before.public_key || draft.is_new())
                    && PublicKey::read(&now.public_key).is_none()
            }
            _ => false,
        };
        cx.notify();
        if self.name_error {
            self.scroll.set_offset(Point::default());
            return self.name.update(cx, |it, cx| it.focus(window, cx));
        }
        if self.key_error {
            self.scroll.set_offset(Point::default());
            let key = self.inputs.iter().find(|it| it.name == "public_key");
            if let Some(State::Lines(key)) = key.map(|it| it.state.clone()) {
                key.update(cx, |it, cx| it.focus(window, cx));
            }
            return;
        }
        self.is_busy = true;
        let answer = self.services.call(Save(draft));
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                match answer {
                    Ok(id) => cx.emit(FormEvent::Saved(id)),
                    Err(ServiceError::ConfirmationNeeded) => this.ask_password(window, cx),
                    Err(error) => this.error = Some(error_text(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The last time counts only for a few minutes, and writing may take longer.
    fn ask_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = masked_input(window, cx);
        cx.subscribe_in(&field, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.confirm(window, cx);
            }
        })
        .detach();
        field.update(cx, |it, cx| it.focus(window, cx));
        self.password = Some(field);
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(field), Some(id)) = (&self.password, self.draft.id()) else {
            return;
        };
        if self.is_busy {
            return;
        }
        let answer = self.services.call(Confirm {
            item_id: id.to_owned(),
            password: Secret::new(field.read(cx).value().to_string()),
        });
        self.is_busy = true;
        self.error = None;
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_busy = false;
                match answer {
                    Ok(()) => {
                        this.password = None;
                        this.save(window, cx);
                    }
                    Err(error) => {
                        this.error = Some(error_text(error));
                        this.ask_password(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn password_field(&self) -> Option<Entity<InputState>> {
        let input = self.inputs.iter().find(|it| it.name == "password")?;
        match &input.state {
            State::Line(state) => Some(state.clone()),
            State::Lines(_) => None,
        }
    }

    fn fill_password(&self, value: &Secret, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.password_field() {
            let value = value.as_str().to_owned();
            field.update(cx, |it, cx| it.set_value(value, window, cx));
        }
    }

    /// Makes another password after `change`.
    fn generate(
        &mut self,
        change: impl FnOnce(&mut Generator),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(it) = &mut self.generator {
            change(it);
            it.again();
            if it.is_live() {
                let value = it.value.clone();
                self.fill_password(&value, window, cx);
            }
        }
        cx.notify();
    }

    /// Closes the generator, with its password in the field.
    pub fn use_generated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(it) = self.generator.take()
            && !it.is_live()
        {
            self.fill_password(&it.value, window, cx);
        }
        cx.notify();
    }

    /// Closing it again brings back what was there, unless the user has typed something else.
    pub fn toggle_generator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.password_field() else {
            return;
        };
        let now = Secret::new(field.read(cx).value().to_string());
        if let Some(it) = self.generator.take() {
            if it.is_live() && now.as_str() == it.value.as_str() {
                self.fill_password(&it.before, window, cx);
            }
        } else {
            self.generator = Some(Generator::new(now));
            self.generate(|_| {}, window, cx);
        }
        cx.notify();
    }

    fn generator(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let it = palette(cx);
        let made = self.generator.as_ref()?;
        let change = |run: fn(&mut Generator, usize)| {
            let this = cx.entity().downgrade();
            move |at: usize, window: &mut Window, cx: &mut oriel_ui::gpui::App| {
                let _ = this.update(cx, |this, cx| {
                    this.generate(|it| run(it, at), window, cx);
                });
            }
        };
        let toggle = |id: &'static str, text, is_on, run: fn(&mut Generator, bool)| {
            let this = cx.entity().downgrade();
            Checkbox::new(id, t(text), is_on, move |is_on, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.generate(|it| run(it, is_on), window, cx);
                });
            })
        };
        let numbers = |all: &[usize]| all.iter().map(|it| it.to_string().into()).collect();
        let options: Vec<AnyElement> = if made.is_passphrase {
            let chosen = WORDS.iter().position(|it| *it == made.words);
            let run = change(|it, at| it.words = WORDS[at]);
            let label = t(Text::GeneratorWords);
            vec![Choices::new(("words", 0), label, numbers(&WORDS), chosen, run).into_any_element()]
        } else {
            let chosen = LENGTHS.iter().position(|it| *it == made.length);
            let run = change(|it, at| it.length = LENGTHS[at]);
            let label = t(Text::GeneratorLength);
            let checks = div()
                .flex()
                .flex_wrap()
                .gap_x(u(space::X5))
                .child(toggle(
                    "capitals",
                    Text::GeneratorUppercase,
                    made.has_capitals,
                    |it, on| it.has_capitals = on,
                ))
                .child(toggle(
                    "digits",
                    Text::GeneratorDigits,
                    made.has_digits,
                    |it, on| it.has_digits = on,
                ))
                .child(toggle(
                    "symbols",
                    Text::GeneratorSymbols,
                    made.has_symbols,
                    |it, on| it.has_symbols = on,
                ));
            vec![
                Choices::new(("length", 0), label, numbers(&LENGTHS), chosen, run)
                    .into_any_element(),
                checks.into_any_element(),
            ]
        };
        let style = Choices::new(
            ("style", 0),
            t(Text::GeneratorTitle),
            vec![t(Text::GeneratorPassword), t(Text::GeneratorPassphrase)],
            Some(usize::from(made.is_passphrase)),
            change(|it, at| it.is_passphrase = at == 1),
        )
        .label_hidden();
        let value = div()
            .flex()
            .items_center()
            .gap(u(space::X2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .typeset(&typography::SECRET)
                    .child(made.value.as_str().to_owned()),
            )
            .child(
                IconButton::new("again", "state.syncing", t(Text::GeneratorAgain))
                    .on_click(cx.listener(|this, _, window, cx| this.generate(|_| {}, window, cx))),
            );
        let label = if made.is_live() {
            Text::GeneratorDone
        } else {
            Text::GeneratorUse
        };
        let panel =
            div()
                .id("generator")
                .role(Role::Group)
                .aria_label(t(Text::GeneratorTitle))
                .flex()
                .flex_col()
                .gap(u(space::X4))
                .p(u(space::X4))
                .rounded(u(radius::LG))
                .bg(it.surface_subtle)
                .child(value)
                .child(style)
                .children(options)
                .child(div().flex().child(
                    Button::new("use", t(label), ButtonKind::Secondary).on_click(
                        cx.listener(|this, _, window, cx| this.use_generated(window, cx)),
                    ),
                ));
        Some(panel.into_any_element())
    }

    /// One value, with the button that shows it.
    fn input(&self, at: usize, input: &Input, cx: &mut Context<Self>) -> AnyElement {
        let is_shown = input.is_shown;
        let label = input_label(input.name);
        match &input.state {
            State::Line(state) if input.kind == InputKind::Secret => {
                let show =
                    IconButton::new(("show", at), image_of(is_shown), eye_label(is_shown))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show(at, !is_shown, window, cx)
                        }));
                let buttons = div()
                    .flex()
                    .when(input.name == "password", |this| {
                        this.child(
                            IconButton::new("generate", "action.generate", t(Text::GeneratorTitle))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_generator(window, cx);
                                })),
                        )
                    })
                    .child(show);
                TextField::new(state, label)
                    .disabled(self.is_busy)
                    .trailing(buttons)
                    .into_any_element()
            }
            State::Line(state) => TextField::new(state, label)
                .disabled(self.is_busy)
                .into_any_element(),
            State::Lines(_) if input.kind == InputKind::SecretLines && !is_shown => {
                let it = palette(cx);
                let show = IconButton::new(("show", at), image_of(false), eye_label(false))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show(at, true, window, cx)),
                    );
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(caption(label, cx))
                            .child(div().text_color(it.text_muted).child(concealed())),
                    )
                    .child(show)
                    .into_any_element()
            }
            State::Lines(state) => TextArea::new(state, label)
                .code(input.name != "bound_domains")
                .into_any_element(),
        }
    }

    fn show(&mut self, at: usize, is_shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.inputs.get_mut(at) {
            input.is_shown = is_shown;
            if let State::Line(state) = &input.state {
                state.update(cx, |it, cx| it.set_masked(!is_shown, window, cx));
            }
        }
        cx.notify();
    }

    fn inputs(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let mut at = 0;
        while let Some(input) = self.inputs.get(at) {
            // Month and year belong together.
            if input.name == "exp_month"
                && let Some(year) = self.inputs.get(at + 1)
            {
                let half = |it| div().flex_1().min_w_0().child(it);
                let (month, year) = (self.input(at, input, cx), self.input(at + 1, year, cx));
                let row = div().flex().gap(u(space::X3));
                rows.push(row.child(half(month)).child(half(year)).into_any_element());
                at += 2;
                continue;
            }
            rows.push(self.input(at, input, cx));
            if input.name == "password" {
                rows.extend(self.generator(cx));
            }
            if input.name == "public_key" && self.key_error {
                let text = t(Text::EditNotPublicKey);
                rows.push(notice("key-error", text, cx).into_any_element());
            }
            at += 1;
        }
        rows
    }

    fn websites(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !matches!(self.draft.item.data, ItemData::Login(_)) {
            return Vec::new();
        }
        let is_only = self.sites.len() == 1;
        let sites = self.sites.iter().enumerate().map(|(at, site)| {
            let value = site.state.read(cx).value();
            let label = input_label("uri");
            let name = if value.is_empty() { &label } else { &value };
            let remove = IconButton::new(
                ("remove-site", at),
                "action.close",
                named(Text::EditRemove, name),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sites.remove(at);
                cx.notify();
            }));
            let is_bare = is_only && value.is_empty();
            TextField::new(&site.state, label)
                .disabled(self.is_busy)
                .when(!is_bare, |this| this.trailing(remove))
                .into_any_element()
        });
        let mut rows: Vec<_> = sites.collect();
        rows.push(at_start(adder("add-site", Text::EditAddWebsite).on_click(
            cx.listener(|this, _, window, cx| {
                let added = site(LoginUri::default(), window, cx);
                added.state.update(cx, |it, cx| it.focus(window, cx));
                this.sites.push(added);
                cx.notify();
            }),
        )));
        vec![group(rows).into_any_element()]
    }

    fn custom(&self, at: usize, custom: &Custom, cx: &mut Context<Self>) -> Option<AnyElement> {
        let it = palette(cx);
        let kind = &custom.field.kind;
        if !is_known(kind) {
            return None;
        }
        let name = custom.name.read(cx).value();
        let name = if name.is_empty() {
            m(Message::ItemTypeCustomField)
        } else {
            name
        };
        let remove = IconButton::new(
            ("remove-field", at),
            "action.close",
            named(Text::EditRemove, &name),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.customs.remove(at);
            cx.notify();
        }));
        let this = cx.entity().downgrade();
        let kinds = Choices::new(
            ("field-kind", at),
            t(Text::EditFieldValue),
            KINDS.iter().map(|it| t(it.1)).collect(),
            KINDS.iter().position(|it| it.0 == *kind),
            move |chosen, window, cx| {
                let _ = this.update(cx, |this, cx| this.set_kind(at, chosen, window, cx));
            },
        );
        let value = match kind {
            CustomFieldKind::Boolean => {
                let is_on = custom
                    .field
                    .value
                    .as_ref()
                    .is_some_and(|it| it.expose() == "true");
                let this = cx.entity().downgrade();
                Checkbox::new(
                    ("field-on", at),
                    t(Text::ValueYes),
                    is_on,
                    move |is_on, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(it) = this.customs.get_mut(at) {
                                it.field.value = Some(if is_on { "true" } else { "false" }.into());
                            }
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
            _ => {
                let is_shown = custom.is_shown;
                let show = (*kind == CustomFieldKind::Hidden).then(|| {
                    IconButton::new(("show-field", at), image_of(is_shown), eye_label(is_shown))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(it) = this.customs.get_mut(at) {
                                it.is_shown = !is_shown;
                                let state = &it.value;
                                state.update(cx, |it, cx| it.set_masked(is_shown, window, cx));
                            }
                            cx.notify();
                        }))
                });
                let field = TextField::new(&custom.value, t(Text::EditFieldValue)).label_hidden();
                match show {
                    Some(show) => field.trailing(show).into_any_element(),
                    None => field.into_any_element(),
                }
            }
        };
        let card = div()
            .flex()
            .flex_col()
            .gap(u(space::X3))
            .p(u(space::X4))
            .rounded(u(radius::LG))
            .border_1()
            .border_color(it.border_divider)
            .child(TextField::new(&custom.name, t(Text::EditFieldName)).trailing(remove))
            .child(kinds)
            .child(value);
        Some(card.into_any_element())
    }

    fn set_kind(&mut self, at: usize, chosen: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(it), Some((kind, _))) = (self.customs.get_mut(at), KINDS.get(chosen)) else {
            return;
        };
        if it.field.kind == *kind {
            return;
        }
        // A yes or no has no text, and a text is no yes or no.
        if *kind == CustomFieldKind::Boolean {
            it.field.value = Some("false".into());
        } else if it.field.kind == CustomFieldKind::Boolean {
            it.field.value = None;
        }
        it.field.kind = kind.clone();
        it.is_shown = false;
        let is_hidden = *kind == CustomFieldKind::Hidden;
        it.value
            .update(cx, |it, cx| it.set_masked(is_hidden, window, cx));
        cx.notify();
    }

    fn customs(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = Vec::new();
        for (at, it) in self.customs.iter().enumerate() {
            rows.extend(self.custom(at, it, cx));
        }
        if !rows.is_empty() {
            rows.insert(
                0,
                div()
                    .id("custom-fields")
                    .role(Role::Heading)
                    .typeset(&typography::BODY_STRONG)
                    .child(t(Text::EditCustomFields))
                    .into_any_element(),
            );
        }
        rows.push(at_start(adder("add-field", Text::EditAddField).on_click(
            cx.listener(|this, _, window, cx| {
                let field = CustomField {
                    name: None,
                    kind: CustomFieldKind::Text,
                    value: None,
                    linked_to: None,
                    extra: Default::default(),
                };
                let added = custom(field, window, cx);
                added.name.update(cx, |it, cx| it.focus(window, cx));
                this.customs.push(added);
                this.scroll.scroll_to_bottom();
                cx.notify();
            }),
        )));
        group(rows)
    }

    fn folder(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let folders = &self.index.folders;
        if folders.is_empty() {
            return None;
        }
        let id = self.folder.as_ref().unwrap_or(&self.draft.item.folder_id);
        let chosen = match id {
            None => Some(0),
            Some(id) => folders.iter().position(|it| it.id == *id).map(|it| it + 1),
        };
        let names = folders.iter().map(|it| it.name.clone().into());
        let names = std::iter::once(t(Text::EditNoFolder))
            .chain(names)
            .collect();
        let this = cx.entity().downgrade();
        let choose = move |at: usize, _: &mut Window, cx: &mut oriel_ui::gpui::App| {
            let _ = this.update(cx, |this, cx| {
                let folder = at.checked_sub(1).and_then(|it| this.index.folders.get(it));
                this.folder = Some(folder.map(|it| it.id.clone()));
                cx.notify();
            });
        };
        let choices = Choices::new(("folder", 0), t(Text::EditFolder), names, chosen, choose);
        Some(choices.into_any_element())
    }

    /// What is in the field for tags, unless the item has that tag. A tag that differs only in its
    /// capitals from one of another item is that one.
    fn typed_tag(&self, cx: &Context<Self>) -> Option<String> {
        let typed = self.new_tag.read(cx).value();
        let low = typed.trim().to_lowercase();
        if low.is_empty() || self.tags.iter().any(|it| it.to_lowercase() == low) {
            return None;
        }
        let mut known = self.index.items.iter().flat_map(|it| &it.tags);
        let known = known.find(|it| it.to_lowercase() == low);
        Some(known.map_or_else(|| typed.trim().to_owned(), Clone::clone))
    }

    fn add_tag(&mut self, tag: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.extend(tag);
        self.new_tag.update(cx, |it, cx| {
            it.set_value("", window, cx);
            it.focus(window, cx);
        });
        cx.notify();
    }

    /// Those of all items, and those of this one.
    fn known_tags(&self) -> Vec<String> {
        let kept = self.index.items.iter().filter(|it| it.deleted_at.is_none());
        let mut known: Vec<_> = kept.flat_map(|it| &it.tags).chain(&self.tags).collect();
        known.sort_by_cached_key(|it| (it.to_lowercase(), (*it).clone()));
        known.dedup();
        known.into_iter().cloned().collect()
    }

    fn toggle_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        if let Some(at) = self.tags.iter().position(|it| it == tag) {
            self.tags.remove(at);
        } else {
            self.tags.push(tag.to_owned());
        }
        cx.notify();
    }

    fn tags(&self, cx: &mut Context<Self>) -> AnyElement {
        let known = self.known_tags();
        let chosen = (0..known.len()).filter(|at| self.tags.contains(&known[*at]));
        let chosen: Vec<_> = chosen.collect();
        let choices = (!known.is_empty()).then(|| {
            let names = known.iter().map(|it| it.clone().into()).collect();
            let this = cx.entity().downgrade();
            let toggle = move |at: usize, _: &mut Window, cx: &mut oriel_ui::gpui::App| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(tag) = known.get(at) {
                        this.toggle_tag(tag, cx);
                    }
                });
            };
            Choices::new(("tag", 0), t(Text::NavTags), names, None, toggle).several(chosen)
        });
        let field = TextField::new(&self.new_tag, t(Text::EditNewTag)).disabled(self.is_busy);
        let field = if self.typed_tag(cx).is_some() {
            let add = IconButton::new("add-tag", "action.add", t(Text::EditAddTag)).on_click(
                cx.listener(|this, _, window, cx| {
                    let tag = this.typed_tag(cx);
                    this.add_tag(tag, window, cx);
                }),
            );
            field.trailing(add)
        } else {
            field
        };
        div()
            .flex()
            .flex_col()
            .gap(u(space::X3))
            .children(choices)
            .child(field)
            .into_any_element()
    }

    /// The way out, always at the bottom.
    fn foot(&self, cx: &mut Context<Self>) -> Div {
        let it = palette(cx);
        let save = |cx: &mut Context<Self>| {
            Button::new("save", m(Message::ActionSave), ButtonKind::Primary)
                .disabled(self.is_busy)
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
        };
        let row = div().flex().flex_wrap().items_center().gap(u(space::X2));
        let row = if self.leaving.is_some() {
            row.child(
                div()
                    .id("leaving")
                    .role(Role::Alert)
                    .typeset(&typography::BODY_STRONG)
                    .w_full()
                    .child(t(Text::EditDiscardConfirm)),
            )
            .child(save(cx))
            .child(
                Button::new("discard", t(Text::EditDiscard), ButtonKind::Danger)
                    .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
            )
            .child(
                Button::new("stay", t(Text::EditKeepEditing), ButtonKind::Quiet).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.leaving = None;
                        cx.notify();
                    }),
                ),
            )
        } else {
            row.child(save(cx)).child(
                Button::new("cancel", m(Message::ActionCancel), ButtonKind::Quiet).on_click(
                    cx.listener(|this, _, window, cx| this.leave(Rc::new(|_, _| ()), window, cx)),
                ),
            )
        };
        let content = div()
            .flex()
            .flex_col()
            .gap(u(space::X3))
            .max_w(u(Px(WIDTH)))
            .children(
                self.password
                    .as_ref()
                    .map(|it| TextField::new(it, m(Message::UnlockMasterPassword))),
            )
            .children(self.error.clone().map(|it| notice("form-error", it, cx)))
            .child(row);
        div()
            .flex_none()
            .px(u(space::X6))
            .py(u(space::X4))
            .border_t_1()
            .border_color(it.border_divider)
            .bg(it.surface_base)
            .child(content)
    }
}

fn is_known(kind: &CustomFieldKind) -> bool {
    KINDS.iter().any(|it| it.0 == *kind)
}

const fn image_of(is_shown: bool) -> &'static str {
    if is_shown {
        "action.conceal"
    } else {
        "action.reveal"
    }
}
fn eye_label(is_shown: bool) -> SharedString {
    m(if is_shown {
        Message::ActionConceal
    } else {
        Message::ActionReveal
    })
}

fn caption(text: SharedString, cx: &Context<ItemForm>) -> Div {
    div()
        .typeset(&typography::LABEL)
        .text_color(palette(cx).text_muted)
        .child(text)
}

fn group(rows: Vec<AnyElement>) -> Div {
    div().flex().flex_col().gap(u(space::X3)).children(rows)
}

fn at_start(button: Button) -> AnyElement {
    div().flex().child(button).into_any_element()
}

fn adder(id: &'static str, text: Text) -> Button {
    Button::new(id, t(text), ButtonKind::Quiet).icon("action.add")
}

/// A field with a text in it. The enter key saves the item.
fn line(
    text: &str,
    is_secret: bool,
    window: &mut Window,
    cx: &mut Context<ItemForm>,
) -> Entity<InputState> {
    let state = if is_secret {
        masked_input(window, cx)
    } else {
        text_input(window, cx)
    };
    state.update(cx, |it, cx| it.set_value(text.to_owned(), window, cx));
    cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
        InputEvent::PressEnter { .. } => this.save(window, cx),
        InputEvent::Change if this.name_error || this.key_error => {
            (this.name_error, this.key_error) = (false, false);
            cx.notify();
        }
        _ => {}
    })
    .detach();
    state
}

/// The enter key adds the tag. Without one it saves, as everywhere else.
fn tag_input(window: &mut Window, cx: &mut Context<ItemForm>) -> Entity<InputState> {
    let state = text_input(window, cx);
    cx.subscribe_in(
        &state,
        window,
        |this, state, event, window, cx| match event {
            InputEvent::PressEnter { .. } if state.read(cx).value().trim().is_empty() => {
                this.save(window, cx);
            }
            InputEvent::PressEnter { .. } => {
                let tag = this.typed_tag(cx);
                this.add_tag(tag, window, cx);
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        },
    )
    .detach();
    state
}

fn lines(text: &str, window: &mut Window, cx: &mut Context<ItemForm>) -> Entity<TextareaState> {
    let state = text_area(window, cx);
    state.update(cx, |it, cx| it.set_value(text.to_owned(), window, cx));
    state
}

fn site(uri: LoginUri, window: &mut Window, cx: &mut Context<ItemForm>) -> Site {
    let state = line(&uri.uri, false, window, cx);
    Site { uri, state }
}

fn custom(field: CustomField, window: &mut Window, cx: &mut Context<ItemForm>) -> Custom {
    let is_hidden = field.kind == CustomFieldKind::Hidden;
    let name = line(field.name.as_deref().unwrap_or_default(), false, window, cx);
    // A yes or no is not text.
    let value = field
        .value
        .as_ref()
        .filter(|_| field.kind != CustomFieldKind::Boolean);
    let value = line(value.map_or("", |it| it.expose()), is_hidden, window, cx);
    Custom {
        field,
        name,
        value,
        is_shown: false,
    }
}

impl Render for ItemForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let kind = self.draft.item.data.kind();
        let title = if self.draft.is_new() {
            type_name(&kind)
        } else {
            t(Text::ItemEdit)
        };
        let header = div()
            .flex()
            .items_center()
            .gap(u(space::X3))
            .child(oriel_ui::icon(icon_of(&kind), it.text_muted))
            .child(
                div()
                    .id("form-title")
                    .role(Role::Heading)
                    .typeset(&typography::HEADING)
                    .child(title),
            );
        let name = group(vec![
            TextField::new(&self.name, t(Text::EditName))
                .disabled(self.is_busy)
                .into_any_element(),
        ])
        .children(
            self.name_error
                .then(|| notice("name-error", t(Text::EditNameNeeded), cx)),
        );
        let this = cx.entity().downgrade();
        let reprompt = Checkbox::new(
            "reprompt",
            t(Text::EditReprompt),
            self.reprompt.unwrap_or(self.draft.item.reprompt),
            move |is_on, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.reprompt = Some(is_on);
                    cx.notify();
                });
            },
        );
        let this = cx.entity().downgrade();
        let favorite = Checkbox::new(
            "favorite",
            t(Text::EditFavorite),
            self.is_favorite,
            move |is_on, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.is_favorite = is_on;
                    cx.notify();
                });
            },
        );
        let notes = TextArea::new(&self.notes, input_label("notes"));
        let fields = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(u(Px(WIDTH)))
            .gap(u(space::X5))
            .child(header)
            .child(name)
            .children(self.inputs(cx))
            .children(self.websites(cx))
            .child(notes)
            .children(self.folder(cx))
            .child(self.tags(cx))
            .child(self.customs(cx))
            .child(favorite)
            .child(reprompt);
        div()
            .key_context("Form")
            .flex()
            .flex_col()
            .size_full()
            .bg(it.surface_base)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("form")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .p(u(space::X6))
                            .child(fields),
                    )
                    .child(Scrollbar::vertical(&self.scroll).viewport_from_layout()),
            )
            .child(self.foot(cx))
    }
}
