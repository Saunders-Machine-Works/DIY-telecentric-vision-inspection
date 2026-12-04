//! Digital zoom and pan of the image stage: pure geometry, no drawing, so it is unit-tested.
//!
//! The view is a zoom (screen points per full-resolution image pixel) and the image point shown
//! at the centre of the viewport. Keeping the centre rather than a screen offset means a resized
//! window keeps the same part in view. Zoom is reported to the user against PHYSICAL screen
//! pixels: 100 % means one sensor pixel per screen pixel, whatever the Retina scale factor.
//!
//! Digital zoom only magnifies what the sensor recorded; it never adds measurement resolution
//! (the edge finder already works to ~0.02 px on the full-resolution image). Its job is to let
//! the user aim, inspect an edge, and check a pixel, so past 1:1 the pixels are drawn as sharp
//! squares (nearest neighbour) and, further in, outlined by a grid.
//!
//! Coordinates follow the measurement code: pixel (i, j) is CENTRED on (i, j), so it covers
//! [i - 0.5, i + 0.5]. Edge points and the scan window are drawn in the same coordinates, so at
//! any zoom they sit on the pixels they were measured from.

use eframe::egui::{Pos2, Rect, Vec2};

/// Zoom steps for the +/- buttons and keys, as physical screen pixels per image pixel.
const STEPS: [f32; 21] = [
    1.0 / 16.0,
    1.0 / 12.0,
    1.0 / 8.0,
    1.0 / 6.0,
    1.0 / 4.0,
    1.0 / 3.0,
    1.0 / 2.0,
    2.0 / 3.0,
    1.0,
    1.5,
    2.0,
    3.0,
    4.0,
    6.0,
    8.0,
    12.0,
    16.0,
    24.0,
    32.0,
    48.0,
    64.0,
];
/// Deepest zoom, in physical screen pixels per image pixel.
const MAX_PHYSICAL: f32 = 64.0;
/// Stream full-resolution live frames above this (a half-size frame would be visibly
/// magnified), and drop back to half size only below `HALF_RES_PHYSICAL`, so the camera does not
/// flip resolution while the zoom hovers near one value.
const FULL_RES_PHYSICAL: f32 = 1.0;
const HALF_RES_PHYSICAL: f32 = 0.8;
/// From here on, draw each sensor pixel as a sharp square rather than smoothing between them.
const NEAREST_PHYSICAL: f32 = 2.0;
/// From here on, outline every sensor pixel.
const GRID_PHYSICAL: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Screen points per full-resolution image pixel.
    pub zoom: f32,
    /// Image point (full-resolution pixels) at the centre of the viewport.
    pub center: Vec2,
}

/// The zoom range for an image in a viewport: from half the fit zoom (or 1/16 physical, whichever
/// is smaller) to 64 physical screen pixels per image pixel.
pub fn limits(viewport: Vec2, image: Vec2, ppp: f32) -> (f32, f32) {
    let fit = View::fit(viewport, image).zoom;
    let lo = (fit * 0.5).min(STEPS[0] / ppp);
    (lo, MAX_PHYSICAL / ppp)
}

impl View {
    /// The whole image, centred and as large as fits.
    pub fn fit(viewport: Vec2, image: Vec2) -> View {
        let zoom = (viewport.x / image.x).min(viewport.y / image.y).max(1e-3);
        View {
            zoom,
            center: image * 0.5,
        }
    }

    pub fn to_screen(self, viewport: Rect, img: Vec2) -> Pos2 {
        viewport.center() + (img - self.center) * self.zoom
    }

    pub fn to_image(self, viewport: Rect, p: Pos2) -> Vec2 {
        self.center + (p - viewport.center()) / self.zoom
    }

    /// Where the whole image is drawn: pixel centres at integers, so the outer edges are half a
    /// pixel outside 0 and `image - 1`.
    pub fn image_rect(self, viewport: Rect, image: Vec2) -> Rect {
        Rect::from_min_max(
            self.to_screen(viewport, Vec2::splat(-0.5)),
            self.to_screen(viewport, image - Vec2::splat(0.5)),
        )
    }

    /// Keep the viewport centre on the image, so the part can never be panned out of sight.
    fn clamp(&mut self, image: Vec2) {
        self.center = self.center.clamp(Vec2::ZERO, image);
    }

    /// Zoom by `factor`, keeping the image point under `anchor` (a screen point) where it is.
    pub fn zoom_about(
        &mut self,
        viewport: Rect,
        image: Vec2,
        anchor: Pos2,
        factor: f32,
        (lo, hi): (f32, f32),
    ) {
        let fixed = self.to_image(viewport, anchor);
        self.zoom = (self.zoom * factor).clamp(lo, hi);
        self.center = fixed - (anchor - viewport.center()) / self.zoom;
        self.clamp(image);
    }

    /// Set an absolute zoom, keeping the image point under `anchor` fixed.
    pub fn zoom_to(
        &mut self,
        viewport: Rect,
        image: Vec2,
        anchor: Pos2,
        zoom: f32,
        lim: (f32, f32),
    ) {
        let factor = zoom / self.zoom;
        self.zoom_about(viewport, image, anchor, factor, lim);
    }

    /// Move the picture with the fingers / pointer by `screen_delta` points.
    pub fn pan_by(&mut self, screen_delta: Vec2, image: Vec2) {
        self.center -= screen_delta / self.zoom;
        self.clamp(image);
    }

    /// The view that shows the image box between corners `a` and `b` as large as fits.
    pub fn boxed(viewport: Rect, image: Vec2, a: Vec2, b: Vec2, (lo, hi): (f32, f32)) -> View {
        let size = (b - a).abs().max(Vec2::splat(1.0));
        let zoom = (viewport.width() / size.x)
            .min(viewport.height() / size.y)
            .clamp(lo, hi);
        let mut v = View {
            zoom,
            center: (a + b) * 0.5,
        };
        v.clamp(image);
        v
    }
}

/// The next zoom step above (`up`) or below the current zoom, in screen points per image pixel.
/// A zoom already within 1 % of a step moves to the neighbouring step.
pub fn step(zoom: f32, ppp: f32, up: bool) -> f32 {
    let phys = zoom * ppp;
    let next = if up {
        STEPS.iter().copied().find(|&s| s > phys * 1.01)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < phys / 1.01)
    };
    next.unwrap_or(if up { MAX_PHYSICAL } else { STEPS[0] }) / ppp
}

/// Zoom as shown to the user: percent of one sensor pixel per physical screen pixel.
pub fn percent(zoom: f32, ppp: f32) -> f32 {
    zoom * ppp * 100.0
}

/// Whether live frames should be streamed at full resolution at this zoom, given whether they
/// are now.
pub fn wants_full_res(zoom: f32, ppp: f32, now: bool) -> bool {
    let phys = zoom * ppp;
    if now {
        phys >= HALF_RES_PHYSICAL
    } else {
        phys > FULL_RES_PHYSICAL
    }
}

/// The sensor pixel under image point `p` (pixel centres at integers), if it is on the image.
pub fn pixel_at(p: Vec2, image: Vec2) -> Option<(usize, usize)> {
    let (x, y) = (p.x.round(), p.y.round());
    (x >= 0.0 && y >= 0.0 && x < image.x && y < image.y).then_some((x as usize, y as usize))
}

/// Whether to draw sensor pixels as sharp squares (nearest neighbour) at this zoom.
pub fn sharp_pixels(zoom: f32, ppp: f32) -> bool {
    zoom * ppp >= NEAREST_PHYSICAL
}

/// Whether to outline each sensor pixel at this zoom.
pub fn pixel_grid(zoom: f32, ppp: f32) -> bool {
    zoom * ppp >= GRID_PHYSICAL
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMG: Vec2 = Vec2::new(2448.0, 2048.0);

    fn viewport() -> Rect {
        Rect::from_min_size(Pos2::new(10.0, 40.0), Vec2::new(1200.0, 800.0))
    }

    #[test]
    fn fit_shows_the_whole_image_centred() {
        let v = View::fit(viewport().size(), IMG);
        assert!((v.zoom - 800.0 / 2048.0).abs() < 1e-6); // height limits
        assert_eq!(v.to_screen(viewport(), IMG * 0.5), viewport().center());
        let top_left = v.to_screen(viewport(), Vec2::ZERO);
        assert!((top_left.y - viewport().top()).abs() < 1e-3);
    }

    #[test]
    fn screen_and_image_coordinates_round_trip() {
        let v = View {
            zoom: 3.7,
            center: Vec2::new(1000.0, 900.0),
        };
        let p = Pos2::new(123.0, 456.0);
        let back = v.to_screen(viewport(), v.to_image(viewport(), p));
        assert!((back - p).length() < 1e-3);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor_fixed() {
        let vp = viewport();
        let mut v = View::fit(vp.size(), IMG);
        let cursor = Pos2::new(700.0, 300.0);
        let before = v.to_image(vp, cursor);
        v.zoom_about(vp, IMG, cursor, 6.0, (0.01, 64.0));
        let after = v.to_image(vp, cursor);
        assert!((before - after).length() < 1e-2, "{before:?} vs {after:?}");
        assert!((v.zoom - 6.0 * 800.0 / 2048.0).abs() < 1e-5);
    }

    #[test]
    fn zoom_is_clamped_to_the_limits() {
        let vp = viewport();
        let mut v = View::fit(vp.size(), IMG);
        v.zoom_about(vp, IMG, vp.center(), 1e6, (0.1, 32.0));
        assert_eq!(v.zoom, 32.0);
        v.zoom_about(vp, IMG, vp.center(), 1e-6, (0.1, 32.0));
        assert_eq!(v.zoom, 0.1);
    }

    #[test]
    fn panning_cannot_take_the_image_out_of_view() {
        let mut v = View::fit(viewport().size(), IMG);
        v.pan_by(Vec2::new(1e6, -1e6), IMG);
        // dragging the picture far right/up leaves its left/bottom edge at the viewport centre
        assert_eq!(v.center, Vec2::new(0.0, IMG.y));
        // fingers moving right move the picture right (centre moves left in the image)
        let mut v = View {
            zoom: 2.0,
            center: Vec2::new(1000.0, 1000.0),
        };
        v.pan_by(Vec2::new(40.0, 0.0), IMG);
        assert_eq!(v.center, Vec2::new(980.0, 1000.0));
    }

    #[test]
    fn zoom_box_fills_the_viewport_with_the_box() {
        let vp = viewport();
        // a 120 x 40 px box: width limits (1200/120 = 10) vs height (800/40 = 20)
        let v = View::boxed(
            vp,
            IMG,
            Vec2::new(1300.0, 1020.0),
            Vec2::new(1180.0, 980.0),
            (0.01, 64.0),
        );
        assert_eq!(v.zoom, 10.0);
        assert_eq!(v.center, Vec2::new(1240.0, 1000.0));
        // the box corners land inside the viewport
        assert!(vp.contains(v.to_screen(vp, Vec2::new(1181.0, 981.0))));
        // a box drawn the other way round gives the same view; a degenerate one is clamped
        let same = View::boxed(
            vp,
            IMG,
            Vec2::new(1180.0, 980.0),
            Vec2::new(1300.0, 1020.0),
            (0.01, 64.0),
        );
        assert_eq!(same, v);
        let dot = View::boxed(vp, IMG, Vec2::splat(5.0), Vec2::splat(5.0), (0.01, 16.0));
        assert_eq!(dot.zoom, 16.0);
    }

    #[test]
    fn steps_walk_the_ladder_in_physical_pixels_on_retina() {
        let ppp = 2.0;
        // 100 % on a Retina screen is 0.5 points per image pixel
        assert_eq!(step(0.5, ppp, true), 1.5 / ppp);
        assert_eq!(step(0.5, ppp, false), (2.0 / 3.0) / ppp);
        // between steps, go to the nearest step in that direction
        assert_eq!(step(2.5 / ppp, ppp, true), 3.0 / ppp);
        assert_eq!(step(2.5 / ppp, ppp, false), 2.0 / ppp);
        // ends of the ladder hold
        assert_eq!(step(64.0 / ppp, ppp, true), 64.0 / ppp);
        assert_eq!(step(1.0 / 16.0 / ppp, ppp, false), 1.0 / 16.0 / ppp);
        assert_eq!(percent(0.5, ppp), 100.0);
    }

    #[test]
    fn detail_switches_follow_physical_magnification() {
        // fit on Retina is ~0.78 physical px per image px: a half-size frame is still minified
        assert!(!wants_full_res(0.39, 2.0, false));
        // past 1:1 a half-size frame would be magnified
        assert!(wants_full_res(0.51, 2.0, false));
        // hysteresis: once full, stay full down to 0.8 physical, then drop
        assert!(wants_full_res(0.45, 2.0, true));
        assert!(!wants_full_res(0.39, 2.0, true));
        assert!(!sharp_pixels(0.99, 2.0) && sharp_pixels(1.0, 2.0));
        assert!(!pixel_grid(5.9, 2.0) && pixel_grid(6.0, 2.0));
    }

    #[test]
    fn pixel_centres_sit_on_integer_coordinates() {
        let vp = viewport();
        let v = View {
            zoom: 20.0,
            center: Vec2::new(100.0, 50.0),
        };
        // pixel 100's square is drawn centred where measurements at x = 100.0 are drawn
        let r = v.image_rect(vp, IMG);
        let pixel_100_left = r.left() + 100.0 * v.zoom;
        let centre = pixel_100_left + 0.5 * v.zoom;
        assert!((centre - v.to_screen(vp, Vec2::new(100.0, 50.0)).x).abs() < 1e-3);
        // the readout picks the pixel whose square the pointer is in
        assert_eq!(pixel_at(Vec2::new(100.49, 49.6), IMG), Some((100, 50)));
        assert_eq!(pixel_at(Vec2::new(99.51, 50.0), IMG), Some((100, 50)));
        assert_eq!(pixel_at(Vec2::new(-0.6, 3.0), IMG), None);
        assert_eq!(pixel_at(Vec2::new(2447.4, 3.0), IMG), Some((2447, 3)));
        assert_eq!(pixel_at(Vec2::new(2447.6, 3.0), IMG), None);
    }

    #[test]
    fn limits_allow_fit_and_deep_zoom() {
        let (lo, hi) = limits(Vec2::new(1200.0, 800.0), IMG, 2.0);
        let fit = 800.0 / 2048.0;
        assert!(lo <= fit * 0.5 + 1e-6);
        assert_eq!(hi, 32.0);
    }
}
