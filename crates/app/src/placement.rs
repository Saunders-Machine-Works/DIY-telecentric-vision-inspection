//! Scan windows placed by size: each feature's box is put on the section of the part's
//! silhouette (see `metrology_core::locate::sections`) whose size matches the feature's
//! tolerance or thread, so features taken from a drawing land on the right part of the part.
//! The operator checks the result on the image: two sections of the same size (a thread and a
//! plain diameter of about the same size are told apart by their kind, two plain ones are not)
//! are reported, and the nearest is taken.

use crate::recipe::Feature;
use metrology_core::diameter::DiameterWindow;
use metrology_core::locate::{Section, SectionKind};
use metrology_core::thread_standard::MM_PER_IN;

/// How far a plain section may be from a diameter's tolerance band, in multiples of its half
/// band, and at least: the part used to set up may be off size, but not by much.
const BAND_SLACK: f64 = 3.0;
const MIN_SLACK_IN: f64 = 0.003;
/// How far a thread section's major diameter may lie outside the thread's major limits.
const THREAD_SLACK_IN: f64 = 0.010;

/// Where feature `f` goes among `sections`: its window and a note for the operator, or why it
/// cannot be placed (no size to match, or no section of its size).
pub fn place(f: &Feature, sections: &[Section]) -> Result<(DiameterWindow, String), String> {
    let (kind, target, slack, what) = if f.thread_mode {
        let l = &f.limits_in;
        let mid = 0.5 * (l.major_max + l.major_min);
        let slack = 0.5 * (l.major_max - l.major_min) + THREAD_SLACK_IN;
        (
            SectionKind::Thread,
            mid,
            slack,
            format!("{} thread", f.thread_size),
        )
    } else {
        if !f.apply_tolerance {
            return Err(format!("{}: no tolerance, so no size to look for", f.name));
        }
        let mid = f.nominal_in + 0.5 * (f.plus_in - f.minus_in);
        let half = 0.5 * (f.plus_in + f.minus_in);
        let slack = (BAND_SLACK * half).max(MIN_SLACK_IN);
        (
            SectionKind::Plain,
            mid,
            slack,
            format!("{mid:.4} in diameter"),
        )
    };
    // a thread is sized by its major (crest) diameter, a plain section by its mean
    let size = |s: &Section| {
        let mm = match s.kind {
            SectionKind::Thread => s.max_mm,
            SectionKind::Plain => s.mean_mm,
        };
        mm / MM_PER_IN
    };
    let mut fits: Vec<&Section> = sections
        .iter()
        .filter(|s| s.kind == kind && (size(s) - target).abs() <= slack)
        .collect();
    fits.sort_by(|a, b| {
        (size(a) - target)
            .abs()
            .total_cmp(&(size(b) - target).abs())
    });
    let Some(best) = fits.first() else {
        let nearest = sections
            .iter()
            .filter(|s| s.kind == kind)
            .min_by(|a, b| {
                (size(a) - target)
                    .abs()
                    .total_cmp(&(size(b) - target).abs())
            })
            .map_or(String::new(), |s| {
                format!(
                    " (nearest {:.4} in, rows {} to {})",
                    size(s),
                    s.rows.0,
                    s.rows.1
                )
            });
        return Err(format!("{}: no {what} found{nearest}", f.name));
    };
    let mut note = format!(
        "{}: on the {:.4} in {} at rows {} to {}",
        f.name,
        size(best),
        if kind == SectionKind::Thread {
            "thread"
        } else {
            "diameter"
        },
        best.rows.0,
        best.rows.1
    );
    if let Some(other) = fits.get(1) {
        note.push_str(&format!(
            " (rows {} to {} are the same size too: check it is the right one)",
            other.rows.0, other.rows.1
        ));
    }
    Ok((best.window, note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::{catalog, LimitsIn};

    fn section(kind: SectionKind, rows: (usize, usize), mean_in: f64, max_in: f64) -> Section {
        Section {
            kind,
            rows,
            window: DiameterWindow {
                rows: (rows.0 + 5, rows.1 - 5),
                cols: (900, 1600),
            },
            mean_mm: mean_in * MM_PER_IN,
            min_mm: mean_in * MM_PER_IN,
            max_mm: max_in * MM_PER_IN,
        }
    }

    /// The Jack Base: a 1/2-13 thread (major about 0.4985) above a 0.4995 OD.
    fn jack_base() -> Vec<Section> {
        vec![
            section(SectionKind::Thread, (900, 1150), 0.455, 0.4985),
            section(SectionKind::Plain, (1170, 1190), 0.420, 0.420),
            section(SectionKind::Plain, (1200, 1600), 0.4996, 0.4997),
        ]
    }

    fn od(name: &str, nominal: f64, plus: f64, minus: f64) -> Feature {
        Feature {
            name: name.into(),
            nominal_in: nominal,
            plus_in: plus,
            minus_in: minus,
            apply_tolerance: true,
            ..Feature::default()
        }
    }

    #[test]
    fn a_thread_and_an_od_of_the_same_size_go_to_their_own_sections() {
        let entry = catalog().iter().find(|t| t.name == "1/2-13").unwrap();
        let thread = Feature {
            name: "T1-2-13".into(),
            thread_mode: true,
            thread_size: "1/2-13".into(),
            limits_in: LimitsIn::of(entry),
            ..Feature::default()
        };
        let (w, note) = place(&thread, &jack_base()).unwrap();
        assert_eq!(w.rows, (905, 1145));
        assert_eq!(note, "T1-2-13: on the 0.4985 in thread at rows 900 to 1150");
        // TARGET and SCRAP are the same OD: both land on it
        for f in [
            od("TARGET", 0.4995, 0.0005, 0.0005),
            od("SCRAP", 0.49905, 0.00105, 0.00105),
        ] {
            let (w, note) = place(&f, &jack_base()).unwrap();
            assert_eq!(w.rows, (1205, 1595), "{note}");
        }
    }

    #[test]
    fn no_section_of_the_size_or_no_size_is_said_and_two_alike_are_flagged() {
        let err = place(&od("D0.358", 0.358, 0.0, 0.005), &jack_base()).unwrap_err();
        assert_eq!(
            err,
            "D0.358: no 0.3555 in diameter found (nearest 0.4200 in, rows 1170 to 1190)"
        );
        let plain = Feature {
            apply_tolerance: false,
            ..od("F1", 0.5, 0.001, 0.001)
        };
        assert_eq!(
            place(&plain, &jack_base()).unwrap_err(),
            "F1: no tolerance, so no size to look for"
        );
        // two plain sections of one size: the nearer is taken, the other named
        let mut two = jack_base();
        two.push(section(SectionKind::Plain, (1650, 1800), 0.4999, 0.4999));
        let (w, note) = place(&od("TARGET", 0.4995, 0.0005, 0.0005), &two).unwrap();
        assert_eq!(w.rows, (1205, 1595));
        assert!(
            note.ends_with("(rows 1650 to 1800 are the same size too: check it is the right one)"),
            "{note}"
        );
        // outside 3 half-bands (and .003 in) is not a match
        assert!(place(&od("X", 0.4950, 0.0005, 0.0005), &jack_base()).is_err());
    }
}
