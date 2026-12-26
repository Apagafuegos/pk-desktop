//! The desktop app of Oriel: its windows and views. Everything else is in `oriel-services`.

mod app;
mod copying;
mod opening;
mod shared;
pub mod shell;
pub mod texts;
mod views;
mod windows;

pub use app::App;

/// What the views talk to.
pub type Services =
    oriel_services::bridge::ServiceHandle<oriel_services::Service, oriel_services::Event>;
