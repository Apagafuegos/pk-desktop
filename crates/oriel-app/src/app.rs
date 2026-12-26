use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;

use oriel_services::bridge::ServiceRuntime;
use oriel_services::{Event, Service, ServiceError, Show, show_running};
use oriel_ui::Root;
use oriel_ui::gpui::{AppContext, QuitMode, SharedString};

use crate::shell::Shell;
use crate::texts::{Text, error_text, t};
use crate::windows::{SMOKE, Windows, main_options};

/// The app before it has a window.
pub struct App {
    services: Result<ServiceRuntime<Service, Event>, SharedString>,
}

impl App {
    /// Starts the services. If they cannot, the window says why. `None` if the app runs already,
    /// and has come to the front.
    #[must_use]
    pub fn start(first: Show) -> Option<Self> {
        let Some(folder) = oriel_platform::data_folder() else {
            let problem = Err(error_text(ServiceError::Storage));
            return Some(Self { services: problem });
        };
        let services = ServiceRuntime::start(|events| {
            let service = Service::new(&folder, oriel_platform::biometrics(), events)?;
            Ok(service.with_browsers(&folder, &oriel_services::endpoint()))
        });
        if matches!(services, Err(ServiceError::AlreadyRunning)) && show_running(first) {
            return None;
        }
        let services = services.map_err(|error| match error {
            ServiceError::Storage => t(Text::AppFolder)
                .replace("{folder}", &folder.display().to_string())
                .into(),
            error => error_text(error),
        });
        Some(Self { services })
    }

    /// Runs until the user quits it.
    pub fn run(self, first: Show, is_smoke_test: bool) -> ExitCode {
        let has_failed = Rc::new(Cell::new(false));
        let services = self.services.as_ref();
        let services = services.map(ServiceRuntime::handle).map_err(Clone::clone);
        let failed = has_failed.clone();
        oriel_ui::run(move |cx| {
            match services {
                Ok(services) if !is_smoke_test => {
                    cx.set_quit_mode(QuitMode::Explicit);
                    Windows::start(services, first, cx);
                    return;
                }
                _ => {}
            }
            // Only one window, which says what is wrong or is closed right away.
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            let window = cx.open_window(main_options(cx), |window, cx| {
                let shell = cx.new(|cx| Shell::new(services, window, cx));
                cx.new(|cx| Root::new(shell, window, cx))
            });
            cx.spawn(async move |cx| {
                if window.await.is_err() {
                    failed.set(true);
                    explain();
                    cx.update(|cx| cx.quit());
                } else if is_smoke_test {
                    cx.background_executor().timer(SMOKE).await;
                    cx.update(|cx| cx.quit());
                } else {
                    cx.update(|cx| cx.activate(true));
                }
            })
            .detach();
        });
        if has_failed.get() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
}

/// There is no window that could say it.
pub fn explain() {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "Oriel could not open a window. It needs a graphics driver with Vulkan on Linux, \
         Direct3D 11 on Windows or Metal on macOS. Your vault was not changed."
    );
}
