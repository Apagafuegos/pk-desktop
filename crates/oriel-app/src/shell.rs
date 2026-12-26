//! The window: shows the door or the vault, and asks whether a browser may be unlocked.

use oriel_services::requests::{AllowBrowser, GetState};
use oriel_services::{AccountState, Asking, Event, LockReason, Proof};
use oriel_ui::gpui::prelude::*;
use oriel_ui::gpui::{AnyElement, Context, Entity, SharedString, Window, div};
use oriel_ui::keymap::{LockVault, bind_keys};
use oriel_ui::motion::{self, Film};
use oriel_ui::{Appearance, Typeset, palette, set_appearance, space, typography, u};

use crate::Services;
use crate::shared::Shared;
use crate::texts::{Text, error_text, t};
use crate::views::door::{Door, Start};
use crate::views::permit::{Decided, Permit};
use crate::views::window::{closing, opening};
use crate::views::workspace::{SignInAgain, Workspace};

enum Screen {
    /// For the moment until the services have answered.
    Empty,
    Broken(SharedString),
    Door(Entity<Door>),
    Vault(Entity<Workspace>),
}

pub struct Shell {
    services: Option<Services>,
    shared: Option<Shared>,
    screen: Screen,
    /// The app was just started, so the user is there.
    is_new: bool,
    /// The browser that wants to be unlocked, as far as the user can see it here.
    asking: Option<Asking>,
    permit: Option<Entity<Permit>>,
    /// An item to show as soon as the vault is open.
    wanted: Option<String>,
    /// The window that opens into the vault, or closes over it.
    film: Option<Film>,
}

impl Shell {
    pub fn new(
        services: Result<Services, SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        bind_keys(cx);
        cx.observe_window_appearance(window, |_, _, cx| set_appearance(Appearance::System, cx))
            .detach();
        let services = match services {
            Ok(services) => services,
            Err(problem) => {
                return Self {
                    services: None,
                    shared: None,
                    is_new: false,
                    screen: Screen::Broken(problem),
                    asking: None,
                    permit: None,
                    wanted: None,
                    film: None,
                };
            }
        };
        let shared = Shared::of(&services, cx);
        cx.observe_in(&shared.browsers, window, |this, _, window, cx| {
            this.look_who_asks(window, cx);
        })
        .detach();
        let mut events = services.events();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let heard = this.update_in(cx, |this, window, cx| this.hear(event, window, cx));
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.observe_keystrokes(|this, _, _, cx| this.touch(cx))
            .detach();
        let mut this = Self {
            services: Some(services),
            shared: Some(shared),
            screen: Screen::Empty,
            is_new: true,
            asking: None,
            permit: None,
            wanted: None,
            film: None,
        };
        this.show(None, window, cx);
        this
    }

    fn touch(&self, cx: &mut Context<Self>) {
        if let Some(shared) = &self.shared {
            shared.watch.update(cx, |it, _| it.touch());
        }
    }

    fn lock(&mut self, cx: &mut Context<Self>) {
        if let Some(shared) = &self.shared {
            // Nothing of the vault stays on the screen while the services lock it.
            self.screen = Screen::Empty;
            shared
                .watch
                .update(cx, |it, cx| it.lock(LockReason::User, cx));
            cx.notify();
        }
    }

    /// Shows an item, or does so after the user has opened the vault.
    pub fn look_at(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        match &self.screen {
            Screen::Vault(vault) => vault.update(cx, |it, cx| it.look_at(id, window, cx)),
            _ => self.wanted = Some(id),
        }
    }

    /// The door only says who else will be unlocked. In the vault, the user is asked.
    fn look_who_asks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(services), Some(shared)) = (&self.services, &self.shared) else {
            return;
        };
        let asking = shared.browsers.read(cx).state.asking.clone();
        match (&self.screen, asking) {
            (Screen::Door(door), asking) => {
                door.update(cx, |it, cx| it.set_asking(asking.clone(), cx));
                self.asking = asking;
                self.permit = None;
            }
            (Screen::Vault(_), Some(asking)) if self.asking.as_ref() != Some(&asking) => {
                let services = services.clone();
                let permit = cx.new(|cx| Permit::new(services, asking.clone(), window, cx));
                cx.subscribe_in(&permit, window, |this, _, _: &Decided, window, cx| {
                    this.end_permit(window, cx);
                })
                .detach();
                self.asking = Some(asking);
                self.permit = Some(permit);
            }
            (Screen::Vault(_), Some(_)) => {}
            (Screen::Vault(_), None) => {
                self.asking = None;
                self.end_permit(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn end_permit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.permit.take().is_some()
            && let Screen::Vault(vault) = &self.screen
        {
            vault.update(cx, |it, cx| it.rest(window, cx));
        }
        cx.notify();
    }

    /// The user has opened the vault while the door said that this browser comes along.
    fn let_in(&mut self, cx: &mut Context<Self>) {
        if let (Screen::Door(_), Some(asking), Some(services)) =
            (&self.screen, self.asking.take(), &self.services)
        {
            let allow = services.call(AllowBrowser {
                asking: asking.id,
                proof: Proof::Unlocked,
                trusts: false,
            });
            cx.background_spawn(allow).detach();
        }
    }

    fn hear(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Unlocked => {
                self.let_in(cx);
                self.show(None, window, cx);
            }
            Event::Locked(_) | Event::SignedOut => {
                self.screen = Screen::Empty;
                self.permit = None;
                self.asking = None;
                let why = (event == Event::SignedOut).then(|| t(Text::AccountSignedOut));
                self.show(why, window, cx);
            }
            Event::VaultChanged => {
                if let Screen::Vault(vault) = &self.screen {
                    vault.update(cx, |it, cx| it.load(window, cx));
                }
            }
            Event::Online(is_online) => {
                if let Screen::Vault(vault) = &self.screen {
                    vault.update(cx, |it, cx| it.set_online(is_online, cx));
                }
            }
            Event::BrowsersChanged
            | Event::BrowserAsks
            | Event::Show(_)
            | Event::PreferencesChanged => {}
        }
        cx.notify();
    }

    /// The server no longer accepts this device, although the vault is open.
    fn sign_in_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(services) = self.services.clone() else {
            return;
        };
        let state = services.call(GetState);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(AccountState::Unlocked { server, email, .. }) = state.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let start = Start::SignIn(Some((server, email)));
                let door = cx.new(|cx| Door::new(services, start, None, window, cx));
                this.screen = Screen::Door(door);
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows what fits the state of the account.
    fn show(&mut self, why: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(services), Some(shared)) = (self.services.clone(), self.shared.clone()) else {
            return;
        };
        let copying = shared.copying;
        let state = services.call(GetState);
        cx.spawn_in(window, async move |this, cx| {
            let state = state.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let start = match state {
                    Ok(AccountState::Unlocked { needs_sign_in, .. }) => {
                        this.is_new = false;
                        let vault = cx
                            .new(|cx| Workspace::new(services, copying, needs_sign_in, window, cx));
                        cx.subscribe_in(&vault, window, |this, _, _: &SignInAgain, window, cx| {
                            this.sign_in_again(window, cx);
                        })
                        .detach();
                        if let Some(id) = this.wanted.take() {
                            vault.update(cx, |it, cx| it.look_at(id, window, cx));
                        }
                        this.screen = Screen::Vault(vault);
                        this.film = Some(Film::new(motion::OPEN));
                        return this.look_who_asks(window, cx);
                    }
                    Ok(AccountState::Locked {
                        email,
                        retry_at,
                        shortcut,
                        ..
                    }) => Start::Unlock {
                        email,
                        retry_at,
                        shortcut,
                        asks: std::mem::take(&mut this.is_new),
                    },
                    Ok(AccountState::SignedOut(last)) => Start::SignIn(last),
                    Err(error) => {
                        this.screen = Screen::Broken(error_text(error));
                        return cx.notify();
                    }
                };
                // Only after the vault was there.
                this.film = this.film.take().map(|_| Film::new(motion::CLOSE));
                let door = cx.new(|cx| Door::new(services, start, why, window, cx));
                this.screen = Screen::Door(door);
                this.look_who_asks(window, cx);
            });
        })
        .detach();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let it = palette(cx);
        let at = self.film.as_mut().map_or(1.0, |it| it.next(window, cx));
        let screen: AnyElement = match &self.screen {
            Screen::Empty => div().into_any_element(),
            Screen::Broken(problem) => div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .p(u(space::X8))
                .child(problem.clone())
                .into_any_element(),
            Screen::Door(door) => div()
                .relative()
                .size_full()
                .child(door.clone())
                .when(at < 1.0, |this| this.child(closing(at, window, cx)))
                .into_any_element(),
            Screen::Vault(vault) => opening(vault.clone(), at, window, cx),
        };
        div()
            .id("shell")
            .relative()
            .size_full()
            .typeset(&typography::BODY)
            .bg(it.surface_base)
            .text_color(it.text_default)
            .on_mouse_move(cx.listener(|this, _, _, cx| this.touch(cx)))
            .on_scroll(cx.listener(|this, _, _, cx| this.touch(cx)))
            .on_action(cx.listener(|this, _: &LockVault, _, cx| {
                if matches!(this.screen, Screen::Vault(_)) {
                    this.lock(cx);
                }
            }))
            .child(screen)
            .children(self.permit.clone())
    }
}

#[cfg(test)]
mod tests;
