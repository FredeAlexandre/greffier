//! « Ouvrir Greffier au démarrage du Mac »: Greffier as a login item of macOS
//! (`SMAppService.mainApp`, macOS 13+), the one System Settings › General › Login Items lists.
//!
//! The setting is not remembered by Greffier: its switch shows the login item's [`Status`] as
//! macOS reports it, so that it stays true to System Settings. What it shows and what a click
//! does are decided here ([`switch`], [`toggle`]); the macOS adapter ([`MacLoginItem`]) only
//! reads and changes the login item.

/// Where the login item stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// macOS does not open Greffier at login.
    Off,
    /// macOS opens Greffier at login.
    On,
    /// Registered, but turned off in System Settings (or waiting for the user's approval there):
    /// only System Settings can turn it on again.
    NeedsApproval,
    /// Not the installed app (`cargo run`), or not macOS: macOS can't open it at login.
    Unavailable,
}

/// The settings switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    pub on: bool,
    /// False: greyed out.
    pub available: bool,
    /// Why the switch is off although it can't simply be turned on.
    pub note: Option<&'static str>,
}

/// What a click on the switch does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Register,
    Unregister,
    /// System Settings › General › Login Items, where the user turns it on again.
    OpenSystemSettings,
    Nothing,
}

/// The switch for a status of the login item.
pub fn switch(status: Status) -> Switch {
    let (on, available, note) = match status {
        Status::On => (true, true, None),
        Status::Off => (false, true, None),
        Status::NeedsApproval => (false, true, Some("Désactivé dans les Réglages Système : clique pour l'y réactiver.")),
        Status::Unavailable => (false, false, Some("Seulement depuis l'app installée dans Applications.")),
    };
    Switch { on, available, note }
}

/// What a click on the switch does, for a status of the login item.
pub fn toggle(status: Status) -> Action {
    match status {
        Status::Off => Action::Register,
        Status::On => Action::Unregister,
        Status::NeedsApproval => Action::OpenSystemSettings,
        Status::Unavailable => Action::Nothing,
    }
}

/// Greffier's login item: macOS's ([`MacLoginItem`]) or a fake in the tests.
pub trait LoginItem {
    fn status(&self) -> Status;
    fn register(&self) -> Result<(), String>;
    fn unregister(&self) -> Result<(), String>;
    /// Opens System Settings › General › Login Items.
    fn open_system_settings(&self);
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::MacLoginItem;
