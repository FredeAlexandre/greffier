//! Black bars: what a screen fitted in a picture of another aspect ratio leaves black, on two
//! sides. The smoke tests tell which screen a picture shows by them, in the recorded file and in
//! the recording page's preview. Pure computation, tested here by `cargo test` (the smoke tests
//! themselves are ignored).

/// Under this, a screen has no bars to tell it by (the scaler blurs their inner edge).
pub const MIN_BAR: usize = 8;

/// The black bars of a screen of `screen` (width, height, in any unit) fitted in a picture of
/// `(w, h)` pixels: (left and right, top and bottom), in pixels.
pub fn bars(screen: (f64, f64), (w, h): (usize, usize)) -> (usize, usize) {
    let scale = (w as f64 / screen.0).min(h as f64 / screen.1);
    (((w as f64 - screen.0 * scale) / 2.0) as usize, ((h as f64 - screen.1 * scale) / 2.0) as usize)
}

/// The brightest value inside `bars` (left and right, top and bottom) of a `(w, h)` picture of
/// `channels` bytes a pixel, rows top first: 1 for gray, 4 for RGBA (the alpha left out). 2 px
/// from their inner edge for the scaler's blur; `None` if the screen has no bars (under
/// [`MIN_BAR`]).
pub fn brightest_in_bars(pixels: &[u8], channels: usize, (w, h): (usize, usize), (bar_x, bar_y): (usize, usize)) -> Option<u8> {
    assert_eq!(pixels.len(), w * h * channels, "a {w}×{h} picture of {channels} channels");
    if bar_x.max(bar_y) < MIN_BAR {
        return None;
    }
    let inside = |x: usize, y: usize| if bar_y >= bar_x { y < bar_y - 2 || y >= h - bar_y + 2 } else { x < bar_x - 2 || x >= w - bar_x + 2 };
    let colour = channels.min(3);
    pixels.chunks(channels).enumerate().filter(|(i, _)| inside(i % w, i / w)).flat_map(|(_, px)| px[..colour].iter().copied()).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `(w, h)` picture of `channels` bytes a pixel: black in `bars`, `value` elsewhere, the
    /// alpha (4 channels) opaque.
    fn letterboxed(channels: usize, (w, h): (usize, usize), (bar_x, bar_y): (usize, usize), value: u8) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(w * h * channels);
        for y in 0..h {
            for x in 0..w {
                let black = x < bar_x || x >= w - bar_x || y < bar_y || y >= h - bar_y;
                let v = if black { 0 } else { value };
                pixels.extend((0..channels).map(|c| if c == 3 { 255 } else { v }));
            }
        }
        pixels
    }

    fn set(pixels: &mut [u8], channels: usize, w: usize, (x, y): (usize, usize), value: [u8; 3]) {
        let i = (y * w + x) * channels;
        pixels[i..i + channels.min(3)].copy_from_slice(&value[..channels.min(3)]);
    }

    #[test]
    fn a_screen_fitted_in_a_picture_of_another_aspect_ratio_has_bars_on_two_sides() {
        // The VM: its 1024 × 768 screen in the 1280 × 1024 frame of a larger virtual screen.
        assert_eq!(bars((1024.0, 768.0), (1280, 1024)), (0, 32));
        assert_eq!(bars((1280.0, 1024.0), (1280, 1024)), (0, 0));
        // The same screen in that frame's preview (450 × 360): the bars scale with the picture.
        assert_eq!(bars((1024.0, 768.0), (450, 360)), (0, 11));
        // A 4:3 screen in a 16:9 frame: bars left and right.
        assert_eq!(bars((1024.0, 768.0), (1920, 1080)), (240, 0));
        // Points or pixels: only the screen's aspect ratio counts.
        assert_eq!(bars((2048.0, 1536.0), (1280, 1024)), (0, 32));
    }

    #[test]
    fn the_bars_of_a_letterboxed_picture_are_black_its_picture_is_not() {
        for channels in [1, 4] {
            let (size, own) = ((450, 360), (0, 11));
            let picture = letterboxed(channels, size, own, 200);
            assert_eq!(brightest_in_bars(&picture, channels, size, own), Some(0), "{channels} channels: its own bars are black (opaque alpha left out)");
            // A screen that fills the picture: the same bands are lit.
            let full = letterboxed(channels, size, (0, 0), 200);
            assert_eq!(brightest_in_bars(&full, channels, size, own), Some(200), "{channels} channels");
        }
    }

    #[test]
    fn left_and_right_bars_are_read_when_they_are_the_wider() {
        let (size, own) = ((64, 16), (12, 0));
        let mut picture = letterboxed(4, size, own, 180);
        assert_eq!(brightest_in_bars(&picture, 4, size, own), Some(0));
        set(&mut picture, 4, 64, (63, 15), [0, 0, 90]);
        assert_eq!(brightest_in_bars(&picture, 4, size, own), Some(90), "any colour channel counts: a blue pixel in the right bar");
        assert_eq!(brightest_in_bars(&picture, 4, size, (0, 12)), Some(180), "read as top and bottom bars, the picture shows");
    }

    #[test]
    fn the_scalers_blur_at_the_bars_inner_edge_is_left_out() {
        let (size, own) = ((40, 40), (0, 10));
        let mut picture = letterboxed(1, size, own, 255);
        // 1 px and 2 px from the inner edge of the top bar, and of the bottom one: blur.
        for y in [8, 9, 30, 31] {
            set(&mut picture, 1, 40, (20, y), [120, 0, 0]);
        }
        assert_eq!(brightest_in_bars(&picture, 1, size, own), Some(0));
        set(&mut picture, 1, 40, (20, 7), [120, 0, 0]);
        assert_eq!(brightest_in_bars(&picture, 1, size, own), Some(120), "3 px from the edge: in the bar");
    }

    #[test]
    fn bars_too_thin_to_tell_a_screen_by_give_nothing() {
        let picture = letterboxed(1, (40, 40), (0, 0), 255);
        assert_eq!(brightest_in_bars(&picture, 1, (40, 40), (0, 7)), None);
        assert_eq!(brightest_in_bars(&picture, 1, (40, 40), (7, 0)), None);
        assert_eq!(brightest_in_bars(&picture, 1, (40, 40), (0, MIN_BAR)), Some(255), "8 px: bars");
    }
}
