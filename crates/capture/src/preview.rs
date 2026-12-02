//! The recording page's preview: the latest frame of the recording, scaled down and turned into
//! RGBA on the app thread, a few times a second, while the page shows it. The capture queue only
//! keeps the latest frame (one retain): it never converts anything.
//!
//! The frames are NV12 in video range (`420v`: a full-size luma plane, then a half-size plane of
//! interleaved Cb and Cr) with the BT.709 matrix, both set on the stream's configuration
//! (`mac.rs`; BT.709 is also ScreenCaptureKit's default). Nearest-neighbour sampling is enough for
//! a picture a few hundred points wide.

/// An NV12 frame's planes, as CoreVideo lays them out: each row may be followed by padding.
pub struct Nv12<'a> {
    /// The frame's size in pixels (the luma plane's).
    pub width: usize,
    pub height: usize,
    pub luma: &'a [u8],
    /// Bytes from one luma row to the next.
    pub luma_stride: usize,
    /// Interleaved Cb, Cr, at half the width and half the height.
    pub chroma: &'a [u8],
    pub chroma_stride: usize,
}

/// The preview's size for a `width` × `height` frame: the largest that fits in `bounds` keeping
/// the aspect ratio, with even dimensions, never larger than the frame.
pub fn preview_size(width: usize, height: usize, bounds: (u32, u32)) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let scale = (f64::from(bounds.0) / width as f64).min(f64::from(bounds.1) / height as f64).min(1.0);
    let even = |n: f64| ((n.round() as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

/// A BT.709 video-range sample as sRGB (the frame's transfer function is kept as is).
pub fn rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    // Fixed point, × 1024.
    let y = 1192 * (i32::from(y) - 16);
    let (cb, cr) = (i32::from(cb) - 128, i32::from(cr) - 128);
    let clamp = |v: i32| ((v + 512) >> 10).clamp(0, 255) as u8;
    [clamp(y + 1836 * cr), clamp(y - 218 * cb - 546 * cr), clamp(y + 2163 * cb)]
}

/// The frame scaled down to `size` (nearest neighbour) as opaque RGBA, rows top first. `None` if
/// the planes are too short for the frame.
pub fn to_rgba(frame: &Nv12, size: (u32, u32)) -> Option<Vec<u8>> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let (chroma_w, chroma_h) = (frame.width.div_ceil(2), frame.height.div_ceil(2));
    let fits = |plane: &[u8], stride: usize, row: usize, rows: usize| rows == 0 || stride >= row && plane.len() >= stride * (rows - 1) + row;
    if frame.width == 0 || frame.height == 0 || !fits(frame.luma, frame.luma_stride, frame.width, frame.height) || !fits(frame.chroma, frame.chroma_stride, 2 * chroma_w, chroma_h) {
        return None;
    }
    // The sample at the centre of each output pixel.
    let columns: Vec<usize> = (0..w).map(|x| ((2 * x + 1) * frame.width / (2 * w)).min(frame.width - 1)).collect();
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let sy = ((2 * y + 1) * frame.height / (2 * h)).min(frame.height - 1);
        let luma = &frame.luma[sy * frame.luma_stride..];
        let chroma = &frame.chroma[(sy / 2) * frame.chroma_stride..];
        for &sx in &columns {
            let c = (sx / 2) * 2;
            let [r, g, b] = rgb(luma[sx], chroma[c], chroma[c + 1]);
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic NV12 frame: `luma(x, y)` and `chroma(cx, cy) -> (cb, cr)`, with padded rows.
    fn nv12(width: usize, height: usize, pad: usize, luma: impl Fn(usize, usize) -> u8, chroma: impl Fn(usize, usize) -> (u8, u8)) -> (Vec<u8>, usize, Vec<u8>, usize) {
        let luma_stride = width + pad;
        let chroma_stride = 2 * width.div_ceil(2) + pad;
        let mut y_plane = vec![0xEE; luma_stride * height];
        for y in 0..height {
            for x in 0..width {
                y_plane[y * luma_stride + x] = luma(x, y);
            }
        }
        let mut c_plane = vec![0xEE; chroma_stride * height.div_ceil(2)];
        for cy in 0..height.div_ceil(2) {
            for cx in 0..width.div_ceil(2) {
                let (cb, cr) = chroma(cx, cy);
                c_plane[cy * chroma_stride + 2 * cx] = cb;
                c_plane[cy * chroma_stride + 2 * cx + 1] = cr;
            }
        }
        (y_plane, luma_stride, c_plane, chroma_stride)
    }

    fn pixel(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn the_preview_fits_its_bounds_keeping_the_aspect_ratio_with_even_dimensions() {
        assert_eq!(preview_size(1920, 1080, (480, 360)), (480, 270), "16:9: the width is the limit");
        assert_eq!(preview_size(1728, 1080, (480, 360)), (480, 300), "16:10");
        assert_eq!(preview_size(1662, 1080, (480, 360)), (480, 312));
        assert_eq!(preview_size(1080, 1920, (480, 360)), (202, 360), "portrait: the height is the limit");
        assert_eq!(preview_size(1080, 1080, (480, 360)), (360, 360));
        // Never larger than the frame; odd sizes made even.
        assert_eq!(preview_size(320, 200, (480, 360)), (320, 200));
        assert_eq!(preview_size(301, 201, (480, 360)), (300, 200));
        assert_eq!(preview_size(2, 2, (480, 360)), (2, 2));
        assert_eq!(preview_size(0, 1080, (480, 360)), (0, 0));
    }

    #[test]
    fn video_range_bt709_samples_become_their_srgb_colours() {
        assert_eq!(rgb(16, 128, 128), [0, 0, 0], "video black");
        assert_eq!(rgb(235, 128, 128), [255, 255, 255], "video white");
        assert_eq!(rgb(126, 128, 128), [128, 128, 128], "mid grey");
        // BT.709 primaries in video range (Y, Cb, Cr), within one step.
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        assert!(close(rgb(63, 102, 240), [255, 0, 0]), "red: {:?}", rgb(63, 102, 240));
        assert!(close(rgb(173, 42, 26), [0, 255, 0]), "green: {:?}", rgb(173, 42, 26));
        assert!(close(rgb(32, 240, 118), [0, 0, 255]), "blue: {:?}", rgb(32, 240, 118));
        // Out of range values clamp instead of wrapping.
        assert_eq!(rgb(0, 128, 128), [0, 0, 0]);
        assert_eq!(rgb(255, 128, 128), [255, 255, 255]);
    }

    #[test]
    fn a_frame_scales_down_to_opaque_rgba_sampling_both_planes_through_their_strides() {
        // 8 × 4: left half red, right half blue; padded rows must be skipped.
        let (luma, luma_stride, chroma, chroma_stride) = nv12(8, 4, 16, |x, _| if x < 4 { 63 } else { 32 }, |cx, _| if cx < 2 { (102, 240) } else { (240, 118) });
        let frame = Nv12 { width: 8, height: 4, luma: &luma, luma_stride, chroma: &chroma, chroma_stride };
        let rgba = to_rgba(&frame, (4, 2)).expect("converted");
        assert_eq!(rgba.len(), 4 * 2 * 4);
        for y in 0..2 {
            for x in 0..4 {
                let [r, g, b, a] = pixel(&rgba, 4, x, y);
                assert_eq!(a, 255, "opaque");
                if x < 2 {
                    assert!(r >= 254 && g <= 1 && b <= 1, "red at ({x}, {y}): {r} {g} {b}");
                } else {
                    assert!(r <= 1 && g <= 1 && b >= 254, "blue at ({x}, {y}): {r} {g} {b}");
                }
            }
        }
    }

    #[test]
    fn each_preview_pixel_takes_the_sample_at_its_centre() {
        // A luma ramp along x and down y, neutral chroma: the output picks the centre samples.
        let (luma, luma_stride, chroma, chroma_stride) = nv12(16, 8, 3, |x, y| (16 + x * 10 + y) as u8, |_, _| (128, 128));
        let frame = Nv12 { width: 16, height: 8, luma: &luma, luma_stride, chroma: &chroma, chroma_stride };
        let rgba = to_rgba(&frame, (4, 2)).expect("converted");
        // Output column x samples source column 4x + 2, row y samples 4y + 2.
        for (x, y) in [(0, 0), (3, 0), (1, 1), (3, 1)] {
            let expected = rgb((16 + (4 * x + 2) * 10 + (4 * y + 2)) as u8, 128, 128);
            assert_eq!(pixel(&rgba, 4, x as u32, y as u32)[..3], expected, "({x}, {y})");
        }
        // The same size: every sample, one for one.
        let full = to_rgba(&frame, (16, 8)).expect("converted");
        assert_eq!(pixel(&full, 16, 15, 7)[..3], rgb(16 + 150 + 7, 128, 128));
    }

    #[test]
    fn planes_too_short_for_the_frame_give_no_preview() {
        let (luma, luma_stride, chroma, chroma_stride) = nv12(8, 4, 0, |_, _| 128, |_, _| (128, 128));
        let short = Nv12 { width: 8, height: 4, luma: &luma[..luma.len() - 1], luma_stride, chroma: &chroma, chroma_stride };
        assert_eq!(to_rgba(&short, (4, 2)), None);
        let short = Nv12 { width: 8, height: 4, luma: &luma, luma_stride, chroma: &chroma[..chroma.len() - 1], chroma_stride };
        assert_eq!(to_rgba(&short, (4, 2)), None);
        let narrow = Nv12 { width: 8, height: 4, luma: &luma, luma_stride: 4, chroma: &chroma, chroma_stride };
        assert_eq!(to_rgba(&narrow, (4, 2)), None, "a stride shorter than a row");
        let empty = Nv12 { width: 0, height: 0, luma: &[], luma_stride: 0, chroma: &[], chroma_stride: 0 };
        assert_eq!(to_rgba(&empty, (4, 2)), None);
    }
}
