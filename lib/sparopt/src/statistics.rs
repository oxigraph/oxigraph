use oxrdf::{GraphName, NamedNode, Term};
use std::iter::Sum;
use std::ops::Add;

/// A statistic value, that is either exact, an estimate, or unknown.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Precision<T> {
    Exact(T),
    Inexact(T),
    Absent,
}

impl<T> Precision<T> {
    /// The value, exact or not.
    pub fn value(self) -> Option<T> {
        if let Self::Exact(value) | Self::Inexact(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

/// Adds counts with saturation. An absent count makes the total absent, and an
/// inexact count makes a known total inexact.
impl Add for Precision<u64> {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        if let (Self::Exact(left), Self::Exact(right)) = (self, rhs) {
            Self::Exact(left.saturating_add(right))
        } else if let (Some(left), Some(right)) = (self.value(), rhs.value()) {
            Self::Inexact(left.saturating_add(right))
        } else {
            Self::Absent
        }
    }
}

impl Sum for Precision<u64> {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        let mut total = Self::Exact(0);
        for count in iter {
            total = total + count;
            if total == Self::Absent {
                break;
            }
        }
        total
    }
}

/// Statistics about the queried dataset, used by [`Optimizer::optimize_query_expression_with`](crate::Optimizer::optimize_query_expression_with) to estimate cardinalities.
///
/// `graph_name` is the default graph or a named graph, or `None` for the union of all the named graphs.
/// The optimizer uses its default estimates where a method returns [`Precision::Absent`].
pub trait Statistics {
    /// The number of quads matching the pattern, `None` matching any term.
    fn quad_count(
        &self,
        _subject: Option<&Term>,
        _predicate: Option<&NamedNode>,
        _object: Option<&Term>,
        _graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        Precision::Absent
    }

    /// The number of distinct subjects of the triples with this predicate, `None` for any predicate.
    fn distinct_subject_count(
        &self,
        _predicate: Option<&NamedNode>,
        _graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        Precision::Absent
    }

    /// The number of distinct objects of the triples with this predicate, `None` for any predicate.
    fn distinct_object_count(
        &self,
        _predicate: Option<&NamedNode>,
        _graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        Precision::Absent
    }

    /// The number of distinct predicates.
    fn distinct_predicate_count(&self, _graph_name: Option<&GraphName>) -> Precision<u64> {
        Precision::Absent
    }

    /// The number of named graphs.
    fn named_graph_count(&self) -> Precision<u64> {
        Precision::Absent
    }
}

pub(crate) struct NoStatistics;

impl Statistics for NoStatistics {}

#[cfg(test)]
mod tests {
    use super::Precision;
    use std::iter::empty;

    #[test]
    fn sum_counts() {
        use Precision::{Absent, Exact, Inexact};

        assert_eq!(empty().sum::<Precision<u64>>(), Exact(0));
        assert_eq!(Exact(u64::MAX) + Exact(1), Exact(u64::MAX));
        assert_eq!(
            [Exact(1), Inexact(u64::MAX), Exact(1)]
                .into_iter()
                .sum::<Precision<u64>>(),
            Inexact(u64::MAX)
        );
        let mut counts = [Inexact(1), Absent, Exact(2)].into_iter();
        assert_eq!(counts.by_ref().sum::<Precision<u64>>(), Absent);
        assert_eq!(counts.next(), Some(Exact(2)));
    }
}
