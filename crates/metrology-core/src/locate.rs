//! Where the part is in the image, and what its silhouette is made of, so scan windows can
//! follow a part that sits a little differently each time and be placed from a drawing's sizes.
//!
//! The part stands vertically with its free end up (the fixture holds it from below). Its
//! position is the top end (the first image row where the silhouette starts) and the centre line
//! just below it; a window taught on one part is moved by the difference on the next.
//!
//! Its silhouette, row by row, splits into sections: steady runs of one width (a plain
//! diameter) and runs whose width rises and falls tooth by tooth (a thread). Everything else
//! (chamfers, shoulders, grooves) belongs to neither.

use crate::diameter::{DiameterWindow, PixelToMm};
use crate::image::ImageView;

/// Rows in a row that must all hold the part for its top end to count (dust and fibres are
/// shorter).
const SETTLE_ROWS: usize = 10;
/// Rows below the top end whose centres give the centre line.
const CENTRE_ROWS: (usize, usize) = (20, 120);
/// Least contrast (gray levels) across a row, and least fraction of its brightest value, for
/// it to be scanned for a part at all: the part is dark, uneven light is not.
const MIN_CONTRAST: f32 = 20.0;
const MIN_DARKNESS: f32 = 0.4;
/// Dark pixels a part shows inside each edge at least (a speck of dust is narrower).
const MIN_DARK_PX: usize = 8;
/// Fewest rows of a plain section; how far a row's width and each edge may differ from the
/// last `TRACK_ROWS` rows of it; how many differing rows in a row are skipped as dust.
const MIN_PLAIN_ROWS: usize = 20;
const STEADY_MM: f64 = 0.015;
const EDGE_PX: f64 = 1.0;
const TRACK_ROWS: usize = 10;
const MAX_OUTLIERS: usize = 2;
/// A thread turns at least this many times on each edge, by at least this much.
const MIN_THREAD_TURNS: usize = 4;
const TOOTH_MM: f64 = 0.05;
/// Background kept on each side of a section's widest edges in its window, pixels: the
/// diameter scan judges the light this far out.
const SIDE_MARGIN: usize = 80;

/// Where the part is: the image row of its top end and the column of its centre line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartPosition {
    pub top_row: usize,
    pub centre_col: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocateError {
    /// No row of the image holds a part.
    NoPart,
    /// The part reaches the top of the image, so it has no end to follow.
    NoTopEnd,
}

impl LocateError {
    /// Fixed upper-case word for machines.
    pub fn code(&self) -> &'static str {
        "PART_NOT_FOUND"
    }
}

impl std::fmt::Display for LocateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocateError::NoPart => write!(f, "no part found in the image"),
            LocateError::NoTopEnd => write!(
                f,
                "the part reaches the top of the image: its end cannot be found"
            ),
        }
    }
}

/// The silhouette edges of image row `y` in pixels, if the row holds a part: the first and
/// last crossings of the level half way between the row's darkest and brightest values, each
/// with at least `MIN_DARK_PX` dark pixels on its inner side (so a speck is skipped), placed
/// between pixels by linear interpolation. Unlike the measuring edge finder this needs no
/// share of the row to be dark, so a thin part is found too.
fn row_edges(img: &ImageView, y: usize) -> Option<(f64, f64)> {
    let row = img.row(y);
    let (lo, hi) = row
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    // most rows above the part are background, perhaps unevenly lit: no part there
    if hi - lo < MIN_CONTRAST.max(MIN_DARKNESS * hi) {
        return None;
    }
    let level = 0.5 * (lo + hi);
    let dark = |range: std::ops::Range<usize>| range.into_iter().all(|i| row[i] < level);
    let n = row.len();
    let cross = |i: usize| f64::from(row[i] - level) / f64::from(row[i] - row[i + 1]);
    let left = (0..n.saturating_sub(MIN_DARK_PX + 1))
        .find(|&i| row[i] >= level && dark(i + 1..i + 1 + MIN_DARK_PX))?;
    let right = (MIN_DARK_PX..n - 1)
        .rev()
        .find(|&i| row[i + 1] >= level && dark(i + 1 - MIN_DARK_PX..i + 1))?;
    (right > left).then(|| (left as f64 + cross(left), right as f64 + cross(right)))
}

/// Find the part: its top end and centre line.
pub fn find_part(img: &ImageView) -> Result<PartPosition, LocateError> {
    let h = img.height();
    let mut run = 0;
    let mut top = None;
    for y in 0..h {
        if row_edges(img, y).is_some() {
            run += 1;
            if run == SETTLE_ROWS {
                top = Some(y + 1 - SETTLE_ROWS);
                break;
            }
        } else {
            run = 0;
        }
    }
    let top = top.ok_or(LocateError::NoPart)?;
    if top == 0 {
        return Err(LocateError::NoTopEnd);
    }
    let rows = (top + CENTRE_ROWS.0).min(h)..(top + CENTRE_ROWS.1).min(h);
    let mut centres: Vec<f64> = rows
        .filter_map(|y| row_edges(img, y))
        .map(|(l, r)| 0.5 * (l + r))
        .collect();
    if centres.is_empty() {
        // a part shorter than the centre rows: use the rows it has
        centres = (top..(top + SETTLE_ROWS).min(h))
            .filter_map(|y| row_edges(img, y))
            .map(|(l, r)| 0.5 * (l + r))
            .collect();
    }
    centres.sort_by(f64::total_cmp);
    Ok(PartPosition {
        top_row: top,
        centre_col: centres[centres.len() / 2],
    })
}

/// `window` moved by the part's move from `taught` to `now`, or `None` if it would leave an
/// image of `width` x `height`.
pub fn follow(
    window: DiameterWindow,
    taught: PartPosition,
    now: PartPosition,
    width: usize,
    height: usize,
) -> Option<DiameterWindow> {
    let dy = now.top_row as i64 - taught.top_row as i64;
    let dx = (now.centre_col - taught.centre_col).round() as i64;
    let mv = |(a, b): (usize, usize), d: i64, max: usize| {
        let (a, b) = (a as i64 + d, b as i64 + d);
        (a >= 0 && b <= max as i64 && a < b).then_some((a as usize, b as usize))
    };
    Some(DiameterWindow {
        rows: mv(window.rows, dy, height)?,
        cols: mv(window.cols, dx, width)?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    /// One steady width: a plain diameter.
    Plain,
    /// A width that rises and falls tooth by tooth.
    Thread,
}

/// A stretch of the silhouette: its rows, a scan window around it, and its widths in mm.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub kind: SectionKind,
    /// Rows the section covers (half-open), top to bottom.
    pub rows: (usize, usize),
    /// A window to measure it with: the rows kept clear of its ends, the columns its edges
    /// with background either side.
    pub window: DiameterWindow,
    pub mean_mm: f64,
    pub min_mm: f64,
    pub max_mm: f64,
}

/// One measured row of the silhouette: its edges in pixels and, through the calibration, the
/// x of each edge and the width in mm.
struct RowWidth {
    y: usize,
    left: f64,
    right: f64,
    left_mm: f64,
    right_mm: f64,
    mm: f64,
}

/// The sections of the part's silhouette between image rows `rows` (half-open), top to bottom.
/// Rows whose edges lie outside the calibration (`to_mm` gives `None`) split sections.
pub fn sections(img: &ImageView, to_mm: PixelToMm, rows: (usize, usize)) -> Vec<Section> {
    let measured: Vec<Option<RowWidth>> = (rows.0..rows.1.min(img.height()))
        .map(|y| {
            let (left, right) = row_edges(img, y)?;
            let (l, r) = (to_mm(left, y as f64)?, to_mm(right, y as f64)?);
            Some(RowWidth {
                y,
                left,
                right,
                left_mm: l.0,
                right_mm: r.0,
                mm: (r.0 - l.0).hypot(r.1 - l.1),
            })
        })
        .collect();
    let mut out = Vec::new();
    // contiguous measured stretches; each split into plain runs and what lies between them
    for stretch in measured.split(Option::is_none) {
        let stretch: Vec<&RowWidth> = stretch.iter().flatten().collect();
        let mut rest: Vec<&RowWidth> = Vec::new();
        let mut i = 0;
        while i < stretch.len() {
            let (end, kept) = steady_run(&stretch, i);
            if kept.len() >= MIN_PLAIN_ROWS {
                out.extend(thread_section(&rest, img.width()));
                rest.clear();
                out.push(section(SectionKind::Plain, &kept, img.width()));
                i = end;
            } else {
                rest.push(stretch[i]);
                i += 1;
            }
        }
        out.extend(thread_section(&rest, img.width()));
    }
    out
}

/// The steady run starting at `rows[i]`: where it ends and the rows it keeps. Each row is
/// compared with the mean of the last `TRACK_ROWS` kept rows (so a slow taper or lean stays
/// one run): its width within `STEADY_MM` and each edge within `EDGE_PX` (a thread, whose
/// two sides swing out of step, can keep a steady width but never steady edges). Up to
/// `MAX_OUTLIERS` rows in a row may differ (dust, a burr) and are left out.
fn steady_run<'a>(rows: &[&'a RowWidth], i: usize) -> (usize, Vec<&'a RowWidth>) {
    let mut kept: Vec<&RowWidth> = vec![rows[i]];
    let (mut misses, mut last) = (0, i);
    let mut j = i + 1;
    while j < rows.len() {
        let recent = &kept[kept.len().saturating_sub(TRACK_ROWS)..];
        let n = recent.len() as f64;
        let mean = |f: fn(&RowWidth) -> f64| recent.iter().map(|r| f(r)).sum::<f64>() / n;
        let r = rows[j];
        let steady = (r.mm - mean(|r| r.mm)).abs() <= STEADY_MM
            && (r.left - mean(|r| r.left)).abs() <= EDGE_PX
            && (r.right - mean(|r| r.right)).abs() <= EDGE_PX;
        if steady {
            kept.push(r);
            (misses, last) = (0, j);
        } else {
            misses += 1;
            if misses > MAX_OUTLIERS {
                break;
            }
        }
        j += 1;
    }
    (last + 1, kept)
}

/// The indices of `values` where it turns (a peak or a valley) after moving at least `step`
/// each way: a hysteresis that ignores noise and plain slopes (a chamfer has no turn).
fn turns(values: &[f64], step: f64) -> Vec<usize> {
    let mut out = Vec::new();
    let mut rising: Option<bool> = None;
    let (mut extreme, mut at) = (values[0], 0);
    for (k, &v) in values.iter().enumerate().skip(1) {
        match rising {
            None => {
                if (v - extreme).abs() >= step {
                    (rising, extreme, at) = (Some(v > extreme), v, k);
                }
            }
            Some(up) => {
                if (up && v > extreme) || (!up && v < extreme) {
                    (extreme, at) = (v, k);
                } else if (v - extreme).abs() >= step {
                    out.push(at);
                    (rising, extreme, at) = (Some(!up), v, k);
                }
            }
        }
    }
    out
}

/// The thread in `rows`, if both its edges rise and fall like one: it runs from the first to
/// the last tooth turn (so a chamfer or shoulder next to it is left out). Its least and
/// greatest widths are the minor and major diameters across both edges.
fn thread_section(rows: &[&RowWidth], width: usize) -> Option<Section> {
    if rows.len() < MIN_PLAIN_ROWS {
        return None;
    }
    let left: Vec<f64> = rows.iter().map(|r| r.left_mm).collect();
    let right: Vec<f64> = rows.iter().map(|r| r.right_mm).collect();
    let (tl, tr) = (turns(&left, TOOTH_MM), turns(&right, TOOTH_MM));
    if tl.len() < MIN_THREAD_TURNS || tr.len() < MIN_THREAD_TURNS {
        return None;
    }
    let first = tl[0].min(tr[0]);
    let last = tl[tl.len() - 1].max(tr[tr.len() - 1]);
    let teeth = &rows[first..=last];
    let mut s = section(SectionKind::Thread, teeth, width);
    let fold = |f: fn(&RowWidth) -> f64, pick: fn(f64, f64) -> f64, start: f64| {
        teeth.iter().map(|r| f(r)).fold(start, pick)
    };
    s.max_mm = fold(|r| r.right_mm, f64::max, f64::MIN) - fold(|r| r.left_mm, f64::min, f64::MAX);
    s.min_mm = fold(|r| r.right_mm, f64::min, f64::MAX) - fold(|r| r.left_mm, f64::max, f64::MIN);
    Some(s)
}

fn section(kind: SectionKind, rows: &[&RowWidth], width: usize) -> Section {
    let n = rows.len();
    let (y0, y1) = (rows[0].y, rows[n - 1].y + 1);
    // a plain diameter is measured clear of the fillets and chamfers at its ends
    let trim = match kind {
        SectionKind::Plain => (y1 - y0) / 10 + 3,
        SectionKind::Thread => 3,
    };
    let left = rows.iter().map(|r| r.left).fold(f64::MAX, f64::min);
    let right = rows.iter().map(|r| r.right).fold(f64::MIN, f64::max);
    let mm: Vec<f64> = rows.iter().map(|r| r.mm).collect();
    Section {
        kind,
        rows: (y0, y1),
        window: DiameterWindow {
            rows: (y0 + trim, y1 - trim),
            cols: (
                (left as usize).saturating_sub(SIDE_MARGIN),
                (right.ceil() as usize + SIDE_MARGIN).min(width),
            ),
        },
        mean_mm: mm.iter().sum::<f64>() / n as f64,
        min_mm: mm.iter().copied().fold(f64::MAX, f64::min),
        max_mm: mm.iter().copied().fold(f64::MIN, f64::max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 400;
    const H: usize = 600;
    const MM_PER_PX: f64 = 0.03;

    /// A dark part on a background of `bright(x)`; `edges(y)` gives its (left, right) edges in
    /// pixels at row `y` (`None` above its end), with 3 px linear edge ramps.
    fn render_lit(
        edges: &dyn Fn(usize) -> Option<(f64, f64)>,
        bright: &dyn Fn(usize) -> f64,
    ) -> Vec<f32> {
        let mut px = vec![0.0f32; W * H];
        for y in 0..H {
            for x in 0..W {
                let b = bright(x);
                px[y * W + x] = match edges(y) {
                    None => b as f32,
                    Some((a, c)) => {
                        let xf = x as f64;
                        let into = ((xf - (a - 1.5)) / 3.0).clamp(0.0, 1.0);
                        let out = ((c + 1.5 - xf) / 3.0).clamp(0.0, 1.0);
                        (b - (b - 20.0) * into.min(out)) as f32
                    }
                };
            }
        }
        px
    }

    fn render(edges: &dyn Fn(usize) -> Option<(f64, f64)>) -> Vec<f32> {
        render_lit(edges, &|_| 200.0)
    }

    fn to_mm(x: f64, y: f64) -> Option<(f64, f64)> {
        Some((x * MM_PER_PX, y * MM_PER_PX))
    }

    /// Triangle wave, 0 at phase 0, 1 at phase 0.5.
    fn tri(phase: f64) -> f64 {
        1.0 - 2.0 * (phase.rem_euclid(1.0) - 0.5).abs()
    }

    /// A threaded pin from row `top`, centred on column 200: a 40-row chamfer (half width 30 to
    /// 54 px), a thread to top + 190 whose edges swing between half widths 54 and 66 px (24 px
    /// pitch, the right edge half a pitch behind the left as on a real single-start thread), a
    /// groove (half width 40 px) to top + 210, then a plain diameter (half width 50 px).
    fn pin(y: usize, top: usize) -> Option<(f64, f64)> {
        let d = y.checked_sub(top)? as f64;
        let half = |shift: f64| {
            if d < 40.0 {
                30.0 + 24.0 * d / 40.0
            } else if d < 190.0 {
                54.0 + 12.0 * tri((d - 40.0 + shift) / 24.0)
            } else if d < 210.0 {
                40.0
            } else {
                50.0
            }
        };
        Some((200.0 - half(0.0), 200.0 + half(12.0)))
    }

    #[test]
    fn the_part_s_top_end_and_centre_line_are_found() {
        let px = render(&|y| pin(y, 100));
        let img = ImageView::new(W, H, &px).unwrap();
        let p = find_part(&img).unwrap();
        assert_eq!(p.top_row, 100);
        assert!((p.centre_col - 200.0).abs() < 0.3, "{p:?}");
    }

    #[test]
    fn dust_and_fibres_above_the_part_are_not_its_end() {
        // a speck 3 rows tall and a fibre 70 px wide and 6 rows tall, both shorter than
        // SETTLE_ROWS
        let px = render(&|y| match y {
            40..43 => Some((190.0, 210.0)),
            60..66 => Some((150.0, 220.0)),
            _ => pin(y, 100),
        });
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(find_part(&img).unwrap().top_row, 100);
    }

    #[test]
    fn a_thin_part_is_found_and_its_edges_lie_between_pixels() {
        // 60 px (1.8 mm) wide, edges at 170.25 and 230.25
        let px = render(&|y| (y >= 50).then_some((170.25, 230.25)));
        let img = ImageView::new(W, H, &px).unwrap();
        let p = find_part(&img).unwrap();
        assert_eq!(p.top_row, 50);
        assert!((p.centre_col - 200.25).abs() < 0.05, "{p:?}");
        let (l, r) = row_edges(&img, 100).unwrap();
        assert!(
            (l - 170.25).abs() < 0.05 && (r - 230.25).abs() < 0.05,
            "{l} {r}"
        );
        // a speck narrower than MIN_DARK_PX is not a part
        let px = render(&|_| Some((200.0, 204.0)));
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(row_edges(&img, 100), None);
    }

    #[test]
    fn uneven_light_is_not_a_part() {
        // background from 170 to 200 across the field: rows hold no part above row 100
        let px = render_lit(&|y| pin(y, 100), &|x| 170.0 + 30.0 * x as f64 / W as f64);
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(find_part(&img).unwrap().top_row, 100);
        let px = render_lit(&|_| None, &|x| 170.0 + 30.0 * x as f64 / W as f64);
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(find_part(&img), Err(LocateError::NoPart));
    }

    #[test]
    fn an_empty_image_or_a_part_through_the_top_has_no_position() {
        let px = render(&|_| None);
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(find_part(&img), Err(LocateError::NoPart));
        let px = render(&|_| Some((150.0, 250.0)));
        let img = ImageView::new(W, H, &px).unwrap();
        assert_eq!(find_part(&img), Err(LocateError::NoTopEnd));
        assert_eq!(LocateError::NoTopEnd.code(), "PART_NOT_FOUND");
    }

    #[test]
    fn a_window_follows_the_part_and_is_refused_if_it_would_leave_the_image() {
        let w = DiameterWindow {
            rows: (300, 400),
            cols: (100, 300),
        };
        let taught = PartPosition {
            top_row: 100,
            centre_col: 200.0,
        };
        let now = PartPosition {
            top_row: 112,
            centre_col: 191.4,
        };
        assert_eq!(
            follow(w, taught, now, W, H),
            Some(DiameterWindow {
                rows: (312, 412),
                cols: (91, 291),
            })
        );
        let far = PartPosition {
            top_row: 100,
            centre_col: 320.0,
        };
        assert_eq!(follow(w, taught, far, W, H), None);
    }

    #[test]
    fn a_real_thread_s_out_of_step_edges_make_a_thread_not_a_plain_diameter() {
        let px = render(&|y| pin(y, 100));
        let img = ImageView::new(W, H, &px).unwrap();
        let found = sections(&img, &to_mm, (0, H));
        let kinds: Vec<SectionKind> = found.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            vec![SectionKind::Thread, SectionKind::Plain, SectionKind::Plain],
            "{found:?}"
        );
        let (thread, groove, plain) = (&found[0], &found[1], &found[2]);
        // first tooth turn to the last: the chamfer (rows 100 to 140) is left out
        assert!((140..=152).contains(&thread.rows.0), "{thread:?}");
        assert!(thread.rows.1 >= 280 && thread.rows.1 <= 290, "{thread:?}");
        // major and minor across both edges
        assert!(
            (thread.max_mm - 132.0 * MM_PER_PX).abs() < 0.02,
            "{thread:?}"
        );
        assert!(
            (thread.min_mm - 108.0 * MM_PER_PX).abs() < 0.02,
            "{thread:?}"
        );
        assert_eq!(groove.rows, (290, 310));
        assert!(
            (groove.mean_mm - 80.0 * MM_PER_PX).abs() < 0.005,
            "{groove:?}"
        );
        // plain: from the end of the groove to the bottom, measured clear of its ends
        assert_eq!(plain.rows, (310, 600));
        assert!(
            (plain.mean_mm - 100.0 * MM_PER_PX).abs() < 0.005,
            "{plain:?}"
        );
        assert_eq!(plain.window.rows, (310 + 29 + 3, 600 - 32));
        assert_eq!(plain.window.cols, (150 - 80, 250 + 80));
    }

    #[test]
    fn a_burr_does_not_split_a_diameter_and_a_slow_taper_stays_one_section() {
        // one row 3 px wider each side (a burr or dust on the edge) in a plain pin
        let px = render(&|y| match y {
            0..100 => None,
            300 => Some((147.0, 253.0)),
            _ => Some((150.0, 250.0)),
        });
        let img = ImageView::new(W, H, &px).unwrap();
        let found = sections(&img, &to_mm, (0, H));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rows, (100, 600));
        assert!(
            (found[0].max_mm - 100.0 * MM_PER_PX).abs() < 0.005,
            "the burr row is left out"
        );
        // half width growing 1 px per 40 rows: one section, its mean the middle width
        let px = render(&|y| {
            let h = 50.0 + (y.checked_sub(100)? as f64) / 40.0;
            Some((200.0 - h, 200.0 + h))
        });
        let img = ImageView::new(W, H, &px).unwrap();
        let found = sections(&img, &to_mm, (0, H));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            (found[0].mean_mm - 2.0 * 56.25 * MM_PER_PX).abs() < 0.01,
            "{found:?}"
        );
    }

    #[test]
    fn rows_outside_the_calibration_split_a_section() {
        let px = render(&|y| pin(y, 100));
        let img = ImageView::new(W, H, &px).unwrap();
        let cal = |x: f64, y: f64| (!(400.0..410.0).contains(&y)).then_some((x * 0.03, y * 0.03));
        let plain: Vec<(usize, usize)> = sections(&img, &cal, (0, H))
            .into_iter()
            .filter(|s| s.kind == SectionKind::Plain)
            .map(|s| s.rows)
            .collect();
        assert_eq!(plain, vec![(290, 310), (310, 400), (410, 600)]);
    }

    #[test]
    fn turns_ignore_noise_and_slopes() {
        let slope: Vec<f64> = (0..100).map(|k| k as f64 * 0.01).collect();
        assert_eq!(turns(&slope, 0.05), Vec::<usize>::new());
        let wave: Vec<f64> = (0..100).map(|k| tri(k as f64 / 20.0) * 0.2).collect();
        assert_eq!(turns(&wave, 0.05), vec![10, 20, 30, 40, 50, 60, 70, 80, 90]);
    }
}
