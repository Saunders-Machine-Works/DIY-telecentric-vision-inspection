//! The settings kept between runs: the calibration file, the name of the recipe last loaded or
//! saved, and the part setup as it stood (a `Recipe`, in the recipe's own `key=value` lines).
//! Reading is lenient: an unknown key, a malformed line or a number that is not finite is
//! ignored and the current value kept, so a damaged file can never put the app into a broken
//! state. Files saved before recipes existed read the same, since the keys did not change.

use crate::recipe::Recipe;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub cal_path: String,
    /// The recipe last loaded or saved ("" if none).
    pub recipe_name: String,
    pub recipe: Recipe,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            cal_path: "captures/calibration.txt".into(),
            recipe_name: String::new(),
            recipe: Recipe::default(),
        }
    }
}

impl Settings {
    pub fn to_text(&self) -> String {
        format!(
            "cal={}\nrecipe={}\n{}",
            self.cal_path,
            self.recipe_name,
            self.recipe.to_text()
        )
    }

    /// The settings in `text` laid over the defaults.
    pub fn from_text(text: &str) -> Settings {
        let mut s = Settings {
            recipe: Recipe::parse(text, &["cal", "recipe"]).0,
            ..Settings::default()
        };
        for line in text.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("cal", v)) if !v.is_empty() => s.cal_path = v.to_string(),
                Some(("recipe", v)) if crate::recipe::valid_name(v) => {
                    s.recipe_name = v.to_string();
                }
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::Feature;

    #[test]
    fn round_trips_every_field() {
        let mut thread = Feature::with_size("THREAD", "#10-24");
        thread.rows = (1060, 1300);
        thread.cols = (700, 1700);
        thread.thread_mode = true;
        thread.limits_in.pd_min = 0.1601;
        let shank = Feature {
            name: "SHANK".into(),
            nominal_in: 0.4991,
            plus_in: 0.0003,
            minus_in: 0.0002,
            guard_in: 0.0001,
            apply_tolerance: true,
            ..Feature::default()
        };
        let s = Settings {
            cal_path: "C:\\cal files\\a b.txt".into(),
            recipe_name: "BOLT-10-24".into(),
            recipe: Recipe {
                features: vec![thread, shank],
                part: None,
            },
        };
        assert_eq!(Settings::from_text(&s.to_text()), s);
    }

    #[test]
    fn damaged_lines_keep_the_defaults() {
        let d = Settings::default();
        let text = "rows=500 100
cols=a b
nominal=NaN
plus=-1
guard=inf
bogus
unknown=1
cal=
recipe=a b
size=1/2-99
";
        assert_eq!(Settings::from_text(text), d);
        assert_eq!(Settings::from_text(""), d);
    }

    #[test]
    fn a_file_saved_before_recipes_still_loads() {
        // the exact text the version before recipes wrote
        let old = "cal=captures/calibration.txt
rows=900 1250
cols=686 1683
nominal=0.4991
plus=0.0003
minus=0.0003
guard=0.0
size=1/4-20
thread_mode=true
tolerance=true
";
        let s = Settings::from_text(old);
        assert_eq!(s.recipe.features.len(), 1);
        let f = &s.recipe.features[0];
        assert_eq!(f.name, "F1");
        assert_eq!(f.rows, (900, 1250));
        assert_eq!(f.nominal_in, 0.4991);
        assert_eq!(f.thread_size, "1/4-20");
        // no limits were saved then: the size's catalogue limits apply
        assert_eq!(f.limits_in, Feature::with_size("x", "1/4-20").limits_in);
        assert!(f.thread_mode && f.apply_tolerance);
        assert_eq!(s.recipe_name, "");
        assert_eq!(s.cal_path, "captures/calibration.txt");
    }

    #[test]
    fn tolerance_is_off_unless_saved_on() {
        let first = |t: &str| Settings::from_text(t).recipe.features[0].apply_tolerance;
        assert!(!Settings::default().recipe.features[0].apply_tolerance);
        assert!(!first(
            "nominal=0.25
"
        ));
        assert!(first(
            "tolerance=true
"
        ));
        assert!(!first(
            "tolerance=yes
"
        ));
    }
}
