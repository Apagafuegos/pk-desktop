//! What a form has besides lines of text.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Context, ElementId, Entity, Focusable, Role, SharedString, Toggled, Window, div};
use gpui_component::input::{Textarea, TextareaState};
use oriel_theme::{Px, radius, space, typography};

use crate::{Typeset, focus_ring, icon, palette, u};

/// The state of a field for several lines, which grows with them.
pub fn text_area<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Entity<TextareaState> {
    cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 12))
}

/// Several lines of text that the user can change, with their label above.
#[derive(IntoElement)]
pub struct TextArea {
    state: Entity<TextareaState>,
    label: SharedString,
    is_code: bool,
}

impl TextArea {
    pub fn new(state: &Entity<TextareaState>, label: impl Into<SharedString>) -> Self {
        Self {
            state: state.clone(),
            label: label.into(),
            is_code: false,
        }
    }
    /// For text in which letters that look alike matter.
    #[must_use]
    pub fn code(mut self, is_code: bool) -> Self {
        self.is_code = is_code;
        self
    }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let it = palette(cx);
        let is_focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let style = if self.is_code {
            &typography::SECRET
        } else {
            &typography::BODY
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(u(space::X1))
            .child(
                div()
                    .typeset(&typography::LABEL)
                    .text_color(it.text_muted)
                    .child(self.label.clone()),
            )
            .child(
                div()
                    .px(u(space::X3))
                    .py(u(space::X2))
                    .rounded(u(radius::MD))
                    .border_1()
                    .border_color(it.border_control)
                    .bg(it.surface_raised)
                    .when(is_focused, |this| {
                        this.shadow(focus_ring(it.focus, it.surface_base))
                    })
                    .child(
                        Textarea::new(&self.state)
                            .appearance(false)
                            .aria_label(self.label)
                            .p_0()
                            .typeset(style),
                    ),
            )
    }
}

type OnToggle = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// Something that is so or not.
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    label: SharedString,
    is_on: bool,
    on_toggle: OnToggle,
}

impl Checkbox {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        is_on: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            is_on,
            on_toggle: Box::new(on_toggle),
        }
    }
}

impl RenderOnce for Checkbox {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let it = palette(cx);
        let (is_on, run) = (self.is_on, self.on_toggle);
        let square = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(u(Px(20.0)))
            .rounded(u(radius::SM))
            .border_1()
            .border_color(if is_on {
                it.primary_bg
            } else {
                it.border_control
            })
            .bg(if is_on {
                it.primary_bg
            } else {
                it.surface_raised
            })
            .when(is_on, |this| {
                this.child(icon("action.confirm", it.primary_fg).size(u(Px(14.0))))
            });
        div()
            .id(self.id)
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
            .flex()
            .items_center()
            .gap(u(space::X2))
            .min_h(u(space::X8))
            .rounded(u(radius::SM))
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(move |this| this.shadow(focus_ring(it.focus, it.surface_base)))
            .on_click(move |_, window, cx| run(!is_on, window, cx))
            .child(square)
            .child(div().typeset(&typography::BODY).min_w_0().child(self.label))
    }
}

type OnChoose = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// One of a few, or several of them, all visible.
#[derive(IntoElement)]
pub struct Choices {
    id: &'static str,
    at: usize,
    label: SharedString,
    options: Vec<SharedString>,
    chosen: Vec<usize>,
    is_several: bool,
    is_label_hidden: bool,
    on_choose: OnChoose,
}

impl Choices {
    /// `at` tells apart several with the same `id`.
    pub fn new(
        (id, at): (&'static str, usize),
        label: impl Into<SharedString>,
        options: Vec<SharedString>,
        chosen: Option<usize>,
        on_choose: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            at,
            label: label.into(),
            options,
            chosen: chosen.into_iter().collect(),
            is_several: false,
            is_label_hidden: false,
            on_choose: Rc::new(on_choose),
        }
    }

    /// Each can be chosen, whatever the others are. Choosing one again takes it back.
    #[must_use]
    pub fn several(mut self, chosen: Vec<usize>) -> Self {
        self.chosen = chosen;
        self.is_several = true;
        self
    }

    /// Only for people who cannot see that the options say it already.
    #[must_use]
    pub const fn label_hidden(mut self) -> Self {
        self.is_label_hidden = true;
        self
    }
}

impl RenderOnce for Choices {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let it = palette(cx);
        let options = self.options.into_iter().enumerate().map(|(at, label)| {
            let is_chosen = self.chosen.contains(&at);
            let choose = self.on_choose.clone();
            div()
                .id(at)
                .role(if self.is_several {
                    Role::CheckBox
                } else {
                    Role::RadioButton
                })
                .aria_label(label.clone())
                .aria_toggled(if is_chosen {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .flex()
                .items_center()
                .min_h(u(space::X8))
                .max_w_full()
                .px(u(space::X3))
                .rounded(u(radius::MD))
                .border_1()
                .border_color(if is_chosen {
                    it.primary_bg
                } else {
                    it.border_control
                })
                .typeset(&typography::LABEL)
                .map(|this| {
                    if is_chosen {
                        this.bg(it.primary_bg).text_color(it.primary_fg)
                    } else {
                        this.bg(it.surface_raised)
                            .hover(move |this| this.bg(it.surface_subtle))
                    }
                })
                .tab_index(0)
                .cursor_pointer()
                .focus_visible(move |this| this.shadow(focus_ring(it.focus, it.surface_base)))
                .on_click(move |_, window, cx| choose(at, window, cx))
                .child(div().min_w_0().truncate().child(label))
        });
        div()
            .id((self.id, self.at))
            .role(if self.is_several {
                Role::Group
            } else {
                Role::RadioGroup
            })
            .aria_label(self.label.clone())
            .flex()
            .flex_col()
            .w_full()
            .gap(u(space::X1))
            .when(!self.is_label_hidden, |this| {
                this.child(
                    div()
                        .typeset(&typography::LABEL)
                        .text_color(it.text_muted)
                        .child(self.label),
                )
            })
            .child(div().flex().flex_wrap().gap(u(space::X2)).children(options))
    }
}
