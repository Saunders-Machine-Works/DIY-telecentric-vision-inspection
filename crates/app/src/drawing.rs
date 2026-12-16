//! Tolerances read off a part drawing: the text of a CAD-exported PDF is searched for dimension
//! callouts the app can use, and the operator picks which one fills which feature. Nothing is
//! applied without that pick: a drawing has many dimensions (lengths, chamfers, radii) and
//! only the operator knows which one a scan window measures. Everything runs on this PC.
//!
//! Recognised callouts (inches; a drawing's Ø, ± and minus come out of PDFs in several
//! spellings, all accepted: Ø ⌀ ø %%c, ± +/- %%p, - − –):
//! - toleranced dimensions: `Ø.2500 ±.0005`, `.2500 +.0000 -.0005`, `.250 +0/-.002`, and limit
//!   dimensions in either order, `.2505/.2495` or `.2495-.2505`, with or without a count such
//!   as `2X`. CAD exports often write a stacked tolerance or stacked limits as separate lines
//!   (`.2500` / `+.0000` / `-.0005`); those are joined back together;
//! - unified threads: `1/4-20 UNC-2A`, `#10-24 UNC-2A`, `.250-20 UNC-2A`, matched to the app's
//!   class 2A catalogue (#10 to 1/2 in). Other sizes, internal, UNJ and metric threads are
//!   listed as not supported, so the operator knows they were seen.
//!
//! Text in square brackets is skipped: on dual-dimensioned drawings it is the millimetre value.

use crate::recipe::{catalog, Feature, LimitsIn};

/// Largest diameter the camera can see across its field (74 mm), inches. A bigger "diameter" is
/// a length or a millimetre value.
pub const FIELD_IN: f64 = 2.9;

#[derive(Debug, Clone, PartialEq)]
pub enum Callout {
    /// A toleranced dimension, inches; `diameter` if it carried a diameter symbol.
    Dimension {
        nominal_in: f64,
        plus_in: f64,
        minus_in: f64,
        diameter: bool,
    },
    /// A unified thread in the app's catalogue (`size` is its catalogue name, e.g. "1/4-20");
    /// `class` as written ("2A", "3A", ...; empty if none).
    Thread { size: String, class: String },
    /// A thread the app has no limits for (metric, internal, UNJ, or outside #10 to 1/2 in).
    UnsupportedThread,
}

impl Callout {
    /// What the operator is told it is.
    pub fn kind(&self) -> &'static str {
        match self {
            Callout::Dimension { diameter: true, .. } => "diameter",
            Callout::Dimension { .. } => "no Ø: length or radius?",
            Callout::Thread { .. } => "thread",
            Callout::UnsupportedThread => "thread, not supported",
        }
    }

    /// Listing order: diameters and threads first, then other dimensions, then what cannot be
    /// used.
    fn rank(&self) -> u8 {
        match self {
            Callout::Dimension { diameter: true, .. } | Callout::Thread { .. } => 0,
            Callout::Dimension { .. } => 1,
            Callout::UnsupportedThread => 2,
        }
    }
}

/// A callout and the text it was read from (cleaned up), to show the operator.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub text: String,
    pub callout: Callout,
}

/// Read the text of the PDF at `path`. The PDF reader panics on some unusual fonts; that is
/// caught and reported like any other unreadable file, so a bad drawing cannot stop the app.
pub fn pdf_text(path: &std::path::Path) -> Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    match std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes)) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(e)) => Err(format!(
            "could not read the text of {}: {e}",
            path.display()
        )),
        Err(_) => Err(format!(
            "could not read the text of {}: the PDF uses a form the reader does not handle",
            path.display()
        )),
    }
}

/// Put callout `c` into feature `f`: a dimension becomes a diameter's tolerance (switched on), a
/// thread its size with the catalogue's class 2A limits. Returns a note for the operator saying
/// what it replaced, or why it cannot be used (the wrong type of feature, a thread the app has
/// no limits for, no tolerance band, or bigger than the camera can see); a refused callout
/// leaves `f` unchanged.
pub fn apply(c: &Callout, f: &mut Feature) -> Result<String, String> {
    match c {
        Callout::Dimension {
            nominal_in,
            plus_in,
            minus_in,
            diameter,
        } => {
            if f.thread_mode {
                return Err(format!(
                    "{} is a thread feature: pick a thread callout",
                    f.name
                ));
            }
            if *nominal_in <= 0.0 || plus_in + minus_in <= 0.0 {
                return Err("this callout has no tolerance band: pick another".into());
            }
            if *nominal_in > FIELD_IN {
                return Err(format!(
                    "{nominal_in:.4} in is wider than the camera's {FIELD_IN} in field: a length, or a millimetre value?"
                ));
            }
            let was = if f.apply_tolerance {
                format!(
                    "{:.4} +{:.4}/-{:.4}",
                    f.nominal_in, f.plus_in, f.minus_in
                )
            } else {
                "no tolerance".to_string()
            };
            (f.nominal_in, f.plus_in, f.minus_in) = (*nominal_in, *plus_in, *minus_in);
            f.apply_tolerance = true;
            let check = if *diameter {
                ""
            } else {
                "; the drawing has no Ø on it, check it is a diameter"
            };
            Ok(format!(
                "{}: tolerance set from the drawing (was {was}){check}",
                f.name
            ))
        }
        Callout::Thread { size, class } => {
            if !f.thread_mode {
                return Err(format!(
                    "{} is a diameter feature: pick a dimension",
                    f.name
                ));
            }
            let entry = catalog()
                .iter()
                .find(|t| t.name == *size)
                .ok_or_else(|| format!("{size} is not in the thread catalogue"))?;
            let was = std::mem::replace(&mut f.thread_size, size.clone());
            f.limits_in = LimitsIn::of(entry);
            Ok(match class.as_str() {
                "2A" => format!("{}: {size} class 2A limits set (was {was})", f.name),
                "" => format!(
                    "{}: {size} set (was {was}); no class on the drawing, class 2A limits used",
                    f.name
                ),
                other => format!(
                    "{}: {size} set with class 2A limits (was {was}), but the drawing says {other}: edit the limits",
                    f.name
                ),
            })
        }
        Callout::UnsupportedThread => Err(
            "the app has no limits for this thread (metric, internal, UNJ or outside #10 to 1/2 in)"
                .into(),
        ),
    }
}

/// Drawing notes that say how a dimension is given, not which feature it is.
const NOT_NAMES: [&str; 9] = [
    "REF", "TYP", "THRU", "BASIC", "MAX", "MIN", "NOM", "APPROX", "BSC",
];

/// A feature name for `found` that none of `taken` uses (ignoring case): the word of its note
/// if it is one word that names something (`(TARGET)` gives TARGET; `(REF)`, `(TYP)` and the
/// like do not), else T and the thread size (`T1-2-13`) or D and the dimension's size
/// (`D0.4995`, with or without a Ø on the drawing); `_2`, `_3`, ... added if taken.
pub fn feature_name(found: &Found, taken: &[&str]) -> String {
    let note = found
        .text
        .rsplit_once('(')
        .and_then(|(_, n)| n.strip_suffix(')'))
        .map(|n| {
            n.chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect::<String>()
        })
        // one word only: a longer note ("FOR 18mm WRENCH") says what it is for, not its name
        .filter(|n| {
            n.chars().any(|c| c.is_ascii_alphabetic())
                && n.len() <= 32
                && !n.contains('_')
                && !NOT_NAMES.iter().any(|w| w.eq_ignore_ascii_case(n))
                && crate::recipe::valid_name(n)
        });
    let size = |v: f64| {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let base = note.unwrap_or_else(|| match &found.callout {
        Callout::Thread { size, .. } => format!("T{}", size.replace('/', "-").replace('#', "")),
        // the camera measures diameters: one without a Ø is still most likely one
        Callout::Dimension { nominal_in, .. } => format!("D{}", size(*nominal_in)),
        Callout::UnsupportedThread => "THREAD".into(),
    });
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(&base) {
        return base;
    }
    (2..)
        .map(|k| format!("{base}_{k}"))
        .find(|n| free(n))
        .expect("an unused name exists")
}

/// Every usable callout in `text`, each listed once: diameters and threads first, then other
/// dimensions, then unsupported threads, each group in reading order.
pub fn callouts(text: &str) -> Vec<Found> {
    let lines: Vec<String> = text
        .lines()
        .map(normalise)
        .filter(|l| !l.is_empty())
        .collect();
    let mut out: Vec<Found> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (found, used) = read_at(&lines, i);
        for f in found {
            // every unsupported thread is the same callout; tell them apart by their text
            let seen = |g: &Found| {
                g.callout == f.callout
                    && (f.callout != Callout::UnsupportedThread || g.text == f.text)
            };
            if !out.iter().any(seen) {
                out.push(f);
            }
        }
        i += used;
    }
    out.sort_by_key(|f| f.callout.rank());
    out
}

/// The callouts starting at line `i`, and how many lines they used. A line that is only a
/// number (perhaps with a count such as `2X`), or one followed by a line starting with a
/// tolerance sign, is tried with the next one or two lines joined on (a stacked tolerance); a
/// number alone is then tried with the number starting the next line as the other limit
/// (stacked limits, the next line perhaps ending in a note such as `(TARGET)`).
fn read_at(lines: &[String], i: usize) -> (Vec<Found>, usize) {
    let line = &lines[i];
    let (mut found, rest) = threads(line);
    found.extend(dimensions(&rest));
    if !found.is_empty() {
        return (found, 1);
    }
    let head = stacked_head(line);
    let sign_next = lines
        .get(i + 1)
        .is_some_and(|l| l.starts_with(['+', '-', '±']));
    if head.is_some() || sign_next {
        for n in [2, 3] {
            if let Some(group) = lines.get(i..i + n) {
                let text = group.join(" ");
                let joined = dimensions(&text);
                // the dimension must start on this line, not be one wholly on a later line
                let here = |f: &Found| text.find(&f.text).is_some_and(|at| at < line.len());
                if joined.len() == 1 && here(&joined[0]) {
                    return (joined, n);
                }
            }
        }
    }
    let Some(head) = head else {
        return (Vec::new(), 1);
    };
    // two numbers one above the other are stacked limits only if they look like a pair: written
    // to the same places and within a tight band (two separate dimensions rarely are)
    let Some(next) = lines.get(i + 1) else {
        return (Vec::new(), 1);
    };
    // the second line may go on only with a note in brackets or a plain number (a depth): any
    // other words (a thread, R, DEEP) mean the two numbers are not one dimension's limits
    let (other, after) = next
        .trim_start_matches('Ø')
        .split_once(' ')
        .unwrap_or((next.trim_start_matches('Ø'), ""));
    let note = after.starts_with('(') && after.ends_with(')');
    let depth = decimal(after).is_some_and(|(_, rest)| rest.is_empty());
    if !decimal(other).is_some_and(|(_, rest)| rest.is_empty())
        || !(after.is_empty() || note || depth)
    {
        return (Vec::new(), 1);
    }
    let places = |l: &str| l.rsplit_once('.').map(|(_, d)| d.len());
    let limits = dimensions(&format!("{head}/{other}"));
    match limits.as_slice() {
        [Found {
            callout:
                Callout::Dimension {
                    nominal_in,
                    plus_in,
                    ..
                },
            ..
        }] if 2.0 * plus_in <= (0.02 * nominal_in).min(0.020) && places(head) == places(other) => {
            // the note is kept so the operator can tell (TARGET) from (SCRAP); a depth is not
            // shown, as it would read like a tolerance
            let text = if note {
                format!("{line}/{other} {after}")
            } else {
                format!("{line}/{other}")
            };
            let callout = limits[0].callout.clone();
            (vec![Found { text, callout }], 2)
        }
        _ => (Vec::new(), 1),
    }
}

/// The number of a line that is only a decimal number, with or without a diameter symbol and a
/// count such as `2X` in front (the count dropped, the symbol kept).
fn stacked_head(line: &str) -> Option<&str> {
    let is_count = |w: &str| {
        w.strip_suffix(['X', 'x'])
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let body = match line.split_once(' ') {
        Some((count, b)) if is_count(count) => b,
        _ => line,
    };
    let number = body.strip_prefix('Ø').unwrap_or(body).trim();
    decimal(number)
        .is_some_and(|(_, rest)| rest.is_empty())
        .then_some(body)
}

/// One spelling for the diameter, plus-minus and minus symbols, no bracketed (millimetre)
/// text, single spaces.
fn normalise(line: &str) -> String {
    let mut s = String::with_capacity(line.len());
    let mut depth = 0u32;
    for c in line.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    for (from, to) in [
        ("%%c", "Ø"),
        ("%%C", "Ø"),
        ("⌀", "Ø"),
        ("ø", "Ø"),
        ("%%p", "±"),
        ("%%P", "±"),
        ("+/-", "±"),
        ("+-", "±"),
        ("−", "-"),
        ("–", "-"),
    ] {
        s = s.replace(from, to);
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A decimal number at the start of `s` (".2500", "0.25", "12"), and the rest of `s`.
fn number(s: &str) -> Option<(f64, &str)> {
    let end = s
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || c == '.'))
        .map_or(s.len(), |(i, _)| i);
    let digits = &s[..end];
    if !digits.chars().any(|c| c.is_ascii_digit()) || digits.matches('.').count() > 1 {
        return None;
    }
    digits.parse().ok().map(|v| (v, &s[end..]))
}

/// A number with a decimal point (".250", "0.25"): dimensions on inch drawings always have one,
/// which keeps counts, sheet numbers and fractions out.
fn decimal(s: &str) -> Option<(f64, &str)> {
    let (v, rest) = number(s)?;
    s[..s.len() - rest.len()].contains('.').then_some((v, rest))
}

/// A tolerance value: a decimal, or a bare zero (`+0`).
fn tol_value(s: &str) -> Option<(f64, &str)> {
    decimal(s).or_else(|| number(s).filter(|(v, _)| *v == 0.0))
}

/// `±.0005`, `+.0000 -.0005` or `+0/-.002` at the start of `s`: (plus, minus) magnitudes.
fn tolerance(s: &str) -> Option<(f64, f64, &str)> {
    let s = s.trim_start();
    if let Some(r) = s.strip_prefix('±') {
        let (t, rest) = decimal(r.trim_start())?;
        return Some((t, t, rest));
    }
    let r = s.strip_prefix('+')?;
    let (plus, rest) = tol_value(r.trim_start())?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('/').unwrap_or(rest).trim_start();
    let (minus, rest) = tol_value(rest.strip_prefix('-')?.trim_start())?;
    Some((plus, minus, rest))
}

/// Two limits `a` and `b` (either order) as (mid, half band), if they are close enough to be
/// the limits of one dimension (the band at most 5 % of the size) and not equal.
fn limit_pair(a: f64, b: f64) -> Option<(f64, f64)> {
    let (lo, hi) = (a.min(b), a.max(b));
    (hi > lo && hi - lo <= 0.05 * hi).then_some((0.5 * (hi + lo), 0.5 * (hi - lo)))
}

fn dimensions(line: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        let (diameter, body) = match rest.strip_prefix('Ø') {
            Some(b) => (true, b.trim_start()),
            None => (false, rest),
        };
        // a number must start a word (not the "50" of ".2500" or of "1.50")
        let starts_word = line[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_digit() || c == '.'));
        let parsed = starts_word
            .then(|| decimal(body))
            .flatten()
            .and_then(|(nominal, after)| {
                if let Some((plus, minus, end)) = tolerance(after) {
                    return Some((nominal, plus, minus, end));
                }
                // a limit dimension: high/low, low/high, or low-high (ASME order)
                let r = after
                    .strip_prefix('/')
                    .or_else(|| after.strip_prefix('-'))?;
                let (other, end) = decimal(r)?;
                let (mid, half) = limit_pair(nominal, other)?;
                Some((mid, half, half, end))
            });
        match parsed {
            Some((nominal_in, plus_in, minus_in, end)) => {
                let text = line[i..line.len() - end.len()].trim().to_string();
                out.push(Found {
                    text,
                    callout: Callout::Dimension {
                        nominal_in,
                        plus_in,
                        minus_in,
                        diameter,
                    },
                });
                i = line.len() - end.len();
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

/// Inches of a thread size as written: "#10", "1/4", ".250" or "0.25".
fn size_inches(s: &str) -> Option<f64> {
    if let Some(n) = s.strip_prefix('#') {
        let n: u32 = n.parse().ok()?;
        return Some(0.060 + 0.013 * f64::from(n));
    }
    if let Some((a, b)) = s.split_once('/') {
        let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
        return (b > 0.0).then(|| a / b);
    }
    s.parse().ok()
}

/// The catalogue name of the unified thread `size_in`-`tpi`, if the catalogue has it.
fn catalogue_size(size_in: f64, tpi: f64) -> Option<String> {
    catalog().iter().find_map(|t| {
        let (size, _) = t.name.split_once('-')?;
        let same = (size_inches(size)? - size_in).abs() < 0.002 && (t.tpi() - tpi).abs() < 0.05;
        same.then(|| t.name.clone())
    })
}

/// The threads on `line`, and the line with their words taken out (for its dimensions).
fn threads(line: &str) -> (Vec<Found>, String) {
    let mut out = Vec::new();
    let words: Vec<&str> = line.split(' ').collect();
    let mut used = vec![false; words.len()];
    for (k, w) in words.iter().enumerate() {
        if used[k] {
            continue;
        }
        let upper = w.to_ascii_uppercase();
        // metric: M6x1.0, M6X1-6g, M10 X 1.5
        let metric = upper.len() > 1
            && upper.starts_with('M')
            && upper[1..].starts_with(|c: char| c.is_ascii_digit())
            && (upper.contains('X') || words.get(k + 1).is_some_and(|n| n.starts_with('X')));
        if metric {
            used[k] = true;
            out.push(Found {
                text: w.to_string(),
                callout: Callout::UnsupportedThread,
            });
            continue;
        }
        // unified: SIZE-TPI then a UN series word, glued or not ("1/4-20UNC-2A", "1/4-20 UNC-2A")
        let Some((size, rest)) = w.split_once('-') else {
            continue;
        };
        let tpi_end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (tpi, tail) = rest.split_at(tpi_end);
        let series = if tail.is_empty() {
            words.get(k + 1).copied().unwrap_or("")
        } else {
            tail
        };
        let series_up = series.to_ascii_uppercase();
        let (Some(size_in), Ok(tpi), true) = (
            size_inches(size),
            tpi.parse::<f64>(),
            series_up.starts_with("UN"),
        ) else {
            continue;
        };
        used[k] = true;
        if tail.is_empty() {
            used[k + 1] = true;
        }
        let class = series_up
            .split_once('-')
            .map_or("", |(_, c)| c)
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_string();
        let text = if tail.is_empty() {
            format!("{w} {series}")
        } else {
            w.to_string()
        };
        // internal threads (class B) and UNJ need other limits than the app's external 2A ones
        let callout = match catalogue_size(size_in, tpi) {
            Some(size) if !class.ends_with('B') && !series_up.starts_with("UNJ") => {
                Callout::Thread { size, class }
            }
            _ => Callout::UnsupportedThread,
        };
        out.push(Found { text, callout });
    }
    let rest = words
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(w, _)| *w)
        .collect::<Vec<_>>()
        .join(" ");
    (out, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dim(nominal_in: f64, plus_in: f64, minus_in: f64, diameter: bool) -> Callout {
        Callout::Dimension {
            nominal_in,
            plus_in,
            minus_in,
            diameter,
        }
    }

    fn only(text: &str) -> Callout {
        let found = callouts(text);
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        found[0].callout.clone()
    }

    fn close(a: &Callout, b: &Callout) -> bool {
        match (a, b) {
            (
                Callout::Dimension {
                    nominal_in: n1,
                    plus_in: p1,
                    minus_in: m1,
                    diameter: d1,
                },
                Callout::Dimension {
                    nominal_in: n2,
                    plus_in: p2,
                    minus_in: m2,
                    diameter: d2,
                },
            ) => {
                (n1 - n2).abs() < 1e-9
                    && (p1 - p2).abs() < 1e-9
                    && (m1 - m2).abs() < 1e-9
                    && d1 == d2
            }
            _ => a == b,
        }
    }

    fn assert_dim(text: &str, want: Callout) {
        let got = only(text);
        assert!(close(&got, &want), "{text}: {got:?}");
    }

    #[test]
    fn diameters_with_every_symbol_spelling() {
        for text in [
            "Ø.2500 ±.0005",
            "⌀ .2500±.0005",
            "ø0.2500 +/- 0.0005",
            "%%c.2500%%p.0005",
            "2X Ø.2500 ±.0005 THRU",
        ] {
            assert_dim(text, dim(0.25, 0.0005, 0.0005, true));
        }
    }

    #[test]
    fn unequal_tolerances_with_any_minus_sign_and_bare_zero() {
        assert_dim("Ø.2500 +.0000 -.0005", dim(0.25, 0.0, 0.0005, true));
        assert_dim(".250 +.000/-.002", dim(0.25, 0.0, 0.002, false));
        assert_dim("Ø.2500 +0 −.0005", dim(0.25, 0.0, 0.0005, true));
        assert_dim("Ø.2500 +.0000 –.0005", dim(0.25, 0.0, 0.0005, true));
    }

    #[test]
    fn limit_dimensions_in_either_order() {
        for text in ["Ø.2505/.2495", "Ø.2495/.2505", "Ø.2495-.2505"] {
            assert_dim(text, dim(0.25, 0.0005, 0.0005, true));
        }
        // two numbers too far apart are not the limits of one dimension
        assert_eq!(callouts(".250/.500"), vec![]);
    }

    #[test]
    fn stacked_tolerances_and_limits_on_separate_lines_are_joined() {
        assert_dim("Ø.2500\n+.0000\n-.0005", dim(0.25, 0.0, 0.0005, true));
        assert_dim("Ø.2500\n±.0005", dim(0.25, 0.0005, 0.0005, true));
        assert_dim("Ø.2505\n.2495", dim(0.25, 0.0005, 0.0005, true));
        // two separate plain dimensions stacked are not limits: too far apart, or other places
        // (the band may be up to 2 % of the size and .020 in)
        assert_dim("1.000\n0.990", dim(0.995, 0.005, 0.005, false));
        assert_eq!(callouts("1.000\n0.979"), vec![]);
        assert_eq!(callouts("1.250\n1.200"), vec![]);
        assert_eq!(callouts(".2505\n.250"), vec![]);
        // with a count in front, and the second limit followed by a note or a depth
        assert_dim("2X Ø.2505\n.2495", dim(0.25, 0.0005, 0.0005, true));
        assert_eq!(callouts(".2505\n.2495 (GO)")[0].text, ".2505/.2495 (GO)");
        assert_eq!(callouts("Ø.2505\n.2495 .500")[0].text, "Ø.2505/.2495");
        // other words after the second number: not a pair, and a thread there is still listed
        assert_eq!(callouts(".062\n.061 R"), vec![]);
        assert_eq!(callouts(".750\n.740 DEEP"), vec![]);
        let found = callouts("0.5000\n0.4990 1/4-20 UNC-2A");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].text, "1/4-20 UNC-2A");
        // a word ending in a multi-byte symbol before a number is not a count (this panicked)
        assert_eq!(callouts("Ø .5000\n.4990").len(), 1);
        for line in ["45° X .030", "± .005", "Ø THRU"] {
            assert_eq!(callouts(line), vec![], "{line}");
        }
        // a joined group must start its dimension on the first line: a number that pairs with
        // nothing does not swallow a dimension two lines down
        let texts: Vec<String> = callouts("0.5000\n0.4990 (TARGET)\nØ.2505/.2495")
            .into_iter()
            .map(|f| f.text)
            .collect();
        assert_eq!(texts, vec!["Ø.2505/.2495", "0.5000/0.4990 (TARGET)"]);
        // a text line followed by a "- NOTE" line joins nothing
        assert_eq!(callouts("ADJUST TOOL T41\n- FOR SMALLER OD"), vec![]);
        // an untoleranced number followed by unrelated text joins nothing
        assert_eq!(callouts("1.500\nNOTES:\n1. BREAK EDGES"), vec![]);
    }

    /// The text pdf-extract gave for the callouts of a real CAD drawing (Fusion export, inch):
    /// stacked limits with a note or a depth after the second limit, a count in front, a plus
    /// tolerance on the nominal's line with the minus below it, and two metric threads.
    #[test]
    fn a_real_drawing_s_callouts_are_all_listed() {
        let text = "1/2-13 UNC\n(W/ HIGBEE START)\n M16x1.5\n\nM10x1.25   0.49 (MIN)\n\n\
                    0.5000\n0.4990 (TARGET)\n 2X 0.7087\n0.6998\n(FOR 18mm WRENCH)ADJUST TOOL T42 H11\n\
                    - FOR SMALLER THREAD\n+ FOR BIGGER THREAD\n\n0.5001\n0.4980 (SCRAP)\n\
                    45.00°\n 0.358+0.000\n-0.005\n\n3X 0.7087\n0.6998\n\n\
                    Ø0.5010\n0.5005   0.0005\n(SLIP FIT FOR 1/2in DOWEL)\n";
        let found = callouts(text);
        let texts: Vec<&str> = found.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "1/2-13 UNC",
                "Ø0.5010/0.5005",
                "0.5000/0.4990 (TARGET)",
                "2X 0.7087/0.6998",
                "0.5001/0.4980 (SCRAP)",
                "0.358+0.000 -0.005",
                "M16x1.5",
                "M10x1.25",
            ]
        );
        assert!(close(
            &found[1].callout,
            &dim(0.50075, 0.00025, 0.00025, true)
        ));
        assert!(close(
            &found[2].callout,
            &dim(0.4995, 0.0005, 0.0005, false)
        ));
        assert!(close(
            &found[3].callout,
            &dim(0.70425, 0.00445, 0.00445, false)
        ));
        assert!(close(
            &found[4].callout,
            &dim(0.49905, 0.00105, 0.00105, false)
        ));
        assert!(close(&found[5].callout, &dim(0.358, 0.0, 0.005, false)));
    }

    #[test]
    fn bracketed_millimetre_values_are_skipped() {
        let found = callouts("Ø.2500 ±.0005 [6.35 ±0.01]");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(close(&found[0].callout, &dim(0.25, 0.0005, 0.0005, true)));
        assert_eq!(found[0].text, "Ø.2500 ±.0005");
    }

    #[test]
    fn untoleranced_numbers_fractions_and_counts_are_not_callouts() {
        assert_eq!(
            callouts("SCALE 2:1 SHEET 1 OF 2 REV B 1/4 1.500 .03 X 45°"),
            vec![]
        );
        // three-place default tolerance blocks are not dimensions of the part
        assert_eq!(callouts("UNLESS OTHERWISE SPECIFIED .XXX ±.005"), vec![]);
    }

    #[test]
    fn diameters_and_threads_are_listed_first_and_repeats_once() {
        let found =
            callouts(".750 ±.010\nØ.2500 ±.0005  Ø.1900 +.000 -.002\nØ.2500 ±.0005\nM6x1.0");
        let texts: Vec<&str> = found.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Ø.2500 ±.0005",
                "Ø.1900 +.000 -.002",
                ".750 ±.010",
                "M6x1.0"
            ]
        );
        assert_eq!(found[2].callout.kind(), "no Ø: length or radius?");
    }

    #[test]
    fn unified_threads_match_the_catalogue() {
        let t = |size: &str, class: &str| Callout::Thread {
            size: size.into(),
            class: class.into(),
        };
        assert_eq!(only("1/4-20 UNC-2A"), t("1/4-20", "2A"));
        assert_eq!(only("#10-24UNC-2A"), t("#10-24", "2A"));
        assert_eq!(only(".250-28 UNF-3A."), t("1/4-28", "3A"));
        assert_eq!(only("1/2-13 UNC"), t("1/2-13", ""));
        let found = callouts("1/4-20 UNC-2A X .50 DEEP");
        assert_eq!(found[0].text, "1/4-20 UNC-2A");
    }

    #[test]
    fn a_thread_and_a_diameter_on_one_line_are_both_found() {
        let found = callouts("1/4-20 UNC-2A Ø.3125 ±.0005");
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].text, "1/4-20 UNC-2A");
        assert!(close(&found[1].callout, &dim(0.3125, 0.0005, 0.0005, true)));
    }

    #[test]
    fn threads_the_app_cannot_judge_are_listed_as_unsupported() {
        for text in [
            "M6x1.0-6g",
            "M10 X 1.5",
            "1/4-20 UNC-2B",
            "3/4-10 UNC-2A",
            "1/4-28 UNJF-3A",
        ] {
            assert_eq!(only(text), Callout::UnsupportedThread, "{text}");
        }
    }

    #[test]
    fn a_dimension_fills_a_diameters_tolerance_and_says_what_it_replaced() {
        let mut f = Feature {
            name: "SHANK".into(),
            ..Feature::default()
        };
        let note = apply(&dim(0.19, 0.0, 0.002, true), &mut f).unwrap();
        assert_eq!(
            note,
            "SHANK: tolerance set from the drawing (was no tolerance)"
        );
        assert_eq!((f.nominal_in, f.plus_in, f.minus_in), (0.19, 0.0, 0.002));
        assert!(f.apply_tolerance);
        let note = apply(&dim(0.5, 0.01, 0.01, false), &mut f).unwrap();
        assert_eq!(
            note,
            "SHANK: tolerance set from the drawing (was 0.1900 +0.0000/-0.0020); the drawing has no Ø on it, check it is a diameter"
        );
    }

    #[test]
    fn a_dimension_without_a_band_or_too_big_to_see_is_refused_unchanged() {
        let mut f = Feature::default();
        let before = f.clone();
        assert!(apply(&dim(0.25, 0.0, 0.0, true), &mut f)
            .unwrap_err()
            .contains("no tolerance band"));
        assert!(apply(&dim(0.0, 0.001, 0.001, true), &mut f).is_err());
        assert!(apply(&dim(6.35, 0.01, 0.01, true), &mut f)
            .unwrap_err()
            .contains("millimetre"));
        assert_eq!(f, before);
    }

    #[test]
    fn a_thread_fills_a_thread_features_size_and_limits() {
        let mut f = Feature {
            name: "THREAD".into(),
            thread_mode: true,
            ..Feature::default()
        };
        let three_a = Callout::Thread {
            size: "1/4-20".into(),
            class: "3A".into(),
        };
        let note = apply(&three_a, &mut f).unwrap();
        assert_eq!(
            note,
            "THREAD: 1/4-20 set with class 2A limits (was 1/2-13), but the drawing says 3A: edit the limits"
        );
        assert_eq!(f.thread_size, "1/4-20");
        let want = catalog().iter().find(|t| t.name == "1/4-20").unwrap();
        assert_eq!(f.limits_in, LimitsIn::of(want));
    }

    #[test]
    fn a_callout_for_the_other_type_of_feature_is_refused_unchanged() {
        let mut dia = Feature::default();
        let before = dia.clone();
        let t = Callout::Thread {
            size: "1/4-20".into(),
            class: "2A".into(),
        };
        assert!(apply(&t, &mut dia)
            .unwrap_err()
            .contains("diameter feature"));
        assert!(apply(&Callout::UnsupportedThread, &mut dia).is_err());
        assert_eq!(dia, before);
        let mut thread = Feature {
            thread_mode: true,
            ..Feature::default()
        };
        assert!(apply(&dim(0.25, 0.001, 0.001, true), &mut thread)
            .unwrap_err()
            .contains("thread feature"));
    }

    /// A one-page PDF showing `lines` in Helvetica with WinAnsi encoding, the way CAD exports
    /// write text (Ø is 0xD8 and ± is 0xB1 in that encoding).
    fn tiny_pdf(lines: &[&[u8]]) -> Vec<u8> {
        let mut content = b"BT /F1 12 Tf 72 700 Td 14 TL".to_vec();
        for l in lines {
            content.extend_from_slice(b" (");
            content.extend_from_slice(l);
            content.extend_from_slice(b") Tj T*");
        }
        content.extend_from_slice(b" ET");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                &content,
                b"\nendstream",
            ]
            .concat(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(o);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for o in offsets {
            pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    fn temp_pdf(tag: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("tv_drawing_{tag}_{}.pdf", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn callouts_come_out_of_a_real_pdf_with_their_symbols() {
        let path = temp_pdf(
            "ok",
            &tiny_pdf(&[b"\xD8.2500 \xB1.0005", b"1/4-20 UNC-2A", b"SCALE 2:1"]),
        );
        let text = pdf_text(&path);
        std::fs::remove_file(&path).unwrap();
        let found = callouts(&text.unwrap());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            close(&found[0].callout, &dim(0.25, 0.0005, 0.0005, true)),
            "{found:?}"
        );
        assert_eq!(
            found[1].callout,
            Callout::Thread {
                size: "1/4-20".into(),
                class: "2A".into()
            }
        );
    }

    #[test]
    fn a_missing_or_broken_pdf_is_an_error_not_a_crash() {
        assert!(pdf_text(std::path::Path::new("no such drawing.pdf"))
            .unwrap_err()
            .starts_with("could not read"));
        let path = temp_pdf("broken", b"%PDF-1.4\nthis is not a pdf\n%%EOF\n");
        let r = pdf_text(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(r.unwrap_err().starts_with("could not read the text of"));
    }

    #[test]
    fn ticked_callouts_get_names_from_their_note_or_size_never_a_taken_one() {
        let found = callouts(
            "1/2-13 UNC\n#10-24 UNC-2A\n0.5000\n0.4990 (TARGET)\nØ.2505/.2495\n\
             0.358+0.000 -0.005\n0.5001\n0.4980 (FOR 18mm WRENCH)",
        );
        let names: Vec<String> = found.iter().map(|f| feature_name(f, &[])).collect();
        assert_eq!(
            names,
            vec!["T1-2-13", "T10-24", "D0.25", "TARGET", "D0.358", "D0.499"]
        );
        assert!(names.iter().all(|n| crate::recipe::valid_name(n)));
        // taken names (any case) get the next free suffix
        assert_eq!(feature_name(&found[3], &["target", "TARGET_2"]), "TARGET_3");
        // notes that say how it is dimensioned, or that no file system takes, are not names
        for (text, want) in [
            ("0.358+0.000 -0.005 (REF)", "D0.358"),
            ("Ø.2505/.2495 (thru)", "D0.25"),
            ("Ø.2505/.2495 (CON)", "D0.25"),
        ] {
            let found = Found {
                text: text.into(),
                ..callouts(text)[0].clone()
            };
            assert_eq!(feature_name(&found, &[]), want, "{text}");
        }
    }
}
