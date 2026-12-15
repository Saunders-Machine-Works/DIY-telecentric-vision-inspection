//! The one place a measurement becomes a verdict. The screen, `measurements.csv` and the robot
//! link all show what this returns, so they can never disagree about a part.
//!
//! A `Judgement` is the call (PASS, WARN, FAIL, NO VERDICT, NO MEASUREMENT or, for a diameter
//! with the tolerance switched off, NO TOLERANCE), the reasons behind it (each with a fixed code
//! for machines and a sentence for the operator) and the key values in inches. Values are only
//! given for a reading that can be believed: an untrusted reading has reasons and no numbers.

use crate::worker::{Outcome, ThreadOutcome};
use metrology_core::diameter::{Diameter, DiameterError, EdgeScan};
use metrology_core::thread_standard::{ThreadLimits, MM_PER_IN};
use metrology_core::thread_teeth::TeethReport;
use metrology_core::tolerance::{Spec, Verdict};
use metrology_core::verdict::{
    assess_diameter, assess_scan, thread_verdict, Reason, ThreadVerdict, Untrusted,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    Pass,
    /// Inside the limits but close to one (diameter tolerance only).
    Warn,
    Fail,
    NoVerdict,
    /// The scan itself failed: nothing was measured.
    NoMeasurement,
    /// A trusted diameter with the tolerance switched off: a reading, not a judgement.
    NoTolerance,
}

impl Call {
    /// What the operator and the log see.
    pub fn label(self) -> &'static str {
        match self {
            Call::Pass => "PASS",
            Call::Warn => "WARN",
            Call::Fail => "FAIL",
            Call::NoVerdict => "NO VERDICT",
            Call::NoMeasurement => "NO MEASUREMENT",
            Call::NoTolerance => "NO TOLERANCE",
        }
    }
}

/// Why a part got its call.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    Thread(Reason),
    Untrusted(Untrusted),
    Scan(DiameterError),
    Oversize,
    Undersize,
    NearLimit,
    ToleranceInvalid,
}

impl Why {
    /// Fixed upper-case word for machines.
    pub fn code(&self) -> &'static str {
        match self {
            Why::Thread(r) => r.code(),
            Why::Untrusted(u) => u.code(),
            Why::Scan(e) => e.code(),
            Why::Oversize => "OVERSIZE",
            Why::Undersize => "UNDERSIZE",
            Why::NearLimit => "NEAR_LIMIT",
            Why::ToleranceInvalid => "TOLERANCE_INVALID",
        }
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Thread(r) => r.fmt(f),
            Why::Untrusted(u) => u.fmt(f),
            Why::Scan(e) => e.fmt(f),
            Why::Oversize => f.write_str("above the upper limit"),
            Why::Undersize => f.write_str("below the lower limit"),
            Why::NearLimit => f.write_str("inside the limits but close to one"),
            Why::ToleranceInvalid => f.write_str("the tolerance is not valid"),
        }
    }
}

/// A named value in inches; `name` is a fixed upper-case word (DIA, MAJOR, MINOR, PD, PITCH).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Value {
    pub name: &'static str,
    pub inches: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Judgement {
    pub call: Call,
    pub reasons: Vec<Why>,
    pub values: Vec<Value>,
}

impl Judgement {
    /// The reasons' sentences joined by "; ", or "" if there are none.
    pub fn notes(&self) -> String {
        self.reasons
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn nothing(call: Call, why: Why) -> Judgement {
        Judgement {
            call,
            reasons: vec![why],
            values: Vec::new(),
        }
    }
}

/// What a diameter is judged against: `None` when the tolerance is switched off (a reading
/// only), `Some(None)` when it is on but not valid.
pub struct DiameterCriteria {
    pub spec: Option<Option<Spec>>,
    pub guard_in: f64,
}

/// Judge any measurement: the diameter criteria apply to a diameter, the limits to a thread.
pub fn judge(outcome: &Outcome, dia: &DiameterCriteria, limits: &ThreadLimits) -> Judgement {
    match outcome {
        Outcome::Diameter(Ok(d)) => judge_diameter(d, dia),
        Outcome::Diameter(Err(e)) | Outcome::Thread(Err(e)) => {
            Judgement::nothing(Call::NoMeasurement, Why::Scan(e.clone()))
        }
        Outcome::Thread(Ok(t)) => judge_thread_outcome(t, limits),
    }
}

pub fn judge_diameter(d: &Diameter, c: &DiameterCriteria) -> Judgement {
    let trouble = assess_diameter(d);
    if !trouble.is_empty() {
        return Judgement {
            call: Call::NoVerdict,
            reasons: trouble.into_iter().map(Why::Untrusted).collect(),
            values: Vec::new(),
        };
    }
    let inches = d.diameter_mm / MM_PER_IN;
    let values = vec![Value {
        name: "DIA",
        inches,
    }];
    let (call, reasons) = match c.spec {
        None => (Call::NoTolerance, Vec::new()),
        // a settings mistake says nothing about the part: never FAIL (scrap) it
        Some(None) => (Call::NoVerdict, vec![Why::ToleranceInvalid]),
        Some(Some(_)) if !c.guard_in.is_finite() => (Call::NoVerdict, vec![Why::ToleranceInvalid]),
        Some(Some(spec)) => match spec.verdict(inches, c.guard_in) {
            Verdict::Pass => (Call::Pass, Vec::new()),
            Verdict::Warn => (Call::Warn, vec![Why::NearLimit]),
            Verdict::Fail if spec.deviation(inches) >= 0.0 => (Call::Fail, vec![Why::Oversize]),
            Verdict::Fail => (Call::Fail, vec![Why::Undersize]),
        },
    };
    Judgement {
        call,
        reasons,
        values,
    }
}

fn judge_thread_outcome(t: &ThreadOutcome, limits: &ThreadLimits) -> Judgement {
    judge_thread(
        limits,
        &t.scan,
        t.fit
            .as_ref()
            .map(|f| (f.pd_mm, f.pitch_mm))
            .map_err(String::as_str),
        t.teeth.as_ref().map_err(String::as_str),
    )
}

/// Judge a thread from its scan, its whole-thread fit's (pitch diameter, pitch) in mm and its
/// tooth report. The values are the diameters the verdict judged: major and minor from the
/// teeth, pitch diameter and pitch from the fit.
pub fn judge_thread(
    limits: &ThreadLimits,
    scan: &EdgeScan,
    fit: Result<(f64, f64), &str>,
    teeth: Result<&TeethReport, &str>,
) -> Judgement {
    let (call, reasons) = match thread_verdict(limits, scan, fit, teeth) {
        ThreadVerdict::Pass => (Call::Pass, Vec::new()),
        ThreadVerdict::Fail(r) => (Call::Fail, r),
        ThreadVerdict::NoVerdict(r) => (Call::NoVerdict, r),
    };
    let mut values = Vec::new();
    if assess_scan(scan).is_empty() {
        if let Ok(rep) = teeth {
            values.push(Value {
                name: "MAJOR",
                inches: 2.0 * rep.reference_crest_r_mm / MM_PER_IN,
            });
            values.push(Value {
                name: "MINOR",
                inches: 2.0 * rep.reference_root_r_mm / MM_PER_IN,
            });
        }
        if let Ok((pd, pitch)) = fit {
            values.push(Value {
                name: "PD",
                inches: pd / MM_PER_IN,
            });
            values.push(Value {
                name: "PITCH",
                inches: pitch / MM_PER_IN,
            });
        }
    }
    Judgement {
        call,
        reasons: reasons.into_iter().map(Why::Thread).collect(),
        values,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metrology_core::thread_teeth::{Defect, Side, Tooth};

    fn pin(inches: f64, imbalance: Option<f64>) -> Diameter {
        Diameter {
            diameter_mm: inches * MM_PER_IN,
            row_sd_mm: 0.002,
            rows_used: 500,
            rows_skipped: 0,
            taper: 0.0,
            tilt_deg: 0.0,
            illumination_imbalance: imbalance,
            left_px: Vec::new(),
            right_px: Vec::new(),
        }
    }

    fn on(spec: Option<Spec>) -> DiameterCriteria {
        DiameterCriteria {
            spec: Some(spec),
            guard_in: 0.0,
        }
    }

    fn half_inch() -> Option<Spec> {
        Spec::new(0.5, 0.0005, 0.0005)
    }

    fn codes(j: &Judgement) -> Vec<&'static str> {
        j.reasons.iter().map(Why::code).collect()
    }

    #[test]
    fn tolerance_off_is_a_reading_never_pass_or_fail() {
        // a 6 mm pin against the 0.5 in default would FAIL if the tolerance were applied
        let off = DiameterCriteria {
            spec: None,
            guard_in: 0.0,
        };
        let j = judge_diameter(&pin(0.2363, Some(0.0)), &off);
        assert_eq!(j.call, Call::NoTolerance);
        assert!(j.reasons.is_empty());
        assert_eq!(j.values.len(), 1);
        assert_eq!(j.values[0].name, "DIA");
        assert!((j.values[0].inches - 0.2363).abs() < 1e-12);
    }

    #[test]
    fn oversize_and_undersize_fail_with_their_codes() {
        let big = judge_diameter(&pin(0.5006, Some(0.0)), &on(half_inch()));
        assert_eq!((big.call, codes(&big)), (Call::Fail, vec!["OVERSIZE"]));
        let small = judge_diameter(&pin(0.4994, Some(0.0)), &on(half_inch()));
        assert_eq!((small.call, codes(&small)), (Call::Fail, vec!["UNDERSIZE"]));
        let good = judge_diameter(&pin(0.5001, Some(0.0)), &on(half_inch()));
        assert_eq!((good.call, good.reasons.len()), (Call::Pass, 0));
        let near = judge_diameter(&pin(0.50045, Some(0.0)), &on(half_inch()));
        assert_eq!((near.call, codes(&near)), (Call::Warn, vec!["NEAR_LIMIT"]));
    }

    #[test]
    fn untrusted_or_invalid_tolerance_is_no_verdict_without_numbers() {
        // 10 % uneven light on a part that would pass
        let j = judge_diameter(&pin(0.5, Some(0.05)), &on(half_inch()));
        assert_eq!(j.call, Call::NoVerdict);
        assert_eq!(codes(&j), vec!["LIGHT_UNEVEN"]);
        assert!(j.values.is_empty(), "an untrusted reading gives no number");
        let j = judge_diameter(&pin(0.5, Some(0.0)), &on(None));
        assert_eq!(
            (j.call, codes(&j)),
            (Call::NoVerdict, vec!["TOLERANCE_INVALID"])
        );
        let nan_guard = DiameterCriteria {
            spec: Some(half_inch()),
            guard_in: f64::NAN,
        };
        let j = judge_diameter(&pin(0.5, Some(0.0)), &nan_guard);
        assert_eq!(
            (j.call, codes(&j)),
            (Call::NoVerdict, vec!["TOLERANCE_INVALID"])
        );
        // even for a part outside the limits: the guard is the setup's fault, not the part's
        let j = judge_diameter(&pin(0.5006, Some(0.0)), &nan_guard);
        assert_eq!(
            (j.call, codes(&j)),
            (Call::NoVerdict, vec!["TOLERANCE_INVALID"])
        );
    }

    #[test]
    fn csv_labels_keep_their_spelling() {
        // measurements.csv already holds these words: a rename would split old and new rows
        let all = [
            Call::Pass,
            Call::Warn,
            Call::Fail,
            Call::NoVerdict,
            Call::NoMeasurement,
            Call::NoTolerance,
        ];
        assert_eq!(
            all.map(Call::label),
            [
                "PASS",
                "WARN",
                "FAIL",
                "NO VERDICT",
                "NO MEASUREMENT",
                "NO TOLERANCE"
            ]
        );
    }

    #[test]
    fn an_empty_window_is_no_measurement_with_no_part() {
        let out = Outcome::Diameter(Err(DiameterError::TooFewRows {
            used: 0,
            skipped: 400,
        }));
        let limits = ThreadLimits::unified_2a("1/2-13", 0.5, 13.0);
        let j = judge(&out, &on(half_inch()), &limits);
        assert_eq!(j.call, Call::NoMeasurement);
        assert_eq!(codes(&j).join(","), "NO_PART");
        assert_eq!(j.notes(), "no part found in the scan window");
    }

    fn scan(imbalance: Option<f64>) -> EdgeScan {
        EdgeScan {
            rows: (0..500).collect(),
            left_px: Vec::new(),
            right_px: Vec::new(),
            left_mm: Vec::new(),
            right_mm: Vec::new(),
            rows_requested: 500,
            illumination_imbalance: imbalance,
        }
    }

    /// Crest 12.6 mm (0.49606 in), root 10.2 mm (0.40157 in): inside 1/2-13 2A limits.
    fn report(defects: Vec<Defect>) -> TeethReport {
        TeethReport {
            teeth: vec![Tooth {
                side: Side::Left,
                index: 0,
                t_mm: 0.0,
                crest_r_mm: 6.3,
                root_r_mm: 5.1,
                width_mm: Some(1.0),
                centre_offset_mm: Some(0.0),
                rise_half_angle_deg: Some(30.0),
                fall_half_angle_deg: Some(30.0),
                defects,
            }],
            reference_crest_r_mm: 6.3,
            reference_root_r_mm: 5.1,
            axis_tilt_deg: 0.0,
            axis_refined: true,
        }
    }

    #[test]
    fn a_good_thread_passes_with_the_judged_values_in_inches() {
        let l = ThreadLimits::unified_2a("1/2-13", 0.5, 13.0);
        let pd = 0.5 * (l.pd_min_mm + l.pd_max_mm);
        let j = judge_thread(
            &l,
            &scan(Some(0.0)),
            Ok((pd, l.pitch_mm)),
            Ok(&report(vec![])),
        );
        assert_eq!(j.call, Call::Pass);
        assert_eq!(codes(&j).join(","), "");
        let names: Vec<_> = j.values.iter().map(|v| v.name).collect();
        assert_eq!(names, vec!["MAJOR", "MINOR", "PD", "PITCH"]);
        assert!((j.values[0].inches - 12.6 / 25.4).abs() < 1e-12);
        assert!((j.values[1].inches - 10.2 / 25.4).abs() < 1e-12);
        assert!((j.values[2].inches - pd / 25.4).abs() < 1e-12);
        assert!((j.values[3].inches - 1.0 / 13.0).abs() < 1e-12);
    }

    #[test]
    fn a_chipped_thread_with_a_low_pd_fails_with_both_codes() {
        let l = ThreadLimits::unified_2a("1/2-13", 0.5, 13.0);
        let low_pd = l.pd_min_mm - 0.05;
        let j = judge_thread(
            &l,
            &scan(Some(0.0)),
            Ok((low_pd, l.pitch_mm)),
            Ok(&report(vec![Defect::Missing])),
        );
        assert_eq!(j.call, Call::Fail);
        assert_eq!(codes(&j).join(","), "TOOTH_DEFECT,PD_LO");
        assert_eq!(
            j.notes(),
            "1 of 1 teeth are defective; pitch diameter below its minimum"
        );
    }

    #[test]
    fn an_untrusted_thread_scan_has_no_verdict_and_no_numbers() {
        let l = ThreadLimits::unified_2a("1/2-13", 0.5, 13.0);
        let pd = 0.5 * (l.pd_min_mm + l.pd_max_mm);
        let j = judge_thread(&l, &scan(None), Ok((pd, l.pitch_mm)), Ok(&report(vec![])));
        assert_eq!(j.call, Call::NoVerdict);
        assert_eq!(codes(&j).join(","), "LIGHT_NOT_JUDGED");
        assert!(j.values.is_empty());
    }
}
