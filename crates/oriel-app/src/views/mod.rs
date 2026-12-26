use oriel_ui::IconButton;

use crate::texts::{Message, m};

mod detail;
pub mod door;
mod form;
pub mod launcher;
mod look;
pub mod nav;
pub mod permit;
mod settings;
pub mod window;
pub mod workspace;

/// The button that shows what is in a password field, or hides it again.
fn eye(id: &'static str, is_shown: bool) -> IconButton {
    let (image, label) = if is_shown {
        ("action.conceal", Message::ActionConceal)
    } else {
        ("action.reveal", Message::ActionReveal)
    };
    IconButton::new(id, image, m(label))
}
