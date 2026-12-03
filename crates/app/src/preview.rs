//! The recording page's preview: the screen the recording follows, as it is being recorded, so
//! that the user sees which screen goes into the file. While the page shows, the app asks the core
//! for a newer picture every [`PREVIEW_INTERVAL`] (the capture scales it down then, on this thread)
//! and hands it to Rune only when it is new: no picture is converted or uploaded twice.

use greffier_core::Greffier;
use greffier_core::adapters::PREVIEW_INTERVAL;
use rune::Pixels;

/// The aspect ratio shown before the first picture: a 16:10 screen.
const WAITING_ASPECT: f32 = 16.0 / 10.0;

pub struct Preview {
    /// The picture Rune draws; replaced in place, picture after picture.
    pub pixels: Pixels,
    /// The last picture's sequence (0: none yet).
    pub sequence: u64,
    /// The last picture's size, in pixels.
    pub size: Option<(u32, u32)>,
    /// The app's clock at which a new picture is next asked for.
    due: f64,
}

impl Default for Preview {
    fn default() -> Preview {
        Preview { pixels: Pixels::new(), sequence: 0, size: None, due: 0.0 }
    }
}

impl Preview {
    /// Asks the core for a newer picture if [`PREVIEW_INTERVAL`] has passed on the app's clock
    /// (in seconds) since the last time it did. True when the picture's size changed: the page
    /// lays out again; a new picture alone redraws without the view running again.
    pub fn refresh(&mut self, core: &mut Greffier, clock: f64) -> bool {
        if clock < self.due {
            return false;
        }
        // On a regular grid, so that wakes a little late still make five pictures a second.
        self.due = (self.due + PREVIEW_INTERVAL).max(clock);
        let Some(frame) = core.preview(self.sequence) else { return false };
        self.sequence = frame.sequence;
        let size = Some((frame.width, frame.height));
        self.pixels.set(frame.width, frame.height, frame.rgba);
        let resized = self.size != size;
        self.size = size;
        resized
    }

    /// Forgets the recording's pictures (it stopped): the next one starts from nothing, not from
    /// the last picture of this one.
    pub fn clear(&mut self) {
        if self.sequence != 0 || self.size.is_some() {
            *self = Preview::default();
        }
    }

    /// Width over height of the picture, or of a usual screen before the first one.
    pub fn aspect(&self) -> f32 {
        match self.size {
            Some((w, h)) if w > 0 && h > 0 => w as f32 / h as f32,
            _ => WAITING_ASPECT,
        }
    }
}
