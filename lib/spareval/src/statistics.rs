use crate::QueryDatasetSpecification;
use crate::dataset::QueryableDataset;
use oxrdf::{GraphName, NamedNode, Term};
use sparopt::{Precision, Statistics};

pub struct QueryDatasetStatistics<'b, D> {
    dataset: &'b D,
    default_graph: Option<&'b [GraphName]>,
    named_graphs: Option<Vec<GraphName>>,
}

impl<'b, D> QueryDatasetStatistics<'b, D> {
    pub fn new(dataset: &'b D, specification: &'b QueryDatasetSpecification) -> Self {
        Self {
            dataset,
            default_graph: specification.default_graph_graphs(),
            named_graphs: specification
                .available_named_graphs()
                .map(|graph_names| graph_names.iter().cloned().map(Into::into).collect()),
        }
    }

    fn combine_graphs(
        &self,
        graph_name: Option<&GraphName>,
        is_quad_count: bool,
        count: impl Fn(Option<&GraphName>) -> Precision<u64>,
    ) -> Precision<u64> {
        if let Some(GraphName::DefaultGraph) = graph_name {
            if let Some(default_graph) = self.default_graph {
                sum(
                    default_graph
                        .iter()
                        .map(|graph_name| count(Some(graph_name))),
                    default_graph.len() <= 1,
                )
            } else {
                sum([count(Some(&GraphName::DefaultGraph)), count(None)], false)
            }
        } else if let Some(graph_name) = graph_name {
            if self
                .named_graphs
                .as_ref()
                .is_some_and(|named_graphs| !named_graphs.contains(graph_name))
            {
                Precision::Exact(0)
            } else {
                count(Some(graph_name))
            }
        } else if let Some(named_graphs) = &self.named_graphs {
            sum(
                named_graphs
                    .iter()
                    .map(|graph_name| count(Some(graph_name))),
                is_quad_count || named_graphs.len() <= 1,
            )
        } else {
            count(None)
        }
    }
}

impl<'a, D: QueryableDataset<'a>> Statistics for QueryDatasetStatistics<'_, D> {
    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.combine_graphs(graph_name, true, |graph_name| {
            self.dataset
                .quad_count(subject, predicate, object, graph_name)
        })
    }

    fn distinct_subject_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.combine_graphs(graph_name, false, |graph_name| {
            self.dataset.distinct_subject_count(predicate, graph_name)
        })
    }

    fn distinct_object_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.combine_graphs(graph_name, false, |graph_name| {
            self.dataset.distinct_object_count(predicate, graph_name)
        })
    }

    fn distinct_predicate_count(&self, graph_name: Option<&GraphName>) -> Precision<u64> {
        self.combine_graphs(graph_name, false, |graph_name| {
            self.dataset.distinct_predicate_count(graph_name)
        })
    }

    fn named_graph_count(&self) -> Precision<u64> {
        if let Some(named_graphs) = &self.named_graphs {
            Precision::Exact(named_graphs.len().try_into().unwrap_or(u64::MAX))
        } else {
            self.dataset.named_graph_count()
        }
    }
}

fn sum(counts: impl IntoIterator<Item = Precision<u64>>, is_exact: bool) -> Precision<u64> {
    let mut total = Precision::Exact(0_u64);
    for count in counts {
        total = if let (Precision::Exact(total), Precision::Exact(count)) = (total, count) {
            Precision::Exact(total.saturating_add(count))
        } else if let (Some(total), Some(count)) = (total.value(), count.value()) {
            Precision::Inexact(total.saturating_add(count))
        } else {
            return Precision::Absent;
        };
    }
    if let (Precision::Exact(total), false) = (total, is_exact) {
        Precision::Inexact(total)
    } else {
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataset::InternalQuad;
    use std::convert::Infallible;
    use std::iter::empty;

    const G1: NamedNode = NamedNode::new_const_unchecked("http://example.com/g1");
    const G2: NamedNode = NamedNode::new_const_unchecked("http://example.com/g2");
    const G3: NamedNode = NamedNode::new_const_unchecked("http://example.com/g3");

    struct GraphCounts;

    impl GraphCounts {
        fn count(graph_name: Option<&GraphName>) -> Precision<u64> {
            match graph_name {
                None => Precision::Exact(1000),
                Some(GraphName::DefaultGraph) => Precision::Exact(1),
                Some(GraphName::NamedNode(graph_name)) if *graph_name == G1 => Precision::Exact(10),
                Some(GraphName::NamedNode(graph_name)) if *graph_name == G2 => {
                    Precision::Exact(100)
                }
                Some(_) => Precision::Absent,
            }
        }
    }

    impl<'a> QueryableDataset<'a> for GraphCounts {
        type InternalTerm = Term;
        type Error = Infallible;

        fn internal_quads_for_pattern(
            &self,
            _subject: Option<&Term>,
            _predicate: Option<&Term>,
            _object: Option<&Term>,
            _graph_name: Option<Option<&Term>>,
        ) -> impl Iterator<Item = Result<InternalQuad<Term>, Infallible>> + use<'a> {
            empty()
        }

        fn internalize_term(&self, term: Term) -> Result<Term, Infallible> {
            Ok(term)
        }

        fn externalize_term(&self, term: Term) -> Result<Term, Infallible> {
            Ok(term)
        }

        fn quad_count(
            &self,
            _subject: Option<&Term>,
            _predicate: Option<&NamedNode>,
            _object: Option<&Term>,
            graph_name: Option<&GraphName>,
        ) -> Precision<u64> {
            Self::count(graph_name)
        }

        fn distinct_subject_count(
            &self,
            _predicate: Option<&NamedNode>,
            graph_name: Option<&GraphName>,
        ) -> Precision<u64> {
            Self::count(graph_name)
        }

        fn named_graph_count(&self) -> Precision<u64> {
            Precision::Exact(5)
        }
    }

    fn quad_count(
        specification: &QueryDatasetSpecification,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        QueryDatasetStatistics::new(&GraphCounts, specification)
            .quad_count(None, None, None, graph_name)
    }

    #[test]
    fn default_dataset() {
        let specification = QueryDatasetSpecification::new();
        assert_eq!(
            quad_count(&specification, Some(&GraphName::DefaultGraph)),
            Precision::Exact(1)
        );
        assert_eq!(
            quad_count(&specification, Some(&G1.into())),
            Precision::Exact(10)
        );
        assert_eq!(quad_count(&specification, None), Precision::Exact(1000));
        assert_eq!(
            QueryDatasetStatistics::new(&GraphCounts, &specification).named_graph_count(),
            Precision::Exact(5)
        );
    }

    #[test]
    fn default_graph_from_graphs() {
        let mut specification = QueryDatasetSpecification::new();
        specification.set_default_graph(vec![G1.into()]);
        assert_eq!(
            quad_count(&specification, Some(&GraphName::DefaultGraph)),
            Precision::Exact(10)
        );
        specification.set_default_graph(vec![G1.into(), G2.into()]);
        assert_eq!(
            quad_count(&specification, Some(&GraphName::DefaultGraph)),
            Precision::Inexact(110)
        );
        specification.set_default_graph(vec![G1.into(), G3.into()]);
        assert_eq!(
            quad_count(&specification, Some(&GraphName::DefaultGraph)),
            Precision::Absent
        );
        specification.set_default_graph_as_union();
        assert_eq!(
            quad_count(&specification, Some(&GraphName::DefaultGraph)),
            Precision::Inexact(1001)
        );
    }

    #[test]
    fn available_named_graphs() {
        let mut specification = QueryDatasetSpecification::new();
        specification.set_available_named_graphs(vec![G1.into(), G2.into()]);
        assert_eq!(quad_count(&specification, None), Precision::Exact(110));
        assert_eq!(
            quad_count(&specification, Some(&G2.into())),
            Precision::Exact(100)
        );
        assert_eq!(
            quad_count(&specification, Some(&G3.into())),
            Precision::Exact(0)
        );
        let statistics = QueryDatasetStatistics::new(&GraphCounts, &specification);
        assert_eq!(
            statistics.distinct_subject_count(None, None),
            Precision::Inexact(110)
        );
        assert_eq!(statistics.named_graph_count(), Precision::Exact(2));
    }
}
