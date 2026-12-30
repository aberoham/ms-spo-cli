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
