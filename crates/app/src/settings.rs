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

    #[test]
    fn round_trips_every_field() {
        let mut recipe = Recipe::from_size("#10-24");
        recipe.rows = (1060, 1300);
        recipe.cols = (700, 1700);
        recipe.nominal_in = 0.4991;
        recipe.plus_in = 0.0003;
        recipe.minus_in = 0.0002;
        recipe.guard_in = 0.0001;
        recipe.thread_mode = true;
        recipe.apply_tolerance = true;
        recipe.limits_in.pd_min = 0.1601;
        let s = Settings {
            cal_path: "C:\\cal files\\a b.txt".into(),
            recipe_name: "BOLT-10-24".into(),
            recipe,
        };
        assert_eq!(Settings::from_text(&s.to_text()), s);
    }

    #[test]
    fn damaged_lines_keep_the_defaults() {
        let d = Settings::default();
        let text = "rows=500 100\ncols=a b\nnominal=NaN\nplus=-1\nguard=inf\nbogus\nunknown=1\ncal=\nrecipe=a b\nsize=1/2-99\n";
        assert_eq!(Settings::from_text(text), d);
        assert_eq!(Settings::from_text(""), d);
    }

    #[test]
    fn a_file_saved_before_recipes_still_loads() {
        // the exact text the previous version wrote
        let old = "cal=captures/calibration.txt\nrows=900 1250\ncols=686 1683\nnominal=0.4991\nplus=0.0003\nminus=0.0003\nguard=0.0\nsize=1/4-20\nthread_mode=true\ntolerance=true\n";
        let s = Settings::from_text(old);
        assert_eq!(s.recipe.rows, (900, 1250));
        assert_eq!(s.recipe.nominal_in, 0.4991);
        assert_eq!(s.recipe.thread_size, "1/4-20");
        // no limits were saved then: the size's catalogue limits apply
        assert_eq!(s.recipe.limits_in, Recipe::from_size("1/4-20").limits_in);
        assert!(s.recipe.thread_mode && s.recipe.apply_tolerance);
        assert_eq!(s.recipe_name, "");
    }

    #[test]
    fn tolerance_is_off_unless_saved_on() {
        assert!(!Settings::default().recipe.apply_tolerance);
        assert!(!Settings::from_text("nominal=0.25\n").recipe.apply_tolerance);
        assert!(
            Settings::from_text("tolerance=true\n")
                .recipe
                .apply_tolerance
        );
        assert!(
            !Settings::from_text("tolerance=yes\n")
                .recipe
                .apply_tolerance
        );
    }
}
