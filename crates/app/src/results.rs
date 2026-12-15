//! How a result is shown: the verdict chips, the reasons with their codes, and the details of a
//! diameter or a thread. Nothing here judges: `judge` does, and these only draw what it decided.

use crate::judge::{Call, Judgement};
use crate::worker::ThreadOutcome;
use eframe::egui::{self, Color32, RichText};
use metrology_core::diameter::Diameter;
use metrology_core::thread_standard::{fit as fit_range, Fit, ThreadLimits, MM_PER_IN};
use metrology_core::thread_teeth::{Defect, Side};
use metrology_core::tolerance::Spec;
use metrology_core::verdict::assess_scan;

pub const GREEN: Color32 = Color32::from_rgb(40, 160, 70);
pub const AMBER: Color32 = Color32::from_rgb(220, 160, 20);
pub const RED: Color32 = Color32::from_rgb(210, 50, 50);
pub const GREY: Color32 = Color32::from_rgb(110, 110, 120);

/// The colour of a call.
pub fn call_colour(c: Call) -> Color32 {
    match c {
        Call::Pass => GREEN,
        Call::Warn => AMBER,
        Call::Fail => RED,
        Call::NoVerdict | Call::NoMeasurement | Call::NoTolerance => GREY,
    }
}

/// Text size of the part's verdict chip, readable from arm's length, and of a feature's.
pub const PART_CHIP: f32 = 30.0;
pub const FEATURE_CHIP: f32 = 20.0;

/// A verdict as a block that fills the panel width.
pub fn big_chip(ui: &mut egui::Ui, text: &str, colour: Color32, size: f32) {
    egui::Frame::new()
        .fill(colour)
        .corner_radius(6.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(text)
                        .size(size)
                        .strong()
                        .color(Color32::WHITE),
                );
            });
        });
}

/// The call as a big chip (none for a plain reading) and the reasons under it.
pub fn judgement_block(ui: &mut egui::Ui, j: &Judgement) {
    if j.call != Call::NoTolerance {
        big_chip(ui, j.call.label(), call_colour(j.call), FEATURE_CHIP);
    }
    let text = if j.call == Call::Fail { RED } else { AMBER };
    // the code is what the robot link and the log report, so the operator can match them
    for why in &j.reasons {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(text, why.to_string());
            ui.label(RichText::new(why.code()).small().color(GREY));
        });
    }
}

pub fn show_diameter(
    ui: &mut egui::Ui,
    d: &Diameter,
    j: &Judgement,
    // the valid tolerance applied, for the deviation line
    spec: Option<Spec>,
    secs: f64,
    show_anyway: &mut bool,
) {
    let inches = d.diameter_mm / MM_PER_IN;
    // a judgement carries values only for a reading that can be believed
    if !j.values.is_empty() {
        ui.label(RichText::new(format!("{inches:.5} in")).size(40.0).strong());
        ui.label(format!("{:.4} mm", d.diameter_mm));
        judgement_block(ui, j);
        if let Some(spec) = spec {
            let dev = spec.deviation(inches);
            let arrow = if dev >= 0.0 { "▲" } else { "▼" };
            let (lo, hi) = spec.limits();
            ui.label(format!(
                "{arrow} {:+.1} µm from nominal   (limits {lo:.4} to {hi:.4} in)",
                dev * MM_PER_IN * 1000.0
            ));
        }
    } else {
        judgement_block(ui, j);
        ui.checkbox(show_anyway, "show the reading anyway (not trusted)");
        if *show_anyway {
            ui.label(
                RichText::new(format!("{inches:.5} in  (NOT TRUSTED)"))
                    .size(24.0)
                    .color(GREY),
            );
        }
    }
    ui.separator();
    egui::Grid::new("diameter details").show(ui, |ui| {
        let row = |ui: &mut egui::Ui, k: &str, v: String| {
            ui.label(k);
            ui.label(v);
            ui.end_row();
        };
        row(
            ui,
            "rows measured",
            format!("{} ({} skipped)", d.rows_used, d.rows_skipped),
        );
        row(
            ui,
            "spread between rows",
            format!("{:.2} µm", d.row_sd_mm * 1000.0),
        );
        row(ui, "taper", format!("{:+.4} mm per mm", d.taper));
        row(ui, "tilt", format!("{:+.2}°", d.tilt_deg));
        row(
            ui,
            "light balance",
            d.illumination_imbalance
                .map_or("not judged".to_string(), |i| format!("{:+.1} %", i * 200.0)),
        );
        row(ui, "time", format!("{secs:.2} s"));
    });
}

fn defect_text(d: &Defect) -> String {
    match d {
        Defect::Missing => "broken / missing".into(),
        Defect::LowCrest { short_mm } => format!("crest low {short_mm:.2} mm"),
        Defect::ShallowRoot { high_mm } => format!("root shallow {high_mm:.2} mm"),
        Defect::Shifted { offset_mm } => format!("shifted {offset_mm:+.2} mm"),
        Defect::Narrow { width_mm } => format!("narrow {width_mm:.2} mm"),
        Defect::Wide { width_mm: Some(w) } => format!("wide {w:.2} mm"),
        Defect::Wide { width_mm: None } => "wide".into(),
        Defect::BadFlank {
            falling,
            half_angle_deg,
        } => format!(
            "{} flank {half_angle_deg:.0}°",
            if *falling { "lower" } else { "upper" }
        ),
        Defect::NoFlank { falling } => format!(
            "{} flank not measurable",
            if *falling { "lower" } else { "upper" }
        ),
    }
}

fn fit_label(ui: &mut egui::Ui, what: &str, d_mm: f64, lo: f64, hi: f64) {
    let (text, colour) = match fit_range(d_mm, lo, hi) {
        Fit::Within => ("within", GREEN),
        Fit::Below => ("BELOW MIN", RED),
        Fit::Above => ("ABOVE MAX", RED),
        Fit::Invalid => ("LIMITS NOT VALID", GREY),
    };
    ui.horizontal(|ui| {
        ui.label(format!(
            "{what}: {:.4} in  ({:.4} to {:.4})",
            d_mm / MM_PER_IN,
            lo / MM_PER_IN,
            hi / MM_PER_IN
        ));
        ui.colored_label(colour, text);
    });
}

pub fn show_thread(
    ui: &mut egui::Ui,
    t: &ThreadOutcome,
    j: &Judgement,
    lim: &ThreadLimits,
    secs: f64,
    show_anyway: &mut bool,
) {
    judgement_block(ui, j);
    ui.separator();
    if !assess_scan(&t.scan).is_empty() {
        ui.checkbox(show_anyway, "show the numbers anyway (not trusted)");
        if !*show_anyway {
            return;
        }
        ui.colored_label(
            GREY,
            "NOT TRUSTED: the readings below were taken in poor conditions",
        );
    }
    if let Ok(rep) = &t.teeth {
        ui.strong("Diameters against the limits");
        fit_label(
            ui,
            "major (crest)",
            2.0 * rep.reference_crest_r_mm,
            lim.major_min_mm,
            lim.major_max_mm,
        );
        fit_label(
            ui,
            "minor (root)",
            2.0 * rep.reference_root_r_mm,
            lim.minor_min_mm,
            lim.minor_max_mm,
        );
        ui.separator();
        ui.strong("Teeth (side, number from the top)");
        egui::Grid::new("teeth").striped(true).show(ui, |ui| {
            for h in ["", "crest Ø in", "upper °", "lower °", "verdict"] {
                ui.strong(h);
            }
            ui.end_row();
            for tooth in &rep.teeth {
                let side = if tooth.side == Side::Left { "L" } else { "R" };
                ui.label(format!("{side}{}", tooth.index));
                ui.label(format!("{:.4}", 2.0 * tooth.crest_r_mm / MM_PER_IN));
                let ang = |a: Option<f64>| a.map_or("-".to_string(), |a| format!("{a:.0}"));
                ui.label(ang(tooth.rise_half_angle_deg));
                ui.label(ang(tooth.fall_half_angle_deg));
                if tooth.defects.is_empty() {
                    ui.colored_label(GREEN, "ok");
                } else {
                    let text = tooth
                        .defects
                        .iter()
                        .map(defect_text)
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.colored_label(RED, text);
                }
                ui.end_row();
            }
        });
        ui.separator();
    }
    ui.strong("Whole-thread fit");
    match &t.fit {
        Ok(f) => {
            ui.label(format!(
                "pitch diameter {:.5} in   major {:.5} in   minor {:.5} in",
                f.pd_mm / MM_PER_IN,
                f.major_mm / MM_PER_IN,
                f.minor_mm / MM_PER_IN
            ));
            fit_label(ui, "pitch diameter", f.pd_mm, lim.pd_min_mm, lim.pd_max_mm);
            ui.label(format!("pitch {:.4} mm = {:.3} TPI", f.pitch_mm, f.tpi));
            ui.label(format!(
                "flank half angles: left {:.1}° / {:.1}°, right {:.1}° / {:.1}°",
                f.left_flank.rise_half_angle_deg,
                f.left_flank.fall_half_angle_deg,
                f.right_flank.rise_half_angle_deg,
                f.right_flank.fall_half_angle_deg
            ));
        }
        Err(e) => {
            ui.colored_label(
                AMBER,
                format!("The thread is too damaged or too short to fit as a whole: {e}"),
            );
        }
    }
    ui.label(format!("time {secs:.2} s"));
}
