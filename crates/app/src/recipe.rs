//! A recipe: everything one part number needs to be measured and judged, saved as
//! `recipes/<name>.txt` in plain `key=value` lines so it can be read and fixed in a text editor.
//! A recipe is a list of features (a thread, a plain diameter, ...), each with its own name,
//! scan window and tolerance or thread limits; one measurement measures them all on the same
//! image. The calibration is not part of a recipe: it belongs to the camera, not to the part.
//!
//! In the file each feature starts with a `[feature NAME]` line. Lines before the first such
//! header form one feature named `F1`, so files written before features existed still read.
//! An optional `[part]` section holds where the part stood when the scan windows were taught
//! (`position = TOP_ROW CENTRE_COLUMN`); with it the windows follow the part, without it they
//! stay where they were drawn.
//!
//! The same text format holds the app's saved settings (see `settings.rs`). Parsing returns the
//! recipe together with every problem it found: the saved settings ignore the problems (a damaged
//! file must never stop the app starting), a recipe file with any problem is refused (a typo must
//! never quietly measure a part against another part's limits).

use metrology_core::diameter::DiameterWindow;
use metrology_core::locate::PartPosition;
use metrology_core::thread_standard::{unified_catalog, ThreadLimits, MM_PER_IN};
use std::path::Path;
use std::sync::OnceLock;

/// Most features one recipe may hold.
pub const MAX_FEATURES: usize = 8;

/// The name of the feature made from lines before any `[feature ...]` header.
pub const FIRST_FEATURE: &str = "F1";

/// The unified thread catalogue (#10 to 1/2 in, UNC and UNF), built once.
pub fn catalog() -> &'static [ThreadLimits] {
    static CATALOG: OnceLock<Vec<ThreadLimits>> = OnceLock::new();
    CATALOG.get_or_init(unified_catalog)
}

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

/// One thing measured on a part: a thread or a plain diameter, in its own scan window.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    /// One word (see `valid_name`), unique in its recipe ignoring case.
    pub name: String,
    pub rows: (usize, usize),
    pub cols: (usize, usize),
    pub thread_mode: bool,
    /// Judge the diameter against the tolerance (off: show the reading only).
    pub apply_tolerance: bool,
    pub nominal_in: f64,
    pub plus_in: f64,
    pub minus_in: f64,
    pub guard_in: f64,
    /// A name from the unified thread catalogue, e.g. "1/2-13".
    pub thread_size: String,
    pub limits_in: LimitsIn,
}

impl Default for Feature {
    fn default() -> Self {
        let size = "1/2-13";
        Feature {
            name: FIRST_FEATURE.into(),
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

/// The class 2A limits of a catalogue size, in inches.
fn catalog_limits(size: &str) -> Option<LimitsIn> {
    catalog().iter().find(|t| t.name == size).map(LimitsIn::of)
}

const LIMIT_KEYS: [&str; 6] = [
    "major_max",
    "major_min",
    "minor_max",
    "minor_min",
    "pd_max",
    "pd_min",
];

impl Feature {
    #[cfg(test)]
    /// The default feature for catalogue size `size`, with its catalogue limits (or the default
    /// size's if `size` is not in the catalogue).
    pub fn with_size(name: &str, size: &str) -> Feature {
        let d = Feature::default();
        Feature {
            name: name.into(),
            thread_size: catalog_limits(size).map_or(d.thread_size.clone(), |_| size.into()),
            limits_in: catalog_limits(size).unwrap_or(d.limits_in),
            ..d
        }
    }

    pub fn window(&self) -> DiameterWindow {
        DiameterWindow {
            rows: self.rows,
            cols: self.cols,
        }
    }

    /// The thread's catalogue entry (the first if the size is not in it, which parsing never
    /// gives).
    fn catalog_entry(&self) -> &'static ThreadLimits {
        catalog()
            .iter()
            .find(|t| t.name == self.thread_size)
            .unwrap_or(&catalog()[0])
    }

    /// Threads per inch of the selected size.
    pub fn tpi(&self) -> f64 {
        self.catalog_entry().tpi()
    }

    /// The thread's catalogue entry with the edited limits, in millimetres. A size not in the
    /// catalogue (parsing never gives one) falls back to the first entry.
    pub fn limits_mm(&self) -> ThreadLimits {
        let base = self.catalog_entry();
        let l = self.limits_in;
        ThreadLimits {
            major_max_mm: l.major_max * MM_PER_IN,
            major_min_mm: l.major_min * MM_PER_IN,
            minor_max_mm: l.minor_max * MM_PER_IN,
            minor_min_mm: l.minor_min * MM_PER_IN,
            pd_max_mm: l.pd_max * MM_PER_IN,
            pd_min_mm: l.pd_min * MM_PER_IN,
            ..base.clone()
        }
    }

    fn to_text(&self) -> String {
        let l = &self.limits_in;
        let mut t = format!(
            "[feature {}]\nrows={} {}\ncols={} {}\nthread_mode={}\ntolerance={}\nnominal={:?}\nplus={:?}\nminus={:?}\nguard={:?}\nsize={}\n",
            self.name,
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

    /// The feature in `lines` (numbered from 1) laid over the defaults, its problems, and
    /// whether any line was one of its keys (a section of only `also_known` keys is no feature).
    fn parse<'a>(
        name: &str,
        lines: impl Iterator<Item = (usize, &'a str)>,
        also_known: &[&str],
    ) -> (Feature, Vec<String>, bool) {
        let mut f = Feature {
            name: name.into(),
            ..Feature::default()
        };
        let mut problems = Vec::new();
        let mut any_key = false;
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
        for (n, line) in lines {
            if line.trim().is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                problems.push(format!("line {n}: not key=value: {line}"));
                any_key = true;
                continue;
            };
            let k = k.trim();
            if also_known.contains(&k) {
                continue;
            }
            any_key = true;
            let ok = match k {
                "rows" => pair(v).map(|p| f.rows = p).is_some(),
                "cols" => pair(v).map(|p| f.cols = p).is_some(),
                "thread_mode" => flag(v).map(|b| f.thread_mode = b).is_some(),
                "tolerance" => flag(v).map(|b| f.apply_tolerance = b).is_some(),
                "nominal" => num(v).map(|x| f.nominal_in = x).is_some(),
                "plus" => size_num(v).map(|x| f.plus_in = x).is_some(),
                "minus" => size_num(v).map(|x| f.minus_in = x).is_some(),
                "guard" => size_num(v).map(|x| f.guard_in = x).is_some(),
                "size" => {
                    let size = v.trim();
                    let known = catalog_limits(size).is_some();
                    if known {
                        f.thread_size = size.to_string();
                        size_given = true;
                    }
                    known
                }
                _ => match LIMIT_KEYS.iter().position(|l| *l == k) {
                    Some(i) => num(v).map(|x| limits[i] = Some(x)).is_some(),
                    None => {
                        problems.push(format!("line {n}: unknown key {k}"));
                        continue;
                    }
                },
            };
            if !ok {
                problems.push(format!("line {n}: bad value for {k}: {}", v.trim()));
            }
        }
        // limits are only meaningful for the size they were written for: without a valid size,
        // the default size keeps its own catalogue limits
        if size_given {
            let base = catalog_limits(&f.thread_size).expect("checked when parsed");
            let pick = |i: usize, catalog: f64| limits[i].unwrap_or(catalog);
            f.limits_in = LimitsIn {
                major_max: pick(0, base.major_max),
                major_min: pick(1, base.major_min),
                minor_max: pick(2, base.minor_max),
                minor_min: pick(3, base.minor_min),
                pd_max: pick(4, base.pd_max),
                pd_min: pick(5, base.pd_min),
            };
        }
        problems.extend(f.nonsense());
        (f, problems, any_key)
    }

    /// Values each fine on its own that make no sense together: a limit that is not positive or
    /// a minimum above its maximum, a nominal that is not positive, or a tolerance switched on
    /// with no band. Such a feature would judge every part wrongly.
    fn nonsense(&self) -> Vec<String> {
        let l = &self.limits_in;
        let name = &self.name;
        let mut out = Vec::new();
        for (what, min, max) in [
            ("major", l.major_min, l.major_max),
            ("minor", l.minor_min, l.minor_max),
            ("pd", l.pd_min, l.pd_max),
        ] {
            if min <= 0.0 || min > max {
                out.push(format!(
                    "{name}: {what}_min {min} and {what}_max {max} are not a valid range"
                ));
            }
        }
        if self.nominal_in <= 0.0 {
            out.push(format!(
                "{name}: nominal {} is not positive",
                self.nominal_in
            ));
        }
        if self.apply_tolerance && self.plus_in + self.minus_in <= 0.0 {
            out.push(format!(
                "{name}: tolerance is on but plus and minus are both zero"
            ));
        }
        out
    }
}

/// The lines of one `[feature NAME]` section, numbered from 1, and its header's line number.
struct Section<'a> {
    name: String,
    at: usize,
    lines: Vec<(usize, &'a str)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    /// At least one.
    pub features: Vec<Feature>,
    /// Where the part stood when the windows were drawn, if they follow the part.
    pub part: Option<PartPosition>,
}

impl Default for Recipe {
    fn default() -> Self {
        Recipe {
            features: vec![Feature::default()],
            part: None,
        }
    }
}

impl Recipe {
    /// Why the features cannot be measured and logged as they are named: a name that is not one
    /// word, or two features with one name (their results could not be told apart). `None` if
    /// the names are fine.
    pub fn name_problem(&self) -> Option<String> {
        for (i, f) in self.features.iter().enumerate() {
            if !valid_name(&f.name) {
                return Some(format!("feature name {:?} is not one word", f.name));
            }
            if self.features[..i]
                .iter()
                .any(|g| g.name.eq_ignore_ascii_case(&f.name))
            {
                return Some(format!("two features are named {}", f.name));
            }
        }
        None
    }

    pub fn to_text(&self) -> String {
        // the column is written in full so it reads back exactly
        let part = self.part.map_or(String::new(), |p| {
            format!(
                "[part]
position = {} {}
",
                p.top_row, p.centre_col
            )
        });
        part + &self
            .features
            .iter()
            .map(Feature::to_text)
            .collect::<String>()
    }

    /// The recipe in `text` and a line for each problem found: a malformed line or value (the
    /// default is kept), an unknown key or thread size, a feature name that is not one word or is
    /// used twice, or too many features. Keys listed in `also_known` are skipped without
    /// complaint. Thread limits missing from a feature are the catalogue's for its size. A text
    /// with no feature at all gives the default recipe.
    pub fn parse(text: &str, also_known: &[&str]) -> (Recipe, Vec<String>) {
        let mut problems = Vec::new();
        let mut sections = vec![Section {
            name: FIRST_FEATURE.into(),
            at: 0,
            lines: Vec::new(),
        }];
        let mut part_lines: Option<Vec<(usize, &str)>> = None;
        let mut in_part = false;
        for (i, line) in text.lines().enumerate() {
            let t = line.trim();
            if t == "[part]" {
                if part_lines.is_some() {
                    problems.push(format!("line {}: a second [part] section", i + 1));
                }
                part_lines.get_or_insert_with(Vec::new);
                in_part = true;
                continue;
            }
            if t.starts_with('[') {
                in_part = false;
            } else if in_part {
                part_lines.get_or_insert_with(Vec::new).push((i + 1, line));
                continue;
            }
            if t.starts_with('[') {
                match t
                    .strip_prefix("[feature ")
                    .and_then(|r| r.strip_suffix(']'))
                {
                    Some(name) => sections.push(Section {
                        name: name.trim().to_string(),
                        at: i + 1,
                        lines: Vec::new(),
                    }),
                    None => {
                        problems.push(format!("line {}: not a [feature NAME] header: {t}", i + 1))
                    }
                }
            } else {
                let last = sections.last_mut().expect("never empty");
                last.lines.push((i + 1, line));
            }
        }
        let mut features: Vec<Feature> = Vec::new();
        for (k, Section { name, at, lines }) in sections.into_iter().enumerate() {
            let (f, mut p, any_key) = Feature::parse(&name, lines.into_iter(), also_known);
            // the unnamed lines before the first header are a feature only if they say something
            if k == 0 && !any_key {
                continue;
            }
            if !valid_name(&name) {
                p.insert(
                    0,
                    format!("line {at}: {name:?} is not a valid feature name"),
                );
            } else if features.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) {
                p.insert(0, format!("line {at}: feature {name} is named twice"));
            }
            problems.extend(p);
            features.push(f);
        }
        if features.len() > MAX_FEATURES {
            problems.push(format!(
                "{} features: at most {MAX_FEATURES} are allowed",
                features.len()
            ));
        }
        if features.is_empty() {
            features.push(Feature::default());
        }
        let part = part_lines.and_then(|lines| parse_part(&lines, &mut problems));
        (Recipe { features, part }, problems)
    }
}

/// The part position in the lines of a `[part]` section; a problem for each bad line, and
/// `None` unless exactly one good `position` line is there.
fn parse_part(lines: &[(usize, &str)], problems: &mut Vec<String>) -> Option<PartPosition> {
    let mut found = None;
    let before = problems.len();
    for &(n, line) in lines {
        if line.trim().is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            problems.push(format!("line {n}: not key=value: {line}"));
            continue;
        };
        if k.trim() != "position" {
            problems.push(format!("line {n}: unknown key in [part]: {}", k.trim()));
            continue;
        }
        let mut it = v.split_whitespace();
        let row = it.next().and_then(|x| x.parse::<usize>().ok());
        let col = it.next().and_then(|x| x.parse::<f64>().ok());
        match (row, col, it.next()) {
            (Some(top_row), Some(centre_col), None)
                if centre_col.is_finite() && centre_col >= 0.0 =>
            {
                if found.is_some() {
                    problems.push(format!("line {n}: a second part position"));
                }
                found = Some(PartPosition {
                    top_row,
                    centre_col,
                });
            }
            _ => problems.push(format!(
                "line {n}: position must be a row and a column: {}",
                v.trim()
            )),
        }
    }
    if found.is_none() && problems.len() == before {
        problems.push("[part] has no position".into());
    }
    found.filter(|_| problems.len() == before)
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

    fn thread() -> Feature {
        let mut f = Feature::with_size("THREAD", "1/4-20");
        f.thread_mode = true;
        f.rows = (900, 1250);
        f.cols = (700, 1600);
        f.limits_in.pd_max = 0.2164; // tightened by hand
        f
    }

    fn shank() -> Feature {
        Feature {
            name: "SHANK".into(),
            rows: (1300, 1500),
            nominal_in: 0.1900,
            plus_in: 0.0,
            minus_in: 0.0020,
            apply_tolerance: true,
            ..Feature::default()
        }
    }

    /// A bolt: a 1/4-20 thread and a 0.190 shank.
    fn bolt() -> Recipe {
        Recipe {
            features: vec![thread(), shank()],
            part: None,
        }
    }

    #[test]
    fn a_taught_part_position_round_trips_exactly() {
        let r = Recipe {
            part: Some(PartPosition {
                top_row: 92,
                centre_col: 1295.0915581158815,
            }),
            ..bolt()
        };
        let text = r.to_text();
        assert!(
            text.starts_with(
                "[part]
position = 92 1295.0915581158815
[feature THREAD]
"
            ),
            "{text}"
        );
        assert_eq!(Recipe::parse(&text, &[]), (r, vec![]));
        // a recipe without one has fixed boxes
        assert_eq!(Recipe::parse(&bolt().to_text(), &[]).0.part, None);
    }

    #[test]
    fn a_bad_part_section_is_a_problem_and_follows_nothing() {
        let features = bolt().to_text();
        for (part, problem) in [
            (
                "[part]
position = 92
",
                "line 2: position must be a row and a column: 92",
            ),
            (
                "[part]
position = -3 100
",
                "line 2: position must be a row and a column: -3 100",
            ),
            (
                "[part]
position = 9 NaN
",
                "line 2: position must be a row and a column: 9 NaN",
            ),
            (
                "[part]
place = 9 100
",
                "line 2: unknown key in [part]: place",
            ),
            (
                "[part]
",
                "[part] has no position",
            ),
            (
                "[part]
position = 9 100
[part]
position = 9 100
",
                "line 3: a second [part] section",
            ),
        ] {
            let (r, problems) = Recipe::parse(&format!("{part}{features}"), &[]);
            assert_eq!(r.part, None, "{part}");
            assert_eq!(
                problems.first().map(String::as_str),
                Some(problem),
                "{part}"
            );
            assert_eq!(
                r.features,
                bolt().features,
                "the features still read: {part}"
            );
        }
    }

    #[test]
    fn a_two_feature_recipe_round_trips_with_its_edited_limits() {
        let r = bolt();
        let text = r.to_text();
        assert!(text.starts_with("[feature THREAD]\n"), "{text}");
        assert!(text.contains("\n[feature SHANK]\n"), "{text}");
        let (back, problems) = Recipe::parse(&text, &[]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(back, r);
        assert_eq!(back.features[0].limits_in.pd_max, 0.2164);
    }

    #[test]
    fn a_file_from_before_features_is_one_feature_named_f1() {
        let old = "rows=900 1250\ncols=700 1600\nthread_mode=true\nsize=1/4-20\n";
        let (r, problems) = Recipe::parse(old, &[]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(r.features.len(), 1);
        let f = &r.features[0];
        assert_eq!(
            (f.name.as_str(), f.rows, f.thread_mode),
            ("F1", (900, 1250), true)
        );
        assert_eq!(f.limits_in, Feature::with_size("x", "1/4-20").limits_in);
    }

    #[test]
    fn missing_limits_are_the_sizes_catalogue_limits() {
        let (r, problems) = Recipe::parse("[feature T]\nsize=1/4-20\nthread_mode=true\n", &[]);
        assert!(problems.is_empty(), "{problems:?}");
        let f = &r.features[0];
        assert_eq!(f.thread_size, "1/4-20");
        assert_eq!(f.limits_in, Feature::with_size("T", "1/4-20").limits_in);
        assert_ne!(f.limits_in, Feature::default().limits_in);
    }

    #[test]
    fn every_problem_is_reported_with_its_line() {
        let text = "[feature A]\nrows=900\nsize=1/2-99\nnominal=abc\nplus=-0.1\nflavour=salt\nno equals\ntolerance=yes\n[featur B]\n";
        let (r, problems) = Recipe::parse(text, &[]);
        assert_eq!(
            problems,
            vec![
                "line 9: not a [feature NAME] header: [featur B]",
                "line 2: bad value for rows: 900",
                "line 3: bad value for size: 1/2-99",
                "line 4: bad value for nominal: abc",
                "line 5: bad value for plus: -0.1",
                "line 6: unknown key flavour",
                "line 7: not key=value: no equals",
                "line 8: bad value for tolerance: yes",
            ]
        );
        // every bad value kept its default
        let a = Feature {
            name: "A".into(),
            ..Feature::default()
        };
        assert_eq!(r.features, vec![a]);
    }

    #[test]
    fn feature_names_must_be_one_word_and_unique() {
        let text = "[feature THREAD]\n[feature two words]\n[feature thread]\n";
        let (r, problems) = Recipe::parse(text, &[]);
        assert_eq!(
            problems,
            vec![
                "line 2: \"two words\" is not a valid feature name",
                "line 3: feature thread is named twice",
            ]
        );
        assert_eq!(r.features.len(), 3);
    }

    #[test]
    fn a_bad_or_repeated_feature_name_blocks_measuring() {
        assert_eq!(bolt().name_problem(), None);
        let mut twins = bolt();
        twins.features[1].name = "Thread".into();
        assert_eq!(
            twins.name_problem().as_deref(),
            Some("two features are named Thread")
        );
        let mut spaced = bolt();
        spaced.features[0].name = "MY THREAD".into();
        assert_eq!(
            spaced.name_problem().as_deref(),
            Some("feature name \"MY THREAD\" is not one word")
        );
    }

    #[test]
    fn more_than_eight_features_is_a_problem() {
        let text: String = (1..=9).map(|i| format!("[feature D{i}]\n")).collect();
        let (r, problems) = Recipe::parse(&text, &[]);
        assert_eq!(r.features.len(), 9);
        assert_eq!(problems, vec!["9 features: at most 8 are allowed"]);
    }

    #[test]
    fn an_empty_text_is_the_default_recipe() {
        assert_eq!(Recipe::parse("", &[]), (Recipe::default(), vec![]));
        // only keys of the caller's own: still no feature of its own
        assert_eq!(Recipe::parse("cal=x.txt\n", &["cal"]).0, Recipe::default());
    }

    #[test]
    fn limits_mm_carry_the_edited_limits_and_the_sizes_pitch() {
        let l = thread().limits_mm();
        assert_eq!(l.name, "1/4-20");
        assert!((l.pitch_mm - 25.4 / 20.0).abs() < 1e-12);
        assert!((l.pd_max_mm - 0.2164 * 25.4).abs() < 1e-12);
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
            "a:b",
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
        std::fs::write(dir.join("typo.txt"), "size=1/4-2O\nthread_mode=true\n").unwrap();
        assert_eq!(
            load(&dir, "typo").unwrap_err(),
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
        upside_down.features[1].rows = (1460, 940);
        let e = save(&dir, "upside-down", &upside_down).unwrap_err();
        assert!(e.starts_with("not saved:"), "{e}");
        let mut swapped = bolt();
        swapped.features[0].limits_in.pd_min = 0.3;
        swapped.features[0].limits_in.pd_max = 0.2;
        assert_eq!(
            save(&dir, "swapped", &swapped).unwrap_err(),
            "not saved: THREAD: pd_min 0.3 and pd_max 0.2 are not a valid range"
        );
        let mut twins = bolt();
        twins.features[1].name = "thread".into();
        assert_eq!(
            save(&dir, "twins", &twins).unwrap_err(),
            "not saved: line 17: feature thread is named twice"
        );
        assert!(list(&dir).is_empty(), "nothing was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limits_and_tolerances_that_make_no_sense_are_problems() {
        let text = "[feature D]\nsize=1/4-20\nmajor_min=-0.1\nmajor_max=0.249\nnominal=0\ntolerance=true\nplus=0\nminus=0\n";
        let (_, problems) = Recipe::parse(text, &[]);
        assert_eq!(
            problems,
            vec![
                "D: major_min -0.1 and major_max 0.249 are not a valid range",
                "D: nominal 0 is not positive",
                "D: tolerance is on but plus and minus are both zero",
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
        edited.features[1].rows = (1301, 1500);
        assert_eq!(matching_name(&dir, "BOLT", &edited), None);
        assert_eq!(matching_name(&dir, "gone", &bolt()), None);
        assert_eq!(matching_name(&dir, "", &bolt()), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
