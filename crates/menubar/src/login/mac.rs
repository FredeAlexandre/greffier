//! Greffier's login item through ServiceManagement (`SMAppService.mainApp`, macOS 13+).

use objc2_foundation::NSBundle;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use super::{LoginItem, Status};

/// The installed app as a login item of macOS.
pub struct MacLoginItem;

impl LoginItem for MacLoginItem {
    fn status(&self) -> Status {
        // Not an app bundle (`cargo run`): macOS can't open it at login.
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return Status::Unavailable;
        }
        // SAFETY: class method with no argument; `status` reads the service's state.
        let status = unsafe { SMAppService::mainAppService().status() };
        match status {
            SMAppServiceStatus::Enabled => Status::On,
            SMAppServiceStatus::RequiresApproval => Status::NeedsApproval,
            // An app that never registered reads « not found » rather than « not registered »
            // (seen on macOS 27): registering works all the same.
            _ => Status::Off,
        }
    }

    fn register(&self) -> Result<(), String> {
        // SAFETY: the main app's service, registered for the current user.
        unsafe { SMAppService::mainAppService().registerAndReturnError() }.map_err(|e| e.localizedDescription().to_string())
    }

    fn unregister(&self) -> Result<(), String> {
        // SAFETY: as `register`.
        unsafe { SMAppService::mainAppService().unregisterAndReturnError() }.map_err(|e| e.localizedDescription().to_string())
    }

    fn open_system_settings(&self) {
        // SAFETY: class method with no argument.
        unsafe { SMAppService::openSystemSettingsLoginItems() };
    }
}
