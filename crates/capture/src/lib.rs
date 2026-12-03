//! Greffier's real capture, on macOS: ScreenCaptureKit for the screen (the active one, with the
//! focus, followed from screen to screen: [`following`]), the Mac audio and the microphone;
//! AVAssetWriter for writing fragmented MP4; the IOKit sleep assertion ([`sleep::KeepAwake`]) that
//! keeps the Mac awake during a recording or processing; the Mac's Trash ([`MacTrash`]), where
//! deleted meetings go; MP4 muxing of imported media ([`MacMp4Muxer`]); the trim of a recording
//! without re-encoding ([`MacTrimmer`]); the notification permission ([`notifications`]).
//! The capture implements [`greffier_core::adapters::Capture`]. `cargo test` only covers the
//! mixing, the choice of the screen to follow and the recording page's [`preview`], which are
//! computation; the rest is covered by the smoke tests (`tests/real_capture.rs`, run on purpose on
//! the Mac with `cargo xtask smoke`).

pub mod following;
pub mod mixing;
pub mod preview;

#[cfg(target_os = "macos")]
mod trash;
#[cfg(target_os = "macos")]
pub mod writer;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mp4_muxing;
#[cfg(target_os = "macos")]
pub mod trim;
#[cfg(target_os = "macos")]
pub mod sleep;
#[cfg(target_os = "macos")]
pub mod notifications;
#[cfg(target_os = "macos")]
pub use trash::MacTrash;
#[cfg(target_os = "macos")]
pub use mp4_muxing::MacMp4Muxer;
#[cfg(target_os = "macos")]
pub use trim::MacTrimmer;
#[cfg(target_os = "macos")]
pub use mac::{MacCapture, frame_size, image_size};
