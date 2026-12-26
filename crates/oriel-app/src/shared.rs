//! What all windows share, and what goes on when there is none: locking, clearing the clipboard,
//! and the browsers.

use std::time::{Duration, Instant, SystemTime};

use oriel_services::requests::{GetBrowsers, Lock, Sync};
use oriel_services::{BridgeState, Event, LockReason};
use oriel_ui::gpui::{App, AppContext, Context, Entity, Global};

use crate::Services;
use crate::copying::Copying;

/// How often to look whether the user is still there.
const TICK: Duration = Duration::from_secs(5);
const LOCK_AFTER: Duration = Duration::from_secs(15 * 60);
/// How often to ask the server for changes.
const SYNC_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Shared {
    pub copying: Entity<Copying>,
    pub watch: Entity<Watch>,
    pub browsers: Entity<Browsers>,
}
impl Global for Shared {}

impl Shared {
    /// The same for everybody. The first one makes it.
    pub fn of(services: &Services, cx: &mut App) -> Self {
        if let Some(it) = cx.try_global::<Self>() {
            return it.clone();
        }
        let it = Self {
            copying: cx.new(|cx| Copying::new(services.clone(), cx)),
            watch: cx.new(|cx| Watch::new(services.clone(), cx)),
            browsers: cx.new(|cx| Browsers::new(services.clone(), cx)),
        };
        cx.set_global(it.clone());
        it.listen(services, cx);
        it
    }

    fn listen(&self, services: &Services, cx: &App) {
        let mut events = services.events();
        let it = self.clone();
        cx.spawn(async move |cx| {
            while let Some(event) = events.next().await {
                cx.update(|cx| it.hear(event, cx));
            }
        })
        .detach();
    }

    fn hear(&self, event: Event, cx: &mut App) {
        match event {
            Event::Unlocked => self.watch.update(cx, |it, cx| {
                it.is_open = true;
                it.touch();
                it.sync(cx);
            }),
            Event::Locked(_) | Event::SignedOut => {
                self.watch.update(cx, |it, _| it.is_open = false);
                self.copying.update(cx, |it, cx| it.clear(cx)).detach();
            }
            Event::BrowsersChanged | Event::BrowserAsks => {
                self.browsers.update(cx, |it, cx| it.load(cx));
            }
            Event::VaultChanged | Event::Online(_) | Event::Show(_) | Event::PreferencesChanged => {
            }
        }
    }
}

/// Locks when the user has gone, and after the computer has slept. Asks for changes meanwhile.
pub struct Watch {
    services: Services,
    is_open: bool,
    /// When the user last did something in one of our windows.
    active_at: Instant,
}

impl Watch {
    fn new(services: Services, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let mut clock = SystemTime::now();
            let mut synced = Instant::now();
            loop {
                cx.background_executor().timer(TICK).await;
                let passed = clock.elapsed().unwrap_or(Duration::MAX);
                clock = SystemTime::now();
                let is_sync_due = synced.elapsed() >= SYNC_EVERY;
                let updated = this.update(cx, |this, cx| this.check(passed, is_sync_due, cx));
                if updated.is_err() {
                    return;
                }
                if is_sync_due {
                    synced = Instant::now();
                }
            }
        })
        .detach();
        Self {
            services,
            is_open: false,
            active_at: Instant::now(),
        }
    }

    pub fn touch(&mut self) {
        self.active_at = Instant::now();
    }

    /// `passed` is the time since the last check, which is much longer than usual if the computer
    /// has slept.
    pub fn check(&mut self, passed: Duration, is_sync_due: bool, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        if passed > TICK * 6 {
            self.lock(LockReason::System, cx);
        } else if self.active_at.elapsed() >= LOCK_AFTER {
            self.lock(LockReason::Idle, cx);
        } else if is_sync_due {
            self.sync(cx);
        }
    }

    #[cfg(test)]
    pub fn last_seen_long_ago(&mut self) {
        let long_ago = self.active_at.checked_sub(LOCK_AFTER);
        self.active_at = long_ago.unwrap_or(self.active_at);
    }

    pub fn sync(&self, cx: &mut Context<Self>) {
        // The events say what came of it.
        cx.background_spawn(self.services.call(Sync)).detach();
    }

    pub fn lock(&self, reason: LockReason, cx: &mut Context<Self>) {
        cx.background_spawn(self.services.call(Lock(reason)))
            .detach();
    }
}

/// The browsers as the services know them.
pub struct Browsers {
    services: Services,
    pub state: BridgeState,
}

impl Browsers {
    fn new(services: Services, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            services,
            state: BridgeState::default(),
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let state = self.services.call(GetBrowsers);
        cx.spawn(async move |this, cx| {
            let Ok(state) = state.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.state != state {
                    this.state = state;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether one can fill in a login right now.
    pub fn is_connected(&self) -> bool {
        self.state.browsers.iter().any(|it| it.is_connected)
    }
}
