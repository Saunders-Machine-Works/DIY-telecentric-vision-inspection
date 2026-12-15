//! A recipe: everything one part number needs to be measured and judged (mode, scan window,
//! diameter tolerance, thread size and its limits), saved as `recipes/<name>.txt` in plain
//! `key=value` lines so it can be read and fixed in a text editor. The calibration is not part
//! of a recipe: it belongs to the camera, not to the part.
//!
//! The same text format holds the app's saved settings (see `settings.rs`). Parsing returns the
//! recipe together with every problem it found: the saved settings ignore the problems (a damaged
//! file must never stop the app starting), a recipe file with any problem is refused (a typo must
//! never quietly measure a part against another part's limits).

use metrology_core::thread_standard::{unified_catalog, ThreadLimits, MM_PER_IN};
use std::path::Path;

/// The editable limits of a thread, in inches (kept in inches so editing never converts back
/// and forth).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimitsIn {
    pub major_max: f64,
    pub major_min: f64,
    pub minor_max: f64,
    pub minor_min: f64,
    pub pd_max: f64,
    pub pd_min: f64,
}

impl LimitsIn {
    pub fn of(l: &ThreadLimits) -> Self {
        LimitsIn {
            major_max: l.major_max_mm / MM_PER_IN,
            major_min: l.major_min_mm / MM_PER_IN,
            minor_max: l.minor_max_mm / MM_PER_IN,
            minor_min: l.minor_min_mm / MM_PER_IN,
            pd_max: l.pd_max_mm / MM_PER_IN,
            pd_min: l.pd_min_mm / MM_PER_IN,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub rows: (usize, usize),
    pub cols: (usize, usize),
    pub thread_mode: bool,
    /// Judge diameters against the tolerance (off: show the reading only).
    pub apply_tolerance: bool,
    pub nominal_in: f64,
    pub plus_in: f64,
    pub minus_in: f64,
    pub guard_in: f64,
    /// A name from the unified thread catalogue, e.g. "1/2-13".
    pub thread_size: String,
    pub limits_in: LimitsIn,
}

impl Default for Recipe {
    fn default() -> Self {
        let size = "1/2-13";
        Recipe {
            rows: (940, 1460),
            cols: (760, 1640),
            thread_mode: false,
            apply_tolerance: false,
            nominal_in: 0.5,
            plus_in: 0.0005,
            minus_in: 0.0005,
            guard_in: 0.0,
            thread_size: size.into(),
            limits_in: catalog_limits(size).expect("the default size is in the catalogue"),
        }
    }
}

#[cfg(test)]
impl Recipe {
    /// The default recipe for catalogue size `size`, with its catalogue limits.
    pub fn from_size(size: &str) -> Recipe {
        Recipe {
            thread_size: size.into(),
            limits_in: catalog_limits(size).expect("a catalogue size"),
            ..Recipe::default()
        }
    }
}

/// The class 2A limits of a catalogue size, in inches.
fn catalog_limits(size: &str) -> Option<LimitsIn> {
    unified_catalog()
        .iter()
        .find(|t| t.name == size)
        .map(LimitsIn::of)
}

const LIMIT_KEYS: [&str; 6] = [
    "major_max",
    "major_min",
    "minor_max",
    "minor_min",
    "pd_max",
    "pd_min",
];

impl Recipe {
    pub fn to_text(&self) -> String {
        let l = &self.limits_in;
        let mut t = format!(
            "rows={} {}\ncols={} {}\nthread_mode={}\ntolerance={}\nnominal={:?}\nplus={:?}\nminus={:?}\nguard={:?}\nsize={}\n",
            self.rows.0,
            self.rows.1,
            self.cols.0,
            self.cols.1,
            self.thread_mode,
            self.apply_tolerance,
            self.nominal_in,
            self.plus_in,
            self.minus_in,
            self.guard_in,
            self.thread_size,
        );
        let values = [
            l.major_max,
            l.major_min,
            l.minor_max,
            l.minor_min,
            l.pd_max,
            l.pd_min,
        ];
        for (k, v) in LIMIT_KEYS.iter().zip(values) {
            t.push_str(&format!("{k}={v:?}\n"));
        }
        t
    }

    /// The recipe in `text` laid over the defaults, and a line for each problem found: a
    /// malformed line or value (the default is kept), an unknown key, or an unknown thread size.
    /// Keys listed in `also_known` are skipped without complaint. Thread limits missing from the
    /// text are the catalogue's for the size.
    pub fn parse(text: &str, also_known: &[&str]) -> (Recipe, Vec<String>) {
        let mut r = Recipe::default();
        let mut problems = Vec::new();
        let pair = |v: &str| -> Option<(usize, usize)> {
            let mut it = v.split_whitespace().map(|x| x.parse::<usize>().ok());
            match (it.next().flatten(), it.next().flatten(), it.next()) {
                (Some(a), Some(b), None) if a < b => Some((a, b)),
                _ => None,
            }
        };
        let num = |v: &str| v.trim().parse::<f64>().ok().filter(|x| x.is_finite());
        let size_num = |v: &str| num(v).filter(|x| *x >= 0.0);
        let flag = |v: &str| match v.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        let mut limits: [Option<f64>; 6] = [None; 6];
        let mut size_given = false;
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                problems.push(format!("line {}: not key=value: {line}", n + 1));
                continue;
            };
            let k = k.trim();
            let ok = match k {
                "rows" => pair(v).map(|p| r.rows = p).is_some(),
                "cols" => pair(v).map(|p| r.cols = p).is_some(),
                "thread_mode" => flag(v).map(|b| r.thread_mode = b).is_some(),
                "tolerance" => flag(v).map(|b| r.apply_tolerance = b).is_some(),
                "nominal" => num(v).map(|x| r.nominal_in = x).is_some(),
                "plus" => size_num(v).map(|x| r.plus_in = x).is_some(),
                "minus" => size_num(v).map(|x| r.minus_in = x).is_some(),
                "guard" => size_num(v).map(|x| r.guard_in = x).is_some(),
                "size" => {
                    let size = v.trim();
                    let known = catalog_limits(size).is_some();
                    if known {
                        r.thread_size = size.to_string();
                        size_given = true;
                    }
                    known
                }
                _ => match LIMIT_KEYS.iter().position(|l| *l == k) {
                    Some(i) => num(v).map(|x| limits[i] = Some(x)).is_some(),
                    None if also_known.contains(&k) => true,
                    None => {
                        problems.push(format!("line {}: unknown key {k}", n + 1));
                        continue;
                    }
                },
            };
            if !ok {
                problems.push(format!("line {}: bad value for {k}: {}", n + 1, v.trim()));
            }
        }
        // limits are only meaningful for the size they were written for: without a valid size,
        // the default size keeps its own catalogue limits
        if size_given {
            let base = catalog_limits(&r.thread_size).expect("checked when parsed");
            let pick = |i: usize, catalog: f64| limits[i].unwrap_or(catalog);
            r.limits_in = LimitsIn {
                major_max: pick(0, base.major_max),
                major_min: pick(1, base.major_min),
                minor_max: pick(2, base.minor_max),
                minor_min: pick(3, base.minor_min),
                pd_max: pick(4, base.pd_max),
                pd_min: pick(5, base.pd_min),
            };
        }
        problems.extend(r.nonsense());
        (r, problems)
    }

    /// Values each fine on its own that make no sense together: a limit that is not positive or
    /// a minimum above its maximum, a nominal that is not positive, or a tolerance switched on
    /// with no band. Such a recipe would judge every part wrongly.
    fn nonsense(&self) -> Vec<String> {
        let l = &self.limits_in;
        let mut out = Vec::new();
        for (what, min, max) in [
            ("major", l.major_min, l.major_max),
            ("minor", l.minor_min, l.minor_max),
            ("pd", l.pd_min, l.pd_max),
        ] {
            if min <= 0.0 || min > max {
                out.push(format!(
                    "{what}_min {min} and {what}_max {max} are not a valid range"
                ));
            }
        }
        if self.nominal_in <= 0.0 {
            out.push(format!("nominal {} is not positive", self.nominal_in));
        }
        if self.apply_tolerance && self.plus_in + self.minus_in <= 0.0 {
            out.push("tolerance is on but plus and minus are both zero".into());
        }
        out
    }
}

/// True for a name the robot can send as one word and every file system accepts: 1 to 64
/// letters, digits, '.', '-' or '_', not starting with '.', and not a Windows device name
/// (CON, NUL, COM1, ...), which Windows refuses as a file name even with an extension.
pub fn valid_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT"))
            && base.len() == 4
            && base.as_bytes()[3].is_ascii_digit());
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && !device
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The recipes saved in `dir`, sorted by name (none if the folder does not exist yet).
pub fn list(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?;
            (p.extension()?.eq_ignore_ascii_case("txt") && valid_name(stem))
                .then(|| stem.to_string())
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The spelling on disk of recipe `name`, matched ignoring case (Windows and macOS file names
/// ignore case, so `bolt-a` and `Bolt-A` are one recipe and the robot may send either).
pub fn resolve(dir: &Path, name: &str) -> Option<String> {
    list(dir).into_iter().find(|n| n.eq_ignore_ascii_case(name))
}

/// Load recipe `name` (any case) from `dir`, with its spelling on disk; any problem in the
/// file refuses it.
pub fn load(dir: &Path, name: &str) -> Result<(String, Recipe), String> {
    if !valid_name(name) {
        return Err(format!("{name:?} is not a valid recipe name"));
    }
    let name = resolve(dir, name).ok_or_else(|| format!("there is no recipe {name}"))?;
    let path = dir.join(format!("{name}.txt"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    match Recipe::parse(&text, &[]) {
        (r, problems) if problems.is_empty() => Ok((name, r)),
        (_, problems) => Err(format!("recipe {name} has errors: {}", problems.join("; "))),
    }
}

/// Save `r` as recipe `name` in `dir` and return the name it was saved under: an existing
/// recipe's spelling when `name` matches one ignoring case. Refused unless `r` would load back
/// exactly as it is, so a saved recipe can never be one that loading then refuses. The file is
/// written beside the old one and renamed over it, so a crash leaves the old or the new recipe,
/// never half of one.
pub fn save(dir: &Path, name: &str, r: &Recipe) -> Result<String, String> {
    if !valid_name(name) {
        return Err(format!(
            "{name:?} is not a valid recipe name: use letters, digits, '.', '-' or '_'"
        ));
    }
    let text = r.to_text();
    match Recipe::parse(&text, &[]) {
        (back, problems) if problems.is_empty() && back == *r => {}
        (_, problems) if !problems.is_empty() => {
            return Err(format!("not saved: {}", problems.join("; ")));
        }
        (_, _) => return Err("not saved: it would not load back identically".into()),
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let name = resolve(dir, name).unwrap_or_else(|| name.to_string());
    let path = dir.join(format!("{name}.txt"));
    let tmp = dir.join(format!("{name}.txt.tmp"));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(name)
}

/// `name` if recipe `name` in `dir` loads and equals `current`; `None` if it is missing,
/// damaged, or the setup was edited after it was loaded (so it must not be called that recipe).
pub fn matching_name(dir: &Path, name: &str, current: &Recipe) -> Option<String> {
    load(dir, name)
        .ok()
        .filter(|(_, r)| r == current)
        .map(|(n, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh empty folder under the system temp folder.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("tv_recipes_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn bolt() -> Recipe {
        let mut r = Recipe::from_size("1/4-20");
        r.thread_mode = true;
        r.rows = (900, 1250);
        r.cols = (700, 1600);
        r.limits_in.pd_max = 0.2164; // tightened by hand
        r
    }

    #[test]
    fn a_recipe_round_trips_with_its_edited_limits() {
        let r = bolt();
        let (back, problems) = Recipe::parse(&r.to_text(), &[]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(back, r);
        assert_eq!(back.limits_in.pd_max, 0.2164);
    }

    #[test]
    fn missing_limits_are_the_sizes_catalogue_limits() {
        let (r, problems) = Recipe::parse(
            "size=1/4-20
thread_mode=true
",
            &[],
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(r.thread_size, "1/4-20");
        assert_eq!(r.limits_in, Recipe::from_size("1/4-20").limits_in);
        assert_ne!(r.limits_in, Recipe::default().limits_in);
    }

    #[test]
    fn every_problem_is_reported_with_its_line() {
        let text = "rows=900
size=1/2-99
nominal=abc
plus=-0.1
flavour=salt
no equals
tolerance=yes
";
        let (r, problems) = Recipe::parse(text, &[]);
        assert_eq!(
            problems,
            vec![
                "line 1: bad value for rows: 900",
                "line 2: bad value for size: 1/2-99",
                "line 3: bad value for nominal: abc",
                "line 4: bad value for plus: -0.1",
                "line 5: unknown key flavour",
                "line 6: not key=value: no equals",
                "line 7: bad value for tolerance: yes",
            ]
        );
        // every bad value kept its default
        assert_eq!(r, Recipe::default());
    }

    #[test]
    fn names_are_one_word_safe_for_files_and_the_robot() {
        for good in ["BOLT-1-4-20", "pin_0.5009", "A", &"x".repeat(64)] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "CON",
            "nul.part",
            "com1",
            "LPT9",
            "",
            ".hidden",
            "1/2-13",
            "two words",
            "a\\b",
            "..",
            "ü",
            &"x".repeat(65),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn save_list_and_load_from_a_folder() {
        let dir = temp_dir("roundtrip");
        assert!(list(&dir).is_empty(), "a missing folder lists nothing");
        save(&dir, "bolt-b", &bolt()).unwrap();
        save(&dir, "Bolt-A", &Recipe::default()).unwrap();
        std::fs::write(dir.join("notes.md"), "not a recipe").unwrap();
        std::fs::write(dir.join("bad name.txt"), "size=1/4-20").unwrap();
        assert_eq!(list(&dir), vec!["Bolt-A", "bolt-b"]);
        assert_eq!(load(&dir, "bolt-b").unwrap(), ("bolt-b".into(), bolt()));
        // any case finds it, and reports the spelling on disk
        assert_eq!(load(&dir, "BOLT-B").unwrap().0, "bolt-b");
        assert!(save(&dir, "../escape", &bolt()).is_err());
        assert!(load(&dir, "../escape").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_or_missing_recipe_is_refused_not_defaulted() {
        let dir = temp_dir("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("typo.txt"),
            "size=1/4-2O
thread_mode=true
",
        )
        .unwrap();
        let e = load(&dir, "typo").unwrap_err();
        assert_eq!(
            e,
            "recipe typo has errors: line 1: bad value for size: 1/4-2O"
        );
        assert_eq!(
            load(&dir, "absent").unwrap_err(),
            "there is no recipe absent"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_recipe_that_would_not_load_back_is_not_saved() {
        let dir = temp_dir("unsaveable");
        let mut upside_down = bolt();
        upside_down.rows = (1460, 940);
        let e = save(&dir, "upside-down", &upside_down).unwrap_err();
        assert!(e.starts_with("not saved:"), "{e}");
        let mut swapped = bolt();
        swapped.limits_in.pd_min = 0.3;
        swapped.limits_in.pd_max = 0.2;
        assert_eq!(
            save(&dir, "swapped", &swapped).unwrap_err(),
            "not saved: pd_min 0.3 and pd_max 0.2 are not a valid range"
        );
        assert!(list(&dir).is_empty(), "nothing was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limits_and_tolerances_that_make_no_sense_are_problems() {
        let text = "size=1/4-20\nmajor_min=-0.1\nmajor_max=0.249\nnominal=0\ntolerance=true\nplus=0\nminus=0\n";
        let (_, problems) = Recipe::parse(text, &[]);
        assert_eq!(
            problems,
            vec![
                "major_min -0.1 and major_max 0.249 are not a valid range",
                "nominal 0 is not positive",
                "tolerance is on but plus and minus are both zero",
            ]
        );
        assert!(Recipe::parse(&Recipe::default().to_text(), &[])
            .1
            .is_empty());
    }

    #[test]
    fn saving_in_another_case_keeps_the_existing_spelling() {
        let dir = temp_dir("case");
        assert_eq!(save(&dir, "Bolt-A", &Recipe::default()).unwrap(), "Bolt-A");
        assert_eq!(save(&dir, "bolt-a", &bolt()).unwrap(), "Bolt-A");
        assert_eq!(list(&dir), vec!["Bolt-A"]);
        assert_eq!(load(&dir, "bolt-a").unwrap(), ("Bolt-A".into(), bolt()));
        assert!(!dir.join("Bolt-A.txt.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_saved_name_is_kept_only_while_the_setup_matches_the_file() {
        let dir = temp_dir("matching");
        save(&dir, "BOLT", &bolt()).unwrap();
        assert_eq!(matching_name(&dir, "bolt", &bolt()), Some("BOLT".into()));
        let mut edited = bolt();
        edited.rows = (901, 1250);
        assert_eq!(matching_name(&dir, "BOLT", &edited), None);
        assert_eq!(matching_name(&dir, "gone", &bolt()), None);
        assert_eq!(matching_name(&dir, "", &bolt()), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
