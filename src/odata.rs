//! OData text in a request URL (`docs/SPEC.md` section 4.7).

use crate::error::{Result, SpoError};
use crate::path::encode;

/// A string value in an OData expression. It holds the plain value; the
/// quotes, the doubled apostrophes and the percent-encoding are added once,
/// when the request is built, and nowhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ODataLiteral(String);

impl ODataLiteral {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The literal as it goes into a URL: `'it''s'`, percent-encoded inside
    /// the quotes.
    pub fn encoded(&self) -> String {
        format!("'{}'", encode(&self.0.replace('\'', "''")))
    }
}

/// A filter that the user wrote. It is sent as the value of one query
/// option, so nothing in it can add another option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ODataExpr(String);

impl ODataExpr {
    /// An empty filter is refused: it would match every row.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SpoError::message(
                "the filter is empty; leave --filter out to read every row",
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A column by its name in a row, or one part of a person or lookup column
/// (`Author/Title`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ODataField(String);

impl ODataField {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let name =
            |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_');
        if text.split('/').count() > 2 || !text.split('/').all(name) {
            return Err(SpoError::message(
                "--field takes a column's name, such as Title or Author/Title; 'spo list fields' \
                 shows the names",
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The column that has to be expanded to read this part of it.
    pub fn expanded(&self) -> Option<&str> {
        self.0.split_once('/').map(|(column, _)| column)
    }
}

/// `2026-01-31T09:00:00Z`, by its form. The service refuses a day that
/// does not exist.
pub fn is_moment(text: &str) -> bool {
    const FORM: &[u8] = b"0000-00-00T00:00:00Z";
    text.len() == FORM.len()
        && text.bytes().zip(FORM).all(|(byte, form)| match form {
            b'0' => byte.is_ascii_digit(),
            _ => byte == *form,
        })
}

/// A filter that is one comparison, or one range, on one column:
/// `Modified ge datetime'2026-01-31T00:00:00Z'`, or that `and Modified lt …`.
/// It is the only kind that is read in windows of its column, and this is
/// all the reading of a filter that the tool does: every other text is
/// declined, and sent to SharePoint as it was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    pub column: String,
    pub lower: Option<Border>,
    pub upper: Option<Border>,
}

/// One end of a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Border {
    /// `ge` or `le`, and not `gt` or `lt`.
    pub inclusive: bool,
    pub value: Scalar,
    /// The value as it was typed, which is how it is sent.
    pub text: String,
}

/// A value that can be halved towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    /// A moment in whole seconds since 1970, and whether it was typed as
    /// `datetime'…'` and not only in quotes.
    Moment { seconds: i64, prefixed: bool },
    /// A number: the whole numbers at and below it, and at and above it.
    Number { floor: i64, ceil: i64 },
}

/// The moments and numbers that a border may be. SharePoint keeps dates
/// from 1900 to 8900 (Docs), and a number as a double, which holds every
/// whole number up to 2^53.
pub const FIRST_MOMENT: i64 = -2_208_988_800;
pub const LAST_MOMENT: i64 = 218_721_254_399;
pub const LARGEST_NUMBER: i64 = 1 << 53;
/// The digits that a number in a filter may have, before and after the point.
pub const MOST_DIGITS: usize = 15;

impl Scalar {
    fn parse(text: &str) -> Option<Self> {
        let quoted = |text: &str| {
            let inside = text.strip_prefix('\'')?.strip_suffix('\'')?;
            is_moment(inside).then_some(inside)?;
            let seconds = inside.parse::<jiff::Timestamp>().ok()?.as_second();
            (FIRST_MOMENT..=LAST_MOMENT)
                .contains(&seconds)
                .then_some(seconds)
        };
        if let Some(rest) = text.strip_prefix("datetime") {
            let seconds = quoted(rest)?;
            return Some(Self::Moment {
                seconds,
                prefixed: true,
            });
        }
        if text.starts_with('\'') {
            let seconds = quoted(text)?;
            return Some(Self::Moment {
                seconds,
                prefixed: false,
            });
        }
        let (negative, digits) = match text.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, text),
        };
        let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
        let numeric = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // SharePoint may compare the value as a double. Fifteen digits are
        // what every double holds exactly enough: with no more, a number
        // that is not whole stays apart from the whole numbers beside it,
        // and the floor and the ceiling taken here are those of the double
        // too. `0.99999999999999999` is 1 as a double, and is declined.
        let digits = whole.len() + digits.split_once('.').map_or(0, |(_, part)| part.len());
        if !numeric(whole) || !numeric(part) || digits > MOST_DIGITS {
            return None;
        }
        let whole: i64 = whole.parse().ok().filter(|whole| *whole < LARGEST_NUMBER)?;
        let more = i64::from(part.bytes().any(|b| b != b'0'));
        Some(if negative {
            Self::Number {
                floor: -whole - more,
                ceil: -whole,
            }
        } else {
            Self::Number {
                floor: whole,
                ceil: whole + more,
            }
        })
    }

    /// Whether both are moments, or both numbers.
    pub fn like(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Moment { .. }, Self::Moment { .. }) | (Self::Number { .. }, Self::Number { .. })
        )
    }
}

impl Range {
    /// `None` for everything but `COLUMN OP VALUE` and
    /// `COLUMN OP VALUE and COLUMN OP VALUE` with the same column, one
    /// border below and one above, where OP is `ge`, `gt`, `lt` or `le` and
    /// VALUE a moment (`datetime'2026-01-31T00:00:00Z'`, or the same without
    /// `datetime`) or a number in digits. Brackets, `eq`, a function, a
    /// second column and a value before its column are all declined.
    pub fn parse(filter: &ODataExpr) -> Option<Self> {
        let words: Vec<&str> = filter.as_str().split_ascii_whitespace().collect();
        let (first, second) = match words.as_slice() {
            [column, op, value] => ((*column, *op, *value), None),
            [column, op, value, "and", other, op2, value2] if column == other => {
                ((*column, *op, *value), Some((*op2, *value2)))
            }
            _ => return None,
        };
        let (column, op, value) = first;
        let name = !column.is_empty()
            && column.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !column.starts_with(|c: char| c.is_numeric());
        if !name {
            return None;
        }
        let mut range = Self {
            column: column.to_owned(),
            lower: None,
            upper: None,
        };
        for (op, value) in std::iter::once((op, value)).chain(second) {
            let (below, inclusive) = match op {
                "ge" => (true, true),
                "gt" => (true, false),
                "le" => (false, true),
                "lt" => (false, false),
                _ => return None,
            };
            let border = Border {
                inclusive,
                value: Scalar::parse(value)?,
                text: value.to_owned(),
            };
            let end = if below {
                &mut range.lower
            } else {
                &mut range.upper
            };
            if end.replace(border).is_some() {
                return None;
            }
        }
        match (&range.lower, &range.upper) {
            (Some(lower), Some(upper)) if !lower.value.like(&upper.value) => None,
            _ => Some(range),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_a_name_and_nothing_else() {
        for text in ["Title", "Due_x0020_Date", " Author/Title ", "OData__x00dc_"] {
            assert!(ODataField::parse(text).is_ok(), "{text:?}");
        }
        for text in ["", "*", "a b", "a,b", "a/b/c", "/a", "a/", "a&$top=1", "a'"] {
            assert!(ODataField::parse(text).is_err(), "{text:?}");
        }
        assert_eq!(
            ODataField::parse("Author/Title").unwrap().expanded(),
            Some("Author")
        );
    }

    #[test]
    fn a_range_is_one_comparison_or_two_on_one_column_and_nothing_else() {
        let range = |text: &str| Range::parse(&ODataExpr::parse(text).unwrap());
        let one = range("Modified ge datetime'2015-01-01T00:00:00Z'").unwrap();
        assert_eq!(one.column, "Modified");
        assert_eq!(one.upper, None);
        let lower = one.lower.unwrap();
        assert_eq!(lower.text, "datetime'2015-01-01T00:00:00Z'");
        assert_eq!(
            (lower.inclusive, lower.value),
            (
                true,
                Scalar::Moment {
                    seconds: 1_420_070_400,
                    prefixed: true
                }
            )
        );
        // Either border first, and a number with a part after the point.
        let two = range("  Amount lt 12.50   and Amount gt -0.5 ").unwrap();
        let (lower, upper) = (two.lower.unwrap(), two.upper.unwrap());
        assert_eq!((lower.inclusive, upper.inclusive), (false, false));
        assert_eq!(lower.value, Scalar::Number { floor: -1, ceil: 0 });
        assert_eq!(
            upper.value,
            Scalar::Number {
                floor: 12,
                ceil: 13
            }
        );
        assert_eq!(upper.text, "12.50");
        assert_eq!(
            range("Due le '2026-01-31T09:00:00Z'")
                .unwrap()
                .upper
                .unwrap()
                .value,
            Scalar::Moment {
                seconds: 1_769_850_000,
                prefixed: false
            }
        );
        // Fifteen digits are told from the whole number beside them.
        assert_eq!(
            range("N gt 0.99999999999999").unwrap().lower.unwrap().value,
            Scalar::Number { floor: 0, ceil: 1 }
        );
        assert!(range("N ge 123456789012345").is_some());
        assert_eq!(
            range("N ge -7").unwrap().lower.unwrap().value,
            Scalar::Number {
                floor: -7,
                ceil: -7
            }
        );
        for declined in [
            "Status eq 'Open'",
            "Modified eq datetime'2015-01-01T00:00:00Z'",
            "(Modified ge datetime'2015-01-01T00:00:00Z')",
            "Modified ge datetime'2015-01-01T00:00:00Z' and Status eq 'Open'",
            "Modified ge datetime'2015-01-01T00:00:00Z' and Created lt datetime'2016-01-01T00:00:00Z'",
            "Modified ge datetime'2015-01-01T00:00:00Z' or Modified lt datetime'2016-01-01T00:00:00Z'",
            "Modified ge datetime'2015-01-01T00:00:00Z' and Modified gt datetime'2016-01-01T00:00:00Z'",
            "Modified ge datetime'2015-01-01T00:00:00Z' and Modified lt 5",
            "Modified ge datetime'2015-01-01'",
            "Modified ge datetime'2015-01-01T00:00:00.000Z'",
            "Modified ge datetime'2015-01-01T00:00:00+01:00'",
            "Modified ge datetime'2015-02-30T00:00:00Z'",
            "Modified ge datetime'1899-12-31T23:59:59Z'",
            "Modified GE datetime'2015-01-01T00:00:00Z'",
            "datetime'2015-01-01T00:00:00Z' le Modified",
            "Author/Id ge 5",
            "Amount ge 1e3",
            "Amount ge '5'",
            "Amount ge 5.",
            "Amount ge +5",
            "Amount ge 9007199254740992",
            // More digits than a double holds: it would be compared as 1.
            "Amount gt 0.99999999999999999 and Amount lt 3",
            "Amount gt 0.999999999999999 and Amount lt 3.0000000000000001",
            "Amount ge 1234567890123456",
            "Amount ge 5 and",
            "Amount ge",
            "not Amount ge 5",
            "Title ge 'a'",
            "5 lt 6",
        ] {
            assert_eq!(range(declined), None, "{declined}");
        }
    }

    #[test]
    fn apostrophes_are_doubled_once_and_everything_else_is_only_encoded() {
        assert_eq!(ODataLiteral::new("a").encoded(), "'a'");
        assert_eq!(
            ODataLiteral::new("my'file %20.pdf").encoded(),
            "'my%27%27file%20%2520.pdf'"
        );
    }

    /// Percent-decoding, written again here so that the test does not ask
    /// `path.rs`. `None` for a `%` without two hexadecimal digits.
    fn decoded(text: &str) -> Option<String> {
        let mut bytes = Vec::new();
        let mut rest = text.as_bytes();
        while let Some((first, after)) = rest.split_first() {
            if *first == b'%' {
                let digits = std::str::from_utf8(after.get(..2)?).ok()?;
                bytes.push(u8::from_str_radix(digits, 16).ok()?);
                rest = &after[2..];
            } else {
                bytes.push(*first);
                rest = after;
            }
        }
        String::from_utf8(bytes).ok()
    }

    fn any_text() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        prop_oneof![
            any::<String>(),
            "['%&#?+ /()=$a-z0-9\u{5d0}\u{1f4ca}]{0,16}",
        ]
    }

    proptest::proptest! {
        /// A literal is one pair of quotes around unreserved characters and
        /// whole escapes, so nothing in it can end the literal, start a query
        /// or a fragment, or add an option. Decoding it once and halving the
        /// quotes gives the value back.
        #[test]
        fn a_literal_is_closed_and_gives_its_value_back(value in any_text()) {
            let literal = ODataLiteral::new(value.clone()).encoded();
            let inside = literal
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''));
            proptest::prop_assert!(literal.len() >= 2 && inside.is_some(), "{}", literal);
            let inside = inside.unwrap();
            let bytes = inside.as_bytes();
            for (at, byte) in bytes.iter().enumerate() {
                let unreserved = byte.is_ascii_alphanumeric() || b"-._~".contains(byte);
                let escape = *byte == b'%'
                    && bytes.get(at + 1..at + 3).is_some_and(|digits| {
                        digits.iter().all(|d| d.is_ascii_digit() || (b'A'..=b'F').contains(d))
                    });
                proptest::prop_assert!(unreserved || escape, "{:?} in {}", *byte as char, inside);
            }
            for sign in ['\'', '&', '#', '?', ' ', '+', '/', '(', ')', '='] {
                proptest::prop_assert!(!inside.contains(sign), "{:?} in {}", sign, inside);
            }
            let quoted = decoded(inside);
            proptest::prop_assert!(quoted.is_some());
            let quoted = quoted.unwrap();
            // Every quote of the value is there twice, so each run is even.
            for run in quoted.split(|c| c != '\'') {
                proptest::prop_assert!(run.len() % 2 == 0, "{}", quoted);
            }
            proptest::prop_assert_eq!(quoted.replace("''", "'"), value);
        }

        /// A field is one name, or two with a slash between them, of letters,
        /// digits and `_`, with the space around it dropped. Nothing else is
        /// taken, so a field cannot bring a second option or a function.
        #[test]
        fn a_field_is_taken_only_as_one_name_or_two(
            text in proptest::prelude::prop_oneof![
                proptest::prelude::any::<String>(),
                "[ \\t]{0,2}[A-Za-z0-9_\u{e9}]{0,6}[/&$',*%=. ()]{0,2}[A-Za-z0-9_]{0,6}/?[ \\n]{0,2}",
            ]
        ) {
            let name = |part: &str| {
                !part.is_empty() && part.chars().all(|c| c == '_' || c.is_alphanumeric())
            };
            let inside = text.trim();
            let parts: Vec<&str> = inside.split('/').collect();
            let wanted = parts.len() <= 2 && parts.iter().all(|part| name(part));
            let field = ODataField::parse(&text);
            proptest::prop_assert_eq!(field.is_ok(), wanted, "{:?}", text);
            if let Ok(field) = field {
                proptest::prop_assert_eq!(field.as_str(), inside);
                let column = (parts.len() == 2).then(|| parts[0]);
                proptest::prop_assert_eq!(field.expanded(), column);
                for sign in ['&', '=', '?', '#', '\'', '(', ')', ',', '$', '%', '+', ' ', '*'] {
                    proptest::prop_assert!(!field.as_str().contains(sign));
                }
            }
        }
    }
}
