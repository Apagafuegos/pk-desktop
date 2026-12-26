//! Which windows there are: the vault, the quick search, or none while the app waits for the
//! hotkey and the browsers.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use oriel_platform::{Hotkey, HotkeyState};
use oriel_services::requests::{GetPreferences, Quit, SetPreferences};
use oriel_services::{Event, Preferences, Show};
use oriel_ui::Root;
use oriel_ui::gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Global, SharedString, SystemNotification,
    TitlebarOptions, WeakEntity, WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px,
    size,
};
use oriel_ui::keymap::QuitApp;

use crate::Services;
use crate::app::explain;
use crate::shared::Shared;
use crate::shell::Shell;
use crate::texts::{Text, named, t};
use crate::views::launcher::Launcher;

const APP: &str = "com.oriel.desktop";
/// Has room for seven whole rows.
const QUICK: (f32, f32) = (760.0, 496.0);

pub struct Windows {
    services: Services,
    main: Option<(WindowHandle<Root>, WeakEntity<Shell>)>,
    quick: Option<AnyWindowHandle>,
    hotkey: Hotkey,
    pub preferences: Preferences,
}

/// `None` in tests, and when the services could not start.
struct Here(Entity<Windows>);
impl Global for Here {}

pub fn windows(cx: &App) -> Option<Entity<Windows>> {
    cx.try_global::<Here>().map(|it| it.0.clone())
}

impl Windows {
    /// Starts with one of the windows.
    pub fn start(services: Services, first: Show, cx: &mut App) {
        let preferences = services.call_blocking(GetPreferences).unwrap_or_default();
        let (pressed, changed) = (services.clone(), services.clone());
        let mut hotkey = Hotkey::new(
            &t(Text::QuickSearch),
            move || pressed.emit(Event::Show(Show::Launcher)),
            move || changed.emit(Event::PreferencesChanged),
        );
        hotkey.set(preferences.hotkey.as_deref());
        let shared = Shared::of(&services, cx);
        let it = cx.new(|_| Self {
            services: services.clone(),
            main: None,
            quick: None,
            hotkey,
            preferences,
        });
        cx.set_global(Here(it));
        let quit = services.clone();
        cx.on_app_quit(move |cx| {
            shared.copying.update(cx, |it, cx| it.clear(cx)).detach();
            // The browsers have to hear of it before the process is gone.
            let _ = quit.call_blocking(Quit);
            async {}
        })
        .detach();
        cx.on_action(|_: &QuitApp, cx| cx.quit());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                rest(cx);
            }
        })
        .detach();
        let mut events = services.events();
        cx.spawn(async move |cx| {
            while let Some(event) = events.next().await {
                cx.update(|cx| match event {
                    Event::Show(Show::Window) | Event::BrowserAsks => open_main(None, cx),
                    Event::Show(Show::Launcher) => toggle_quick(cx),
                    _ => {}
                });
            }
        })
        .detach();
        match first {
            Show::Window => open_main(None, cx),
            Show::Launcher => toggle_quick(cx),
        }
    }

    pub fn hotkey(&self) -> HotkeyState {
        self.hotkey.state()
    }

    pub fn set_hotkey(&mut self, keys: Option<String>) {
        self.hotkey.set(keys.as_deref());
        self.preferences.hotkey = keys;
        self.save();
    }

    /// While the user presses the new keys, the old ones must not do anything.
    pub fn pause_hotkey(&mut self, is_paused: bool) {
        let keys = self.preferences.hotkey.as_deref();
        self.hotkey.set(keys.filter(|_| !is_paused));
    }

    pub fn set_keeps_running(&mut self, keeps_running: bool) {
        self.preferences.keeps_running = keeps_running;
        self.save();
    }

    fn save(&self) {
        let saved = self.services.call(SetPreferences(self.preferences.clone()));
        let services = self.services.clone();
        // Whoever shows them asks again.
        services.emit(Event::PreferencesChanged);
        drop(saved);
    }
}

/// After the last window was closed. Without the hotkey and browsers, nothing would bring it back.
fn rest(cx: &mut App) {
    let Some(windows) = windows(cx) else {
        return cx.quit();
    };
    let it = windows.read(cx);
    let has_browsers = {
        let browsers = cx.try_global::<Shared>().map(|it| it.browsers.clone());
        browsers.is_some_and(|it| !it.read(cx).state.browsers.is_empty())
    };
    let keys = match it.hotkey() {
        HotkeyState::On(keys) => Some(shown_keys(&keys)),
        HotkeyState::BySystem(keys) if !keys.is_empty() => Some(keys.into()),
        _ => None,
    };
    if !it.preferences.keeps_running || (keys.is_none() && !has_browsers) {
        return cx.quit();
    }
    if it.preferences.knows_it_runs {
        return;
    }
    windows.update(cx, |it, _| {
        it.preferences.knows_it_runs = true;
        it.save();
    });
    cx.show_system_notification(SystemNotification {
        tag: "running".into(),
        title: t(Text::AppStillRunning),
        body: keys.map_or_else(SharedString::default, |it| named(Text::AppOpenWith, &it)),
        actions: Vec::new(),
    });
}

/// `ctrl+shift+space` as people write it.
pub fn shown_keys(keys: &str) -> SharedString {
    let is_mac = cfg!(target_os = "macos");
    let parts = keys.split('+').map(|it| match (it, is_mac) {
        ("cmdorctrl" | "super", true) => "⌘".to_owned(),
        ("ctrl", true) => "⌃".to_owned(),
        ("alt", true) => "⌥".to_owned(),
        ("shift", true) => "⇧".to_owned(),
        ("cmdorctrl" | "ctrl", false) => t(Text::KeyCtrl).to_string(),
        ("shift", false) => t(Text::KeyShift).to_string(),
        ("enter", false) => t(Text::KeyEnter).to_string(),
        ("space", _) => t(Text::KeySpace).to_string(),
        ("super", false) => if cfg!(windows) { "Win" } else { "Super" }.to_owned(),
        (key, _) => {
            let mut letters = key.chars();
            let first = letters.next().map(|it| it.to_uppercase().to_string());
            first.unwrap_or_default() + letters.as_str()
        }
    });
    let parts: Vec<_> = parts.collect();
    parts.join(if is_mac { "" } else { "+" }).into()
}

fn options(title: SharedString, wide: f32, high: f32, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(wide), px(high)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            ..TitlebarOptions::default()
        }),
        app_id: Some(APP.to_owned()),
        ..WindowOptions::default()
    }
}

/// The window of the app. `broken` says why there are no services.
pub fn main_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_min_size: Some(size(px(480.0), px(480.0))),
        ..options("Oriel".into(), 1080.0, 720.0, cx)
    }
}

/// Brings the window to the front, or opens it. Shows an item if there is one to show.
pub fn open_main(item: Option<String>, cx: &mut App) {
    let Some(windows) = windows(cx) else { return };
    close_quick(cx);
    if let Some((window, shell)) = windows.read(cx).main.clone() {
        let item = item.clone();
        let is_there = window.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(item) = item {
                let _ = shell.update(cx, |it, cx| it.look_at(item, window, cx));
            }
        });
        if is_there.is_ok() {
            return cx.activate(true);
        }
    }
    let services = windows.read(cx).services.clone();
    let options = main_options(cx);
    let made = Rc::new(RefCell::new(None));
    let keep = made.clone();
    let window = cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new(Ok(services), window, cx));
        if let Some(item) = item {
            shell.update(cx, |it, cx| it.look_at(item, window, cx));
        }
        *keep.borrow_mut() = Some(shell.downgrade());
        cx.new(|cx| Root::new(shell, window, cx))
    });
    cx.spawn(async move |cx| {
        let window = window.await;
        let shell = made.borrow_mut().take();
        cx.update(|cx| {
            match (window, shell) {
                (Ok(window), Some(shell)) => {
                    windows.update(cx, |it, _| it.main = Some((window, shell)));
                    cx.activate(true);
                }
                _ => {
                    explain();
                    cx.quit();
                }
            };
        });
    })
    .detach();
}

pub fn close_quick(cx: &mut App) {
    let Some(windows) = windows(cx) else { return };
    let quick = windows.update(cx, |it, _| it.quick.take());
    if let Some(quick) = quick {
        // It may be in the middle of telling us that it wants to be closed.
        cx.defer(move |cx| {
            let _ = quick.update(cx, |_, window, _| window.remove_window());
        });
    }
}

/// The hotkey opens the quick search, and closes it again.
pub fn toggle_quick(cx: &mut App) {
    let Some(windows) = windows(cx) else { return };
    let is_open = windows.read(cx).quick.is_some_and(|it| {
        it.update(cx, |_, window, _| window.is_window_active())
            .unwrap_or(false)
    });
    close_quick(cx);
    if is_open {
        return;
    }
    let services = windows.read(cx).services.clone();
    let mut options = options(t(Text::QuickSearch), QUICK.0, QUICK.1, cx);
    if let Some(WindowBounds::Windowed(bounds)) = &mut options.window_bounds {
        // Where the eyes are, instead of the exact middle.
        bounds.origin = point(bounds.origin.x, bounds.origin.y * 0.6);
    }
    options.titlebar = None;
    options.is_resizable = false;
    options.is_minimizable = false;
    if cfg!(target_os = "macos") {
        options.kind = WindowKind::PopUp;
    }
    let window = cx.open_window(options, |window, cx| {
        let quick = cx.new(|cx| Launcher::new(services, window, cx));
        cx.new(|cx| Root::new(quick, window, cx))
    });
    cx.spawn(async move |cx| {
        let Ok(window) = window.await else { return };
        cx.update(|cx| {
            windows.update(cx, |it, _| it.quick = Some(window.into()));
            cx.activate(true);
            let _ = window.update(cx, |_, window, _| window.activate_window());
        });
    })
    .detach();
}

/// Gives the notification time to leave, and is long enough to see the window in a test.
pub const SMOKE: Duration = Duration::from_secs(1);
