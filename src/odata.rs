//! OData text in a request URL (`docs/SPEC.md` section 4.7).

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apostrophes_are_doubled_once_and_everything_else_is_only_encoded() {
        assert_eq!(ODataLiteral::new("a").encoded(), "'a'");
        assert_eq!(
            ODataLiteral::new("my'file %20.pdf").encoded(),
            "'my%27%27file%20%2520.pdf'"
        );
    }
}
