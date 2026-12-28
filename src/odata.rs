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
}
