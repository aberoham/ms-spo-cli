//! Windows of one column, for a filter that the list view threshold refuses
//! although its column has an index (`docs/api-notes.md`, "A filter on a
//! column with an index"). Nothing here sends a request.
//!
//! A window is the filter's own range, cut at whole seconds or whole
//! numbers. Cutting a window at `m` gives `… and COLUMN lt m` and
//! `COLUMN ge m and …`: with the same value on both sides, a row is in one
//! of the two and not in both, whatever its value and however SharePoint
//! reads it, so long as `lt m` holds exactly where `ge m` does not. The
//! lowest window keeps the filter's own lower border, or none, and the
//! highest its upper border, or none. So the windows together ask for what
//! the filter asks for, and for nothing else: also for a row with a value
//! that no cut is near, and for one with no value, which SharePoint treats
//! in the outermost windows as it does in the filter itself.

use jiff::Timestamp;

use crate::model::list::Column;
use crate::odata::{Border, Range, Scalar, FIRST_MOMENT, LARGEST_NUMBER, LAST_MOMENT};

/// The windows that one read asks for at most, refused ones included. The
/// largest list holds 30 million rows (Docs), which is 6,000 windows of
/// 5,000 rows; cutting in halves refuses about one window for each that
/// answers.
pub const MOST_WINDOWS: usize = 20_000;

thread_local! {
    static MOST: std::cell::Cell<usize> = const { std::cell::Cell::new(MOST_WINDOWS) };
}

/// `MOST_WINDOWS`, unless a test set another number for its thread.
pub fn most_windows() -> usize {
    MOST.with(std::cell::Cell::get)
}

/// For a test of the ceiling, which cannot answer 20,000 requests: the
/// most windows of the reads that this thread makes from now on. Nothing
/// that a person can set reaches it.
#[doc(hidden)]
pub fn set_most_windows(most: usize) {
    MOST.with(|cell| cell.set(most));
}

const YEAR: i64 = 365 * 24 * 60 * 60;

/// One window: its borders, and the cuts that can still be made in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    column: String,
    lower: Option<Border>,
    upper: Option<Border>,
    /// The lowest and the highest value to cut at. None is left when the
    /// first is above the second: the window is then one second, or the
    /// numbers from one whole number to the next.
    low: i64,
    high: i64,
    /// Set while the window has no border above, or none below: how far
    /// from its one border the next cut is. It doubles with each cut, so
    /// that the first cuts are near the values that the filter names.
    reach: Option<(Side, i64)>,
    /// How a moment is written: `datetime'…'`, or in quotes alone.
    prefixed: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Above,
    Below,
}

impl Window {
    /// The whole range of a filter, if its column has an index and holds
    /// what the filter compares it with: dates for a moment, numbers for a
    /// number. `now` is where an open range of dates is cut first: rows are
    /// seldom dated after the present. Where a window is cut changes how
    /// many requests it takes, and never which rows are asked for.
    pub fn of(range: &Range, column: &Column, now: Timestamp) -> Option<Self> {
        let value = range.lower.as_ref().or(range.upper.as_ref())?.value;
        let kinds: &[&str] = match value {
            Scalar::Moment { .. } => &["DateTime"],
            Scalar::Number { .. } => &["Number", "Currency", "Integer"],
        };
        if column.indexed != Some(true) || !kinds.contains(&column.kind.as_deref()?) {
            return None;
        }
        let (first, last, prefixed) = match value {
            Scalar::Moment { prefixed, .. } => (FIRST_MOMENT, LAST_MOMENT, Some(prefixed)),
            Scalar::Number { .. } => (-LARGEST_NUMBER, LARGEST_NUMBER, None),
        };
        // A cut is above the lower border, so that the window below it is
        // not empty by its form, and not above the upper one.
        let low = range.lower.as_ref().map(|border| match border.value {
            Scalar::Moment { seconds, .. } => seconds + 1,
            Scalar::Number { floor, .. } => floor + 1,
        });
        let high = range.upper.as_ref().map(|border| match border.value {
            Scalar::Moment { seconds, .. } if border.inclusive => seconds,
            Scalar::Moment { seconds, .. } => seconds - 1,
            Scalar::Number { floor, .. } if border.inclusive => floor,
            Scalar::Number { ceil, .. } => ceil - 1,
        });
        // A range with no cut in it is empty, or one second or one whole
        // number already: there is nothing to read it in.
        if let (Some(low), Some(high)) = (low, high) {
            if low > high {
                return None;
            }
        }
        let now = now.as_second();
        let reach = match (low, high, value) {
            (Some(_), Some(_), _) | (None, None, _) => None,
            (Some(low), None, Scalar::Moment { .. }) if low <= now => {
                Some((Side::Above, now - low + 1))
            }
            (Some(_), None, Scalar::Moment { .. }) => Some((Side::Above, YEAR)),
            (None, Some(_), Scalar::Moment { .. }) => Some((Side::Below, YEAR)),
            (Some(low), None, Scalar::Number { .. }) => Some((Side::Above, low.abs().max(1024))),
            (None, Some(high), Scalar::Number { .. }) => Some((Side::Below, high.abs().max(1024))),
        };
        Some(Self {
            column: range.column.clone(),
            lower: range.lower.clone(),
            upper: range.upper.clone(),
            low: low.unwrap_or(first),
            high: high.unwrap_or(last),
            reach,
            prefixed,
        })
    }

    /// The two windows that this one is made of, the lower first; `None`
    /// when it cannot be cut any more.
    pub fn halves(&self) -> Option<(Self, Self)> {
        if self.low > self.high {
            return None;
        }
        let at = match self.reach {
            None => self.low + (self.high - self.low) / 2,
            Some((Side::Above, reach)) => self.low.saturating_add(reach - 1).min(self.high),
            Some((Side::Below, reach)) => self.high.saturating_sub(reach - 1).max(self.low),
        };
        let further = |side: Side| {
            self.reach
                .filter(|(open, _)| *open == side)
                .map(|(side, reach)| (side, reach.saturating_mul(2)))
        };
        let border = |inclusive: bool| {
            let (value, text) = match self.prefixed {
                Some(prefixed) => {
                    let moment = Timestamp::from_second(at)
                        .map(|moment| moment.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
                        .ok()?;
                    let text = if prefixed {
                        format!("datetime'{moment}'")
                    } else {
                        format!("'{moment}'")
                    };
                    let value = Scalar::Moment {
                        seconds: at,
                        prefixed,
                    };
                    (value, text)
                }
                None => (
                    Scalar::Number {
                        floor: at,
                        ceil: at,
                    },
                    at.to_string(),
                ),
            };
            Some(Border {
                inclusive,
                value,
                text,
            })
        };
        let below = Self {
            upper: Some(border(false)?),
            high: at - 1,
            reach: further(Side::Below),
            ..self.clone()
        };
        let above = Self {
            lower: Some(border(true)?),
            low: at + 1,
            reach: further(Side::Above),
            ..self.clone()
        };
        Some((below, above))
    }

    /// The window as a filter. A value is the text that was typed, or one
    /// made here of digits and of the signs of a moment; the column is a
    /// name. The request encodes the whole once.
    pub fn filter(&self) -> String {
        let lower = self.lower.as_ref().map(|border| {
            let op = if border.inclusive { "ge" } else { "gt" };
            format!("{} {op} {}", self.column, border.text)
        });
        let upper = self.upper.as_ref().map(|border| {
            let op = if border.inclusive { "le" } else { "lt" };
            format!("{} {op} {}", self.column, border.text)
        });
        let parts: Vec<String> = lower.into_iter().chain(upper).collect();
        parts.join(" and ")
    }

    pub fn column(&self) -> &str {
        &self.column
    }

    /// Where the window starts, for a person.
    pub fn from(&self) -> String {
        self.lower.as_ref().map_or_else(
            || "the lowest".to_owned(),
            |border| {
                let text = &border.text;
                let text = text.strip_prefix("datetime").unwrap_or(text);
                text.trim_matches('\'').to_owned()
            },
        )
    }

    /// The smallest window, for a person.
    pub fn smallest(&self) -> &'static str {
        match self.prefixed {
            Some(_) => "one second",
            None => "the numbers from one whole number to the next",
        }
    }
}

/// What the columns of the list say about an index on each column that a
/// filter looks at. A column that the answer does not have, or that does not
/// say, is among the unknown: not knowing is not having none.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Indexes {
    pub with: Vec<String>,
    pub without: Vec<String>,
    pub unknown: Vec<String>,
}

/// The column with that name in a row.
pub fn column<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    let named = |column: &&Column| {
        column.name.as_deref() == Some(name) || column.internal_name.as_deref() == Some(name)
    };
    columns.iter().find(named)
}

impl Indexes {
    /// `columns` is `None` when the columns of the list were not read.
    pub fn of(names: &[String], columns: Option<&[Column]>) -> Self {
        let mut indexes = Self::default();
        for name in names {
            let indexed = columns
                .and_then(|columns| column(columns, name))
                .and_then(|column| column.indexed);
            match indexed {
                Some(true) => indexes.with.push(name.clone()),
                Some(false) => indexes.without.push(name.clone()),
                None => indexes.unknown.push(name.clone()),
            }
        }
        indexes
    }

    /// What to do about a filter that the threshold refuses. An index is
    /// advised only for a column that is not known to have one.
    pub fn advice(&self) -> String {
        const SHOWN: &str = "'spo list fields' shows it under INDEXED";
        const NARROW: &str = "more rows than the list view threshold allows. Narrow the filter";
        const WHOLE: &str = "that matches fewer rows, or read the list without --filter";
        let list = |names: &[String]| names.join(", ");
        match (
            self.with.as_slice(),
            self.without.as_slice(),
            self.unknown.as_slice(),
        ) {
            ([], [], []) => "filter on an indexed column or on ID".to_owned(),
            ([one], [], []) => format!(
                "the column {one} has an index, and SharePoint refused the filter all the same, \
                 also within a range of IDs; most likely the filter matches {NARROW} on {one} \
                 to a range {WHOLE}"
            ),
            (with, [], []) => format!(
                "the columns that the filter looks at ({}) all have an index, and SharePoint \
                 refused the filter all the same, also within a range of IDs; most likely the \
                 filter matches {NARROW} to one {WHOLE}",
                list(with)
            ),
            ([], [], [one]) => format!(
                "give the column {one} an index in the settings of the list if it has none \
                 ({SHOWN}), or filter on ID"
            ),
            ([], [], unknown) => format!(
                "give one of the columns that the filter looks at ({}) an index in the settings \
                 of the list if none has one ({SHOWN}), or filter on ID",
                list(unknown)
            ),
            ([], [one], []) => format!(
                "give the column {one} an index in the settings of the list, or filter on ID"
            ),
            (with, without, unknown) => {
                let mut known = Vec::new();
                if !with.is_empty() {
                    known.push(format!("{} has an index already", list(with)));
                }
                if !unknown.is_empty() {
                    known.push(format!(
                        "whether {} has one is not known ({SHOWN})",
                        list(unknown)
                    ));
                }
                let known = if known.is_empty() {
                    String::new()
                } else {
                    format!("; {}", known.join(", and "))
                };
                let which = match without {
                    [] => "a column that has none".to_owned(),
                    [one] => format!("the column {one}"),
                    many => format!("one of the columns {}", list(many)),
                };
                format!("give {which} an index in the settings of the list, or filter on ID{known}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::odata::ODataExpr;

    fn column(kind: &str, indexed: Option<bool>) -> Column {
        Column {
            name: Some("C".to_owned()),
            kind: Some(kind.to_owned()),
            indexed,
            ..Column::default()
        }
    }

    fn window(filter: &str, kind: &str) -> Option<Window> {
        let range = Range::parse(&ODataExpr::parse(filter).unwrap())?;
        let now = "2026-01-05T09:00:00Z".parse().unwrap();
        Window::of(&range, &column(kind, Some(true)), now)
    }

    /// Every leaf of the cuts, down to the smallest windows.
    fn leaves(window: Window, all: &mut Vec<Window>) {
        match window.halves() {
            Some((below, above)) => {
                leaves(below, all);
                leaves(above, all);
            }
            None => all.push(window),
        }
    }

    #[test]
    fn a_range_of_whole_numbers_is_cut_into_every_number_once() {
        let whole = window("C ge 3 and C lt 11", "Number").unwrap();
        assert_eq!(whole.filter(), "C ge 3 and C lt 11");
        let (below, above) = whole.halves().unwrap();
        assert_eq!(below.filter(), "C ge 3 and C lt 7");
        assert_eq!(above.filter(), "C ge 7 and C lt 11");
        let mut all = Vec::new();
        leaves(whole, &mut all);
        let filters: Vec<String> = all.iter().map(Window::filter).collect();
        let expected: Vec<String> = (3..11)
            .map(|n| format!("C ge {n} and C lt {}", n + 1))
            .collect();
        assert_eq!(filters, expected);
    }

    /// The borders that were typed stay as typed in the outermost windows,
    /// and each cut is the upper border of one window and the lower of the
    /// next, once `lt` and once `ge`.
    #[test]
    fn the_outermost_windows_keep_the_borders_of_the_filter() {
        for (filter, kind) in [
            ("C gt 2.5 and C le 9.50", "Currency"),
            ("C le 4 and C gt -3", "Integer"),
            (
                "C gt datetime'2026-01-01T00:00:00Z' and C le datetime'2026-01-01T00:00:09Z'",
                "DateTime",
            ),
        ] {
            let whole = window(filter, kind).unwrap();
            let mut all = Vec::new();
            leaves(whole.clone(), &mut all);
            assert!(all.len() > 3, "{filter}");
            assert_eq!(all[0].lower, whole.lower);
            assert_eq!(all[all.len() - 1].upper, whole.upper);
            for pair in all.windows(2) {
                let (upper, lower) = (pair[0].upper.as_ref(), pair[1].lower.as_ref());
                let (upper, lower) = (upper.unwrap(), lower.unwrap());
                assert_eq!(upper.text, lower.text, "{filter}");
                assert_eq!((upper.inclusive, lower.inclusive), (false, true));
            }
        }
        let whole = window("C gt 2.5 and C le 9.50", "Number").unwrap();
        let mut all = Vec::new();
        leaves(whole, &mut all);
        assert_eq!(all[0].filter(), "C gt 2.5 and C lt 3");
        assert_eq!(all[all.len() - 1].filter(), "C ge 9 and C le 9.50");
    }

    #[test]
    fn an_open_range_of_dates_is_cut_at_the_present_first() {
        let whole = window("C ge datetime'2015-01-01T00:00:00Z'", "DateTime").unwrap();
        let (below, above) = whole.halves().unwrap();
        assert_eq!(
            below.filter(),
            "C ge datetime'2015-01-01T00:00:00Z' and C lt datetime'2026-01-05T09:00:00Z'"
        );
        assert_eq!(above.filter(), "C ge datetime'2026-01-05T09:00:00Z'");
        // What is below is halved; what is above stays open, a year further.
        let (first, second) = below.halves().unwrap();
        assert_eq!(
            first.filter(),
            "C ge datetime'2015-01-01T00:00:00Z' and C lt datetime'2020-07-04T04:30:00Z'"
        );
        assert_eq!(
            second.filter(),
            "C ge datetime'2020-07-04T04:30:00Z' and C lt datetime'2026-01-05T09:00:00Z'"
        );
        let (_, open) = above.halves().unwrap();
        assert!(open.filter().starts_with("C ge datetime'20"), "{open:?}");
        assert!(!open.filter().contains(" and "), "{open:?}");
        // Open below, and in quotes alone.
        let whole = window("C lt '2020-01-01T00:00:00Z'", "DateTime").unwrap();
        let (below, above) = whole.halves().unwrap();
        assert_eq!(below.filter(), "C lt '2019-01-01T00:00:00Z'");
        assert_eq!(
            above.filter(),
            "C ge '2019-01-01T00:00:00Z' and C lt '2020-01-01T00:00:00Z'"
        );
    }

    /// An open window is cut a bounded number of times, and so is every
    /// window below it.
    #[test]
    fn cutting_ends() {
        for (filter, kind) in [
            ("C ge 0", "Number"),
            ("C lt -5", "Number"),
            ("C gt datetime'1900-01-01T00:00:00Z'", "DateTime"),
            ("C le datetime'8900-12-31T23:59:59Z'", "DateTime"),
        ] {
            let mut open = window(filter, kind).unwrap();
            let mut cuts = 0;
            while let Some((below, above)) = open.halves() {
                let (closed, next) = if above.upper.is_none() {
                    (below, above)
                } else {
                    (above, below)
                };
                let mut depth = 0;
                let mut inner = closed;
                while let Some((below, _)) = inner.halves() {
                    inner = below;
                    depth += 1;
                }
                assert!(depth <= 64, "{filter}");
                open = next;
                cuts += 1;
            }
            assert!(cuts <= 64, "{filter}: {cuts}");
        }
    }

    #[test]
    fn a_window_needs_an_index_and_a_column_of_its_kind() {
        let date = "C ge datetime'2015-01-01T00:00:00Z'";
        assert!(window(date, "DateTime").is_some());
        assert!(window("C ge 5", "Number").is_some());
        assert!(window(date, "Number").is_none());
        assert!(window("C ge 5", "DateTime").is_none());
        assert!(window("C ge 5", "Text").is_none());
        assert!(window("C ge 5", "Counter").is_none());
        let range = Range::parse(&ODataExpr::parse(date).unwrap()).unwrap();
        let now = Timestamp::UNIX_EPOCH;
        for indexed in [Some(false), None] {
            assert_eq!(Window::of(&range, &column("DateTime", indexed), now), None);
        }
        // A range that holds nothing, or that has no cut in it, is no
        // window at all.
        for empty in [
            "C ge 5 and C lt 5",
            "C gt 5 and C lt 4",
            "C ge 2.5 and C le 2.3",
            "C ge 7 and C lt 8",
            "C gt 2.2 and C lt 2.7",
        ] {
            assert_eq!(window(empty, "Number"), None, "{empty}");
        }
        let second = "C ge datetime'2026-01-01T00:00:00Z' and C lt datetime'2026-01-01T00:00:01Z'";
        assert_eq!(window(second, "DateTime"), None);
        assert!(window("C ge 7 and C le 8", "Number").is_some());
    }

    #[test]
    fn an_index_is_advised_only_where_none_is_known() {
        let names =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).to_owned()).collect() };
        let columns = [
            Column {
                name: Some("Modified".to_owned()),
                indexed: Some(true),
                ..Column::default()
            },
            Column {
                name: Some("OData__x0041_".to_owned()),
                internal_name: Some("_x0041_".to_owned()),
                indexed: Some(true),
                ..Column::default()
            },
            Column {
                name: Some("Status".to_owned()),
                indexed: Some(false),
                ..Column::default()
            },
            Column {
                name: Some("Silent".to_owned()),
                ..Column::default()
            },
        ];
        let advice = |filter: &[&str], known: bool| {
            Indexes::of(&names(filter), known.then_some(&columns[..])).advice()
        };
        assert_eq!(advice(&[], true), "filter on an indexed column or on ID");
        let indexed = advice(&["Modified"], true);
        assert!(
            indexed.starts_with("the column Modified has an index"),
            "{indexed}"
        );
        assert!(
            indexed.contains("Narrow the filter on Modified"),
            "{indexed}"
        );
        assert!(!indexed.contains("give"), "{indexed}");
        assert!(!advice(&["Modified", "OData__x0041_"], true).contains("give"));
        assert_eq!(
            advice(&["Status"], true),
            "give the column Status an index in the settings of the list, or filter on ID"
        );
        // Not read, not there, or silent: not known, and said so.
        for unknown in [
            advice(&["Status"], false),
            advice(&["Gone"], true),
            advice(&["Silent"], true),
        ] {
            assert!(
                unknown.contains("an index in the settings of the list if it has none"),
                "{unknown}"
            );
        }
        let mixed = advice(&["Modified", "Status", "Silent"], true);
        assert!(
            mixed.starts_with("give the column Status an index"),
            "{mixed}"
        );
        assert!(mixed.contains("Modified has an index already"), "{mixed}");
        assert!(
            mixed.contains("whether Silent has one is not known"),
            "{mixed}"
        );
        let mixed = advice(&["Modified", "Silent"], true);
        assert!(
            mixed.starts_with("give a column that has none an index"),
            "{mixed}"
        );
    }
}
