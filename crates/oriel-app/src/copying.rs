//! Copies values of items, and removes the secret ones from the clipboard again.

use std::sync::Arc;
use std::time::Duration;

use oriel_platform::{Cleared, Clipboard};
use oriel_services::ServiceError;
use oriel_services::requests::Reveal;
use oriel_ui::gpui::{App, AppContext, Context, EventEmitter, SharedString, Task};

use crate::Services;
use crate::texts::{Message, copied, error_text, m, seconds};
use crate::windows::shown_keys;

const CLEAR_AFTER: Duration = Duration::from_secs(30);
/// How long a button says that it has copied.
const DONE_FOR: Duration = Duration::from_millis(1600);

/// Something to tell the user for a moment.
#[derive(Clone)]
pub struct Told(pub SharedString);

pub struct Copying {
    services: Services,
    clipboard: Arc<Clipboard>,
    /// Clears the clipboard later. Copying again starts anew.
    clearing: Option<Task<()>>,
    /// The item and the field that were just copied.
    done: Option<(String, String, Task<()>)>,
}
impl EventEmitter<Told> for Copying {}

/// The user has to look at the item with this id: it wants the master password before it gives away
/// a secret, or it does not have what was asked for.
pub struct LookAt(pub String);
impl EventEmitter<LookAt> for Copying {}

impl Copying {
    pub fn new(services: Services, cx: &mut Context<Self>) -> Self {
        cx.on_app_quit(|this, cx| this.clear(cx)).detach();
        Self {
            services,
            clipboard: Arc::default(),
            clearing: None,
            done: None,
        }
    }

    /// Whether this was copied a moment ago.
    pub fn is_done(&self, item_id: &str, field: &str) -> bool {
        self.done
            .as_ref()
            .is_some_and(|it| it.0 == item_id && it.1 == field)
    }

    fn show_done(&mut self, item_id: String, field: String, cx: &mut Context<Self>) {
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DONE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.done = None;
                cx.notify();
            });
        });
        self.done = Some((item_id, field, hide));
        cx.notify();
    }

    pub fn copy(
        &mut self,
        item_id: &str,
        field: &str,
        label: SharedString,
        is_secret: bool,
        cx: &mut Context<Self>,
    ) {
        let value = self.services.call(Reveal {
            item_id: item_id.to_owned(),
            field: field.to_owned(),
        });
        let clipboard = self.clipboard.clone();
        let (item_id, field) = (item_id.to_owned(), field.to_owned());
        cx.spawn(async move |this, cx| {
            let value = value.await;
            if matches!(
                value,
                Err(ServiceError::ConfirmationNeeded | ServiceError::NotFound)
            ) {
                let _ = this.update(cx, |_, cx| cx.emit(LookAt(item_id)));
                return;
            }
            let mut is_done = false;
            let text = match value {
                Ok(text) => {
                    let copy = move || clipboard.copy(&text, is_secret);
                    let answer = cx.background_spawn(async move { copy() }).await;
                    is_done = answer.is_ok();
                    match answer {
                        Ok(()) if is_secret => {
                            let clears = seconds(Message::ClipboardClearsIn, CLEAR_AFTER.as_secs());
                            format!("{}. {clears}", copied(&label)).into()
                        }
                        Ok(()) => copied(&label),
                        Err(_) => error_text(ServiceError::Stopped),
                    }
                }
                Err(error) => error_text(error),
            };
            let _ = this.update(cx, |this, cx| {
                // Something that is not a secret has replaced the last one, so nothing is left to
                // clear either.
                this.clearing = is_secret.then(|| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(CLEAR_AFTER).await;
                        let Ok(clear) = this.update(cx, |this, cx| this.clear(cx)) else {
                            return;
                        };
                        clear.await;
                    })
                });
                if is_done {
                    this.show_done(item_id, field, cx);
                }
                cx.emit(Told(text));
            });
        })
        .detach();
    }

    /// Clears at once, as when the vault is locked.
    pub fn clear(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let clipboard = self.clipboard.clone();
        let cleared = cx.background_spawn(async move { clipboard.clear() });
        cx.spawn(async move |this, cx| {
            let text = match cleared.await {
                Cleared::Done => m(Message::ClipboardCleared),
                Cleared::Unknown => m(Message::ClipboardNotCleared),
                Cleared::Nothing | Cleared::Replaced => return,
            };
            let _ = this.update(cx, |_, cx| cx.emit(Told(text)));
        })
    }
}

/// How a shortcut is written on this system, such as `Ctrl+L`.
pub fn keys(key: &str, _: &App) -> SharedString {
    shown_keys(&format!("cmdorctrl+{}", key.to_lowercase()))
}
