use std::str::Chars;

use marfa_rules::number;

// Excel takes no longer format code.
const LONGEST: usize = 255;

// Stands for the number as it is, and may have fixed characters around it.
const GENERAL: &str = "General";

// From here a workbook no longer keeps every digit of a whole number.
const DIGITS_END: f64 = 1e15;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    // With no leading zero that the number's own digits lack.
    Plain,
    Text(String),
    // With leading zeros, in a text this module does not work out.
    Unknown,
}

#[derive(Debug, Clone, Copy)]
enum Compare {
    Less,
    LessOrEqual,
    Equal,
    NotEqual,
    GreaterOrEqual,
    Greater,
}

#[derive(Debug, Default)]
struct Section {
    condition: Option<(Compare, f64)>,
    // Fixed characters, with none where a zero stands for a digit.
    shape: Vec<Option<char>>,
    // Nothing but fixed characters and zeros for a whole number.
    exact: bool,
    placeholders: bool,
    // The fewest digits it shows before the decimal point.
    least: usize,
    // As `least`, but only as far as the first gap.
    least_before_gap: Option<usize>,
    // The fixed characters before the digits begin with a zero.
    zero_before: Option<bool>,
    decimals: Option<usize>,
    hundreds: i32,
    thousands: i32,
    for_text: bool,
}

impl Section {
    fn new() -> Section {
        Section {
            exact: true,
            ..Section::default()
        }
    }

    fn fixed(&mut self, c: char) {
        self.shape.push(Some(c));
        if self.placeholders {
            self.least_before_gap.get_or_insert(self.least);
        } else if c.is_alphanumeric() {
            self.zero_before.get_or_insert(c == '0');
        }
    }

    fn placeholder(&mut self, zero: bool) {
        self.placeholders = true;
        self.exact &= zero;
        if let Some(decimals) = &mut self.decimals {
            *decimals += 1;
        } else {
            self.thousands = 0;
            // Every place after a zero shows a digit.
            if zero || self.least > 0 {
                self.least += 1;
            }
            self.shape.push(None);
        }
    }

    fn bracketed(&mut self, inside: &str) {
        const COLORS: [&str; 8] = [
            "black", "blue", "cyan", "green", "magenta", "red", "white", "yellow",
        ];
        if let Some(currency) = inside.strip_prefix('$') {
            let (symbol, locale) = currency.split_once('-').unwrap_or((currency, ""));
            symbol.chars().for_each(|c| self.fixed(c));
            // A longer code also names the numerals or the calendar.
            let code = locale.len() <= 4 && locale.bytes().all(|b| b.is_ascii_hexdigit());
            let name = locale.split('-').count() <= 3
                && locale.split('-').all(|part| {
                    (2..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphabetic())
                });
            self.exact &= code || name;
            return;
        }
        let compared = [
            ("<=", Compare::LessOrEqual),
            (">=", Compare::GreaterOrEqual),
            ("<>", Compare::NotEqual),
            ("<", Compare::Less),
            (">", Compare::Greater),
            ("=", Compare::Equal),
        ]
        .into_iter()
        .find_map(|(sign, compare)| {
            let number = inside.strip_prefix(sign)?.trim().parse().ok()?;
            Some((compare, number))
        });
        let name = inside.to_ascii_lowercase();
        let numbered = name.strip_prefix("color").map(str::trim);
        if compared.is_some() {
            self.condition = compared;
        } else if !COLORS.contains(&name.as_str())
            && !numbered.is_some_and(|at| at.parse::<u8>().is_ok())
        {
            self.exact = false;
        }
    }

    fn holds(&self, value: f64) -> Option<bool> {
        self.condition.map(|(compare, with)| match compare {
            Compare::Less => value < with,
            Compare::LessOrEqual => value <= with,
            Compare::Equal => value == with,
            Compare::NotEqual => value != with,
            Compare::GreaterOrEqual => value >= with,
            Compare::Greater => value > with,
        })
    }

    fn can_show_leading_zeros(&self) -> bool {
        self.placeholders && (self.least > 1 || self.zero_before == Some(true))
    }

    fn shows_leading_zeros(&self, value: f64) -> bool {
        let scaled = value.abs() * 100_f64.powi(self.hundreds) / 1000_f64.powi(self.thousands);
        let decimals = self.decimals.unwrap_or(0).min(LONGEST);
        let digits = format!("{scaled:.decimals$}");
        let whole = digits.split('.').next().map_or(0, str::len);
        self.can_show_leading_zeros() && (whole < self.least || self.zero_before == Some(true))
    }

    fn text(&self, whole: u64) -> String {
        let digits = format!("{whole:0>least$}", least = self.least);
        let (mut first, mut rest) = digits.split_at(digits.len() - self.least + 1);
        let mut text = String::with_capacity(self.shape.len() + first.len());
        for part in &self.shape {
            match part {
                Some(c) => text.push(*c),
                None => {
                    text.push_str(first);
                    (first, rest) = rest.split_at(rest.len().min(1));
                }
            }
        }
        text
    }
}

// A spreadsheet shows 15 significant digits, so what a formula left past them is not seen.
fn as_seen(value: f64) -> f64 {
    format!("{value:.14e}").parse().unwrap_or(value)
}

fn quoted(rest: &mut Chars<'_>, end: char) -> (String, bool) {
    let mut text = String::new();
    for c in rest {
        if c == end {
            return (text, true);
        }
        text.push(c);
    }
    (text, false)
}

fn general(after_first: &Chars<'_>) -> bool {
    after_first
        .as_str()
        .get(..GENERAL.len() - 1)
        .is_some_and(|rest| rest.eq_ignore_ascii_case(&GENERAL[1..]))
}

fn sections(code: &str) -> Vec<Section> {
    let mut all = Vec::new();
    let mut section = Section::new();
    let end = code
        .char_indices()
        .nth(LONGEST)
        .map_or(code.len(), |(at, _)| at);
    let mut rest = code[..end].chars();
    // What follows an exponent or a fraction bar shows other digits.
    let mut whole_ended = false;
    while let Some(c) = rest.next() {
        match c {
            ';' => {
                all.push(std::mem::replace(&mut section, Section::new()));
                whole_ended = false;
            }
            '"' => {
                let (text, closed) = quoted(&mut rest, '"');
                text.chars().for_each(|c| section.fixed(c));
                section.exact &= closed;
            }
            '\\' => match rest.next() {
                Some(c) => section.fixed(c),
                None => section.exact = false,
            },
            '[' => {
                let (inside, closed) = quoted(&mut rest, ']');
                section.bracketed(&inside);
                section.exact &= closed;
            }
            // The next character is a width to leave or a fill to repeat.
            '_' | '*' => {
                rest.next();
                section.exact = false;
            }
            '@' => section.for_text = true,
            _ if whole_ended => {}
            '0' | '#' | '?' => section.placeholder(c == '0'),
            '.' => {
                section.decimals.get_or_insert(0);
                section.exact = false;
            }
            ',' => {
                section.thousands += i32::from(section.placeholders);
                section.exact = false;
            }
            '%' => {
                section.hundreds += 1;
                section.exact = false;
            }
            '/' => {
                section.least = section.least_before_gap.unwrap_or(0);
                section.exact = false;
                whole_ended = true;
            }
            'E' | 'e' if rest.as_str().starts_with(['+', '-']) => {
                section.least = 0;
                section.exact = false;
                whole_ended = true;
            }
            'G' | 'g' if general(&rest) => {
                rest.nth(GENERAL.len() - 2);
                section.placeholders = true;
                section.exact = false;
            }
            c => {
                let plain = "$-+():^&'~{}<>= ".contains(c) || !c.is_ascii() && !c.is_alphanumeric();
                section.exact &= plain;
                section.fixed(c);
            }
        }
    }
    all.push(section);
    all.retain(|section| !section.for_text);
    if end < code.len() {
        for section in &mut all {
            section.exact = false;
        }
    }
    all
}

// The sections that may show a value: more than one only where the conditions leave it open.
fn applying(sections: &[Section], value: f64) -> Vec<&Section> {
    if sections.iter().any(|section| section.condition.is_some()) {
        return match sections.iter().find(|s| s.holds(value) == Some(true)) {
            Some(section) => vec![section],
            None => sections.iter().filter(|s| s.condition.is_none()).collect(),
        };
    }
    let at = match sections.len() {
        2.. if value < 0.0 => 1,
        3.. if value == 0.0 => 2,
        _ => 0,
    };
    sections.get(at).into_iter().collect()
}

pub(crate) fn can_show_leading_zeros(code: &str) -> bool {
    sections(code).iter().any(Section::can_show_leading_zeros)
}

pub(crate) fn shown(value: f64, code: &str) -> Shown {
    if !value.is_finite() || value.abs() >= DIGITS_END {
        return Shown::Plain;
    }
    let seen = if value.fract() == 0.0 {
        value
    } else {
        as_seen(value)
    };
    let sections = sections(code);
    let applying = applying(&sections, seen);
    // A format of one section puts a minus sign first by itself, and one with a section for negative numbers writes its own.
    if let [section] = applying[..]
        && section.exact
        && section.can_show_leading_zeros()
        && seen.fract() == 0.0
        && sections.iter().all(|s| s.condition.is_none())
    {
        let sign = if seen < 0.0 && sections.len() == 1 {
            "-"
        } else {
            ""
        };
        let text = format!("{sign}{}", section.text(seen.abs() as u64));
        return if text == number::text(value) {
            Shown::Plain
        } else {
            Shown::Text(text)
        };
    }
    if applying.iter().any(|s| s.shows_leading_zeros(seen)) {
        Shown::Unknown
    } else {
        Shown::Plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: f64, code: &str) -> String {
        match shown(value, code) {
            Shown::Text(text) => text,
            Shown::Plain => number::text(value),
            Shown::Unknown => "?".into(),
        }
    }

    #[test]
    fn zeros_and_fixed_characters_are_shown_as_a_spreadsheet_shows_them() {
        for (value, code, seen) in [
            (2134.0, "00000", "02134"),
            (0.0, "00000", "00000"),
            (123_456.0, "00000", "123456"),
            (-42.0, "00000", "-00042"),
            (2_133.999_999_999_999_5, "00000", "02134"),
            (
                999_999_999_999_999.0,
                "0000000000000000",
                "0999999999999999",
            ),
            (21_341_234.0, "00000-0000", "02134-1234"),
            (12_345_678_901.0, "000-00-0000", "12345-67-8901"),
            (123_456_789.0, "000-00-0000", "123-45-6789"),
            (5_550_123.0, "(000) 000-0000", "(000) 555-0123"),
            (42.0, r#""SKU-"0000"#, "SKU-0042"),
            (-42.0, r#""SKU-"0000"#, "-SKU-0042"),
            (7.0, r"\P\-000", "P-007"),
            (5.0, r#""0"0"#, "05"),
            (42.0, "[$-409]00000", "00042"),
            (42.0, "[$-en-US]00000", "00042"),
            (42.0, "[$№-419]000", "№042"),
            (42.0, "[Red]000", "042"),
            (42.0, "[Color 10]000", "042"),
            (42.0, "00000;@", "00042"),
            (-42.0, "00000;@", "-00042"),
            (42.0, "00000;-00000", "00042"),
            (-42.0, "00000;(00000)", "(00042)"),
        ] {
            assert_eq!(text(value, code), seen, "{value} as {code}");
        }
    }

    #[test]
    fn leading_zeros_in_any_other_format_are_not_worked_out() {
        for (value, code) in [
            (12.5, "00000"),
            (42.0, "0,000"),
            (5.5, "00.00"),
            (0.05, "00%"),
            (612_345_678.0, "0#########"),
            (612_345_678.0, r"\0#########"),
            (7_911_123_456.0, r#""0"General"#),
            (2134.0, r"\0\0General;@"),
            (42.0, "00000_)"),
            (42.0, "* 00000"),
            (42.0, "K0000"),
            (42.0, "[$-D00041E]00000"),
            (42.0, "[$-th-TH-u-nu-thai]00000"),
            (42.0, "[DBNum1]00000"),
            (2134.0, "[<=99999]00000;00000-0000"),
            (21_341_234.0, "[<=99999]00000;00000-0000"),
            (42.0, r#"00000"kg"#),
            (42.0, "00000,"),
            (5.5, "000 ?/?"),
            (42.0, &format!("00000{}", r"\-".repeat(LONGEST))),
        ] {
            assert_eq!(shown(value, code), Shown::Unknown, "{value} as {code}");
            assert!(can_show_leading_zeros(code), "{code}");
        }
    }

    #[test]
    fn a_format_that_shows_no_leading_zeros_leaves_the_number() {
        for code in [
            "General",
            r#"General" kg""#,
            r#""2026-"GENERAL"#,
            "0",
            "0.00",
            "#,##0",
            "#,##0.00",
            "0%",
            "0.00%",
            "0.00E+00",
            "##0.0E+0",
            "# ?/?",
            "0 ?/?",
            "0 ??/100",
            "@",
            "",
            r#"0" kg""#,
            r#""2026-"0"#,
            r##"$#,##0.00;[Red]-$#,##0.00;"0""##,
            r##"_(* #,##0_);_(* (#,##0);_(* "-"_);_(@_)"##,
            r"[<=9999999]###\-####;\(###\)\ ###\-####",
        ] {
            assert!(!can_show_leading_zeros(code), "{code}");
            for value in [0.0, 0.5, 5.0, 2134.0, -2134.5] {
                assert_eq!(shown(value, code), Shown::Plain, "{value} as {code}");
            }
        }
        for (value, code) in [
            (94110.0, "00000"),
            (94110.0, "[<=99999]00000;00000-0000"),
            (123_456.5, "00000"),
            (12.5, "00.00"),
            (42_000.0, "0,000"),
            (0.0, "00000;-00000;"),
            (1e15, "00000000000000000"),
            (f64::NAN, "00000"),
        ] {
            assert_eq!(shown(value, code), Shown::Plain, "{value} as {code}");
        }
    }
}
