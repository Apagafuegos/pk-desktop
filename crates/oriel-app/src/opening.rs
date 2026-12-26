//! Goes to the website of a login, in the browser that can fill it in if there is one.

use oriel_services::requests::OpenAndFill;
use oriel_ui::gpui::{App, SharedString, Task};
use oriel_ui::host_of;

use crate::Services;
use crate::shared::Shared;
use crate::texts::{Text, named, t};

/// What a browser can open. Items may have other addresses, such as those of apps.
pub fn web_address(text: &str) -> Option<String> {
    host_of(text)?;
    Some(if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    })
}

/// What the button for it says.
pub fn label(services: &Services, cx: &mut App) -> SharedString {
    let shared = Shared::of(services, cx);
    t(if shared.browsers.read(cx).is_connected() {
        Text::LauncherFill
    } else {
        Text::ItemOpen
    })
}

/// Gives something to tell the user. `None` if the address was only opened.
pub fn open(
    services: &Services,
    item_id: &str,
    address: String,
    cx: &App,
) -> Task<Option<SharedString>> {
    let answer = services.call(OpenAndFill {
        item_id: item_id.to_owned(),
        uri: address.clone(),
    });
    cx.spawn(async move |cx| {
        if let Ok(Some(browser)) = answer.await {
            return Some(named(Text::LauncherOpened, &browser));
        }
        cx.update(|cx| cx.open_url(&address));
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_websites_are_opened() {
        let is = |text: &str, address: &str| web_address(text).as_deref() == Some(address);
        assert!(is("example.com/a", "https://example.com/a"));
        assert!(is("http://192.168.1.20:8080", "http://192.168.1.20:8080"));
        for other in [
            "androidapp://com.example",
            "file:///etc/passwd",
            "two words",
            "",
        ] {
            assert_eq!(web_address(other), None, "{other}");
        }
    }
}
