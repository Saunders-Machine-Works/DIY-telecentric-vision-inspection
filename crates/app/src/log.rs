//! One CSV row per feature of each measurement, plus a PART row with the part's verdict,
//! appended to `measurements.csv` so results survive the next measurement and can be opened in a
//! spreadsheet. All rows of one measurement share its `id` (milliseconds since 1970), so they can
//! be grouped; the recipe name says which part number it was.
//!
//! The rows are judged against the recipe as it was when the measurement was asked for (the
//! snapshot in the job), never against the editor as it stands when the result arrives.

use crate::judge::judge_part;
use crate::recipe::Recipe;
use crate::worker::Outcome;
use metrology_core::thread_standard::MM_PER_IN;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HEADER: &str = "id,recipe,feature,kind,value,verdict,notes";

/// A CSV field, quoted if it holds a comma, a quote or a line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn row(fields: [&str; 7]) -> String {
    fields.map(csv_field).join(",")
}

/// The rows of one measurement: each feature (judged against `recipe`'s feature of the same
/// index) then the PART row. The raw reading is logged even when it is not trusted: the verdict
/// and notes say why.
pub fn part_rows(id: u64, recipe_name: &str, recipe: &Recipe, outcomes: &[Outcome]) -> Vec<String> {
    let id = id.to_string();
    let part = judge_part(outcomes, &recipe.features);
    let mut rows = Vec::new();
    for ((o, f), j) in outcomes.iter().zip(&recipe.features).zip(&part.features) {
        let kind = if f.thread_mode { "thread" } else { "diameter" };
        let value = match o {
            Outcome::Diameter(Ok(d)) => format!("{:.5} in", d.diameter_mm / MM_PER_IN),
            Outcome::Thread(Ok(t)) => t.fit.as_ref().map_or(String::new(), |f| {
                format!("pitch diameter {:.5} in", f.pd_mm / MM_PER_IN)
            }),
            Outcome::Diameter(Err(_)) | Outcome::Thread(Err(_)) | Outcome::NotPlaced(_) => {
                String::new()
            }
        };
        rows.push(row([
            &id,
            recipe_name,
            &f.name,
            kind,
            &value,
            j.call.label(),
            &j.notes(),
        ]));
    }
    rows.push(row([
        &id,
        recipe_name,
        "PART",
        "part",
        "",
        part.call.label(),
        "",
    ]));
    rows
}

/// Append `rows` to `path`, writing the header first if the file is new or empty. A file whose
/// first line is not this header (written by an older version, with other columns) is renamed
/// aside first so old and new rows never mix; its new name is returned.
pub fn append(path: &Path, rows: &[String]) -> std::io::Result<Option<PathBuf>> {
    let mut moved = None;
    if let Ok(text) = std::fs::read_to_string(path) {
        let first = text.lines().next().unwrap_or("");
        if !text.is_empty() && first != HEADER {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("log");
            let aside = path.with_file_name(format!("{stem}.old-{stamp}.csv"));
            std::fs::rename(path, &aside)?;
            moved = Some(aside);
        }
    }
    let new = std::fs::metadata(path).map_or(true, |m| m.len() == 0);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if new {
        writeln!(f, "{HEADER}")?;
    }
    for r in rows {
        writeln!(f, "{r}")?;
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::Feature;
    use metrology_core::diameter::{Diameter, DiameterError};
    use metrology_core::locate::LocateError;

    fn reading(inches: f64, imbalance: f64) -> Outcome {
        Outcome::Diameter(Ok(Diameter {
            diameter_mm: inches * MM_PER_IN,
            row_sd_mm: 0.002,
            rows_used: 500,
            rows_skipped: 0,
            taper: 0.0,
            tilt_deg: 0.0,
            illumination_imbalance: Some(imbalance),
            left_px: Vec::new(),
            right_px: Vec::new(),
        }))
    }

    fn two_pins() -> Recipe {
        let pin = |name: &str| Feature {
            name: name.into(),
            nominal_in: 0.5,
            plus_in: 0.0005,
            minus_in: 0.0005,
            apply_tolerance: true,
            ..Feature::default()
        };
        Recipe {
            features: vec![pin("SHANK"), pin("HEAD")],
            part: None,
        }
    }

    #[test]
    fn fields_with_commas_quotes_and_newlines_are_quoted() {
        assert_eq!(csv_field("plain 0.50095 in"), "plain 0.50095 in");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("two\nlines"), "\"two\nlines\"");
    }

    #[test]
    fn one_row_per_feature_then_the_part_row_all_with_one_id() {
        let rows = part_rows(
            17,
            "BOLT-A",
            &two_pins(),
            &[reading(0.5001, 0.0), reading(0.5006, 0.0)],
        );
        assert_eq!(
            rows,
            vec![
                "17,BOLT-A,SHANK,diameter,0.50010 in,PASS,",
                "17,BOLT-A,HEAD,diameter,0.50060 in,FAIL,OVERSIZE: above the upper limit",
                "17,BOLT-A,PART,part,,FAIL,",
            ]
        );
        assert_eq!(HEADER.split(',').count(), 7);
    }

    #[test]
    fn rows_are_judged_against_the_recipe_given_not_another() {
        // the same readings against a wider tolerance pass: the recipe snapshot decides
        let mut wide = two_pins();
        wide.features[1].plus_in = 0.001;
        let rows = part_rows(1, "", &wide, &[reading(0.5001, 0.0), reading(0.5006, 0.0)]);
        assert_eq!(rows[2], "1,,PART,part,,PASS,");
    }

    #[test]
    fn an_untrusted_reading_keeps_its_value_and_a_single_feature_still_has_a_part_row() {
        let one = Recipe {
            features: vec![two_pins().features[0].clone()],
            part: None,
        };
        let rows = part_rows(5, "PIN", &one, &[reading(0.5, 0.05)]);
        assert_eq!(rows.len(), 2);
        assert!(
            rows[0].starts_with("5,PIN,SHANK,diameter,0.50000 in,NO VERDICT,\"LIGHT_UNEVEN: uneven light: the background beside the part differs by 10 %"),
            "{}",
            rows[0]
        );
        assert_eq!(rows[1], "5,PIN,PART,part,,NO VERDICT,");
        let empty = Outcome::Diameter(Err(DiameterError::TooFewRows {
            used: 0,
            skipped: 9,
        }));
        let rows = part_rows(6, "PIN", &one, &[empty]);
        assert_eq!(
            rows[0],
            "6,PIN,SHANK,diameter,,NO MEASUREMENT,NO_PART: no part found in the scan window"
        );
    }

    #[test]
    fn a_part_the_boxes_could_not_follow_logs_its_code_for_every_feature() {
        let lost = || Outcome::NotPlaced(crate::worker::NotPlaced::NotFound(LocateError::NoPart));
        let rows = part_rows(8, "PIN", &two_pins(), &[lost(), lost()]);
        assert_eq!(
            rows,
            vec![
                "8,PIN,SHANK,diameter,,NO MEASUREMENT,PART_NOT_FOUND: no part found in the image",
                "8,PIN,HEAD,diameter,,NO MEASUREMENT,PART_NOT_FOUND: no part found in the image",
                "8,PIN,PART,part,,NO MEASUREMENT,",
            ]
        );
    }

    #[test]
    fn append_writes_the_header_once_and_moves_an_old_layout_aside() {
        let dir = std::env::temp_dir().join(format!("tv_log_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("measurements.csv");
        let old = "unix_seconds,mode,value,verdict,notes\n1,diameter,0.5 in,PASS,\n";
        std::fs::write(&p, old).unwrap();
        let moved = append(&p, &["1,A,F1,diameter,0.5 in,PASS,".into()])
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&moved).unwrap(),
            old,
            "old rows kept intact"
        );
        assert_eq!(append(&p, &["2,A,PART,part,,PASS,".into()]).unwrap(), None);
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            vec![
                HEADER,
                "1,A,F1,diameter,0.5 in,PASS,",
                "2,A,PART,part,,PASS,"
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
