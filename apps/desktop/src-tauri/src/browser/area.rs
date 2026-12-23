//! Where a page sits in the window, in whole pixels, and the pieces cut out of it.

use serde::Deserialize;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HRGN, RGN_DIFF, SetWindowRgn,
};

/// In CSS pixels from the window's top left, as the interface lays it out.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Rounded {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
}

impl Rounded {
    /// Rounds the edges and not the size, so that the page ends where the interface begins.
    pub fn in_pixels(&self, scale: f64) -> RECT {
        let pixel = |at: f64| (at * scale).round() as i32;
        RECT {
            left: pixel(self.x),
            top: pixel(self.y),
            right: pixel(self.x + self.width.max(0.0)),
            bottom: pixel(self.y + self.height.max(0.0)),
        }
    }
}

/// The page's window without its bottom corners and the holes over it, in pixels from its own top
/// left.
#[derive(Debug, PartialEq)]
pub struct Cut {
    width: i32,
    height: i32,
    corner: i32,
    holes: Vec<(RECT, i32)>,
    is_unseen: bool,
    /// Its top corners are round too.
    pub is_round: bool,
    /// Its right side goes on in something else, so the corner there is square.
    pub is_joined: bool,
}

impl Cut {
    pub fn new(area: &Rounded, holes: &[Rounded], scale: f64) -> Self {
        let radius = |of: &Rounded| (of.radius * scale).round() as i32;
        let page = area.in_pixels(scale);
        let over = |hole: &Rounded| {
            let at = hole.in_pixels(scale);
            let reaches = at.left.max(page.left) < at.right.min(page.right)
                && at.top.max(page.top) < at.bottom.min(page.bottom);
            let own = RECT {
                left: at.left - page.left,
                top: at.top - page.top,
                right: at.right - page.left,
                bottom: at.bottom - page.top,
            };
            reaches.then(|| (own, radius(hole)))
        };
        Self {
            width: page.right - page.left,
            height: page.bottom - page.top,
            corner: radius(area),
            holes: holes.iter().filter_map(over).collect(),
            is_unseen: false,
            is_round: false,
            is_joined: false,
        }
    }

    /// Nothing of the page is left on the screen, while the browser goes on painting it.
    pub fn unseen(area: &Rounded, scale: f64) -> Self {
        Self {
            is_unseen: true,
            ..Self::new(area, &[], scale)
        }
    }

    fn is_whole(&self) -> bool {
        self.corner == 0 && self.holes.is_empty() && !self.is_unseen
    }

    fn region(&self) -> HRGN {
        if self.is_unseen {
            return round_region(&RECT::default(), 0);
        }
        // Starting above the page keeps its top corners square.
        let page = RECT {
            left: 0,
            top: if self.is_round { 0 } else { -2 * self.corner },
            right: self.width + if self.is_joined { 2 * self.corner } else { 0 },
            bottom: self.height,
        };
        let region = round_region(&page, self.corner);
        for (hole, radius) in &self.holes {
            let hole = round_region(hole, *radius);
            // SAFETY: both regions are live and ours.
            unsafe {
                CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
                let _ = DeleteObject(hole.into());
            }
        }
        region
    }

    pub fn apply(&self, window: HWND) {
        let region = (!self.is_whole()).then(|| self.region());
        // SAFETY: the window belongs to this thread. It owns the region once the call succeeds.
        unsafe {
            if SetWindowRgn(window, region, true) == 0
                && let Some(region) = region
            {
                let _ = DeleteObject(region.into());
            }
        }
    }
}

fn round_region(at: &RECT, radius: i32) -> HRGN {
    let round = 2 * radius;
    // SAFETY: plain numbers in, a new region out.
    unsafe {
        if radius == 0 {
            CreateRectRgn(at.left, at.top, at.right, at.bottom)
        } else {
            // Windows leaves the last row and column out of a rounded region.
            CreateRoundRectRgn(at.left, at.top, at.right + 1, at.bottom + 1, round, round)
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Gdi::PtInRegion;

    use super::*;

    fn at(x: f64, y: f64, width: f64, height: f64, radius: f64) -> Rounded {
        Rounded {
            x,
            y,
            width,
            height,
            radius,
        }
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn an_area_in_css_pixels_lands_on_whole_pixels_at_100_125_150_175() {
        let area = at(273.0, 85.0, 1001.0, 607.0, 14.0);
        for (scale, pixels, corner) in [
            (1.0, rect(273, 85, 1274, 692), 14),
            (1.25, rect(341, 106, 1593, 865), 18),
            (1.5, rect(410, 128, 1911, 1038), 21),
            (1.75, rect(478, 149, 2230, 1211), 25),
        ] {
            assert_eq!(area.in_pixels(scale), pixels, "{scale}");
            let cut = Cut::new(&area, &[], scale);
            assert_eq!(cut.width, pixels.right - pixels.left, "{scale}");
            assert_eq!(cut.height, pixels.bottom - pixels.top, "{scale}");
            assert_eq!(cut.corner, corner, "{scale}");
        }
        // Two areas that touch in CSS pixels touch in pixels.
        let beside = at(0.0, 85.0, 273.0, 607.0, 0.0);
        for scale in [1.0, 1.25, 1.5, 1.75] {
            assert_eq!(beside.in_pixels(scale).right, area.in_pixels(scale).left);
        }
        assert_eq!(
            at(10.0, 10.0, -5.0, 0.0, 0.0).in_pixels(1.0),
            rect(10, 10, 10, 10)
        );
    }

    fn shows(cut: &Cut, points: &[(i32, i32)], expected: bool) {
        let region = cut.region();
        for (x, y) in points {
            let inside = unsafe { PtInRegion(region, *x, *y) }.as_bool();
            assert_eq!(inside, expected, "{x}, {y} of {cut:?}");
        }
        let _ = unsafe { DeleteObject(region.into()) };
    }

    #[test]
    fn holes_outside_the_area_are_dropped_and_partial_ones_cut() {
        let area = at(100.0, 100.0, 400.0, 300.0, 0.0);
        let outside = [
            at(0.0, 0.0, 50.0, 50.0, 8.0),
            at(0.0, 100.0, 100.0, 50.0, 8.0),
            at(500.0, 100.0, 50.0, 50.0, 0.0),
            at(200.0, 150.0, 0.0, 50.0, 0.0),
        ];
        let cut = Cut::new(&area, &outside, 1.0);
        assert!(cut.is_whole(), "{cut:?}");
        assert!(Cut::new(&area, &[], 1.0).is_whole());

        // From the tab strip down over the page's top left corner.
        let menu = at(50.0, 60.0, 150.0, 140.0, 10.0);
        let cut = Cut::new(&area, &[outside[0], menu], 1.0);
        assert_eq!(cut.holes, [(rect(-50, -40, 100, 100), 10)]);
        // Its rounded corner is the one inside the page; where the page's edge cuts it, it is square.
        shows(&cut, &[(0, 0), (99, 0), (0, 99), (99, 50), (50, 99)], false);
        shows(&cut, &[(99, 99), (100, 50), (50, 100), (399, 299)], true);

        let cut = Cut::new(&area, &[at(100.0, 100.0, 10.0, 10.0, 0.0)], 1.5);
        shows(&cut, &[(0, 0), (14, 14)], false);
        shows(&cut, &[(15, 0), (0, 15), (599, 449)], true);
    }

    #[test]
    fn a_phones_page_has_four_round_corners() {
        let mut cut = Cut::new(&at(20.0, 30.0, 200.0, 100.0, 14.0), &[], 1.0);
        cut.is_round = true;
        shows(&cut, &[(0, 0), (199, 0), (0, 99), (199, 99)], false);
        shows(&cut, &[(0, 50), (100, 0), (199, 50), (100, 99)], true);
    }

    #[test]
    fn beside_the_tools_the_corner_there_is_square() {
        let mut cut = Cut::new(&at(20.0, 30.0, 200.0, 100.0, 14.0), &[], 1.0);
        cut.is_joined = true;
        shows(&cut, &[(0, 99)], false);
        shows(&cut, &[(0, 0), (199, 0), (199, 99)], true);
    }

    #[test]
    fn only_the_bottom_corners_are_rounded_and_the_edges_stay_whole() {
        let cut = Cut::new(&at(20.0, 30.0, 200.0, 100.0, 14.0), &[], 1.0);
        shows(&cut, &[(0, 99), (199, 99), (2, 97), (197, 97)], false);
        shows(
            &cut,
            &[(0, 0), (199, 0), (0, 80), (199, 80), (20, 99), (179, 99)],
            true,
        );
    }
}
