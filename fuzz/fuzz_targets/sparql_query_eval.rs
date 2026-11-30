#![no_main]

use libfuzzer_sys::fuzz_target;
use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{Dataset, Graph, NamedNode};
use oxigraph::sparql::{
    DefaultServiceHandler, QueryEvaluationError, QueryResults, QuerySolutionIter, SparqlEvaluator,
};
use oxigraph::store::Store;
use oxigraph_fuzz::count_triple_blank_nodes;
use oxiri::Iri;
use oxrdf::{GraphName, Term};
use oxrdfcanon::CanonicalizationProcessor;
use oxstr::OxString;
use spareval::{InternalQuad, Precision, QueryEvaluator, QueryableDataset};
use spargebra::SparqlParser;
use spargebra::algebra::{QueryDatasetSpecification, QueryExpression};
use spargebra::query::SelectQuery;
use std::collections::HashSet;
use std::convert::Infallible;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

fuzz_target!(|data: sparql_smith::Query| {
    static STORE: OnceLock<Store> = OnceLock::new();
    let store = STORE.get_or_init(|| {
        let store = Store::new().unwrap();
        store
            .load_from_slice(RdfFormat::TriG, sparql_smith::DATA_TRIG)
            .unwrap();
        store
    });

    static DATASET: OnceLock<Dataset> = OnceLock::new();
    let dataset = DATASET.get_or_init(|| {
        RdfParser::from(RdfFormat::TriG)
            .for_slice(sparql_smith::DATA_TRIG)
            .collect::<Result<_, _>>()
            .unwrap()
    });

    let query_str = data.to_string();
    if let Ok(query) = SparqlParser::new().parse_query(&query_str) {
        let is_reduced = query_str.contains(" REDUCED ");
        let without_opt = QueryEvaluator::new()
            .without_optimizations()
            .with_default_service_handler(DatasetServiceHandler {
                dataset: dataset.clone(),
            })
            .prepare(&query)
            .execute(dataset)
            .map(|results| query_results_key(results, is_reduced));
        let with_opt = SparqlEvaluator::new()
            .with_default_service_handler(StoreServiceHandler {
                store: store.clone(),
            })
            .for_query(query.clone())
            .on_store(store)
            .execute()
            .map(|results| query_results_key(results, is_reduced));
        compare_results(with_opt, &without_opt);
        let mut seed = DefaultHasher::new();
        query_str.hash(&mut seed);
        let with_statistics = QueryEvaluator::new()
            .with_default_service_handler(DatasetServiceHandler {
                dataset: dataset.clone(),
            })
            .prepare(&query)
            .execute(DatasetWithStatistics {
                dataset,
                seed: seed.finish(),
            })
            .map(|results| query_results_key(results, is_reduced));
        compare_results(with_statistics, &without_opt);
    }
});

fn compare_results(
    with_opt: Result<String, QueryEvaluationError>,
    without_opt: &Result<String, QueryEvaluationError>,
) {
    match (with_opt, without_opt) {
        (Ok(with_opt), Ok(without_opt)) => assert_eq!(&with_opt, without_opt),
        (Err(_), Err(_)) => (),
        (Ok(r), Err(e)) => {
            if r != "false" {
                panic!("with optimizations passed whereas without optimizations failed: {e}")
            }
        }
        (Err(e), Ok(r)) => {
            if r != "false" {
                panic!("without optimizations passed whereas with optimizations failed: {e}")
            }
        }
    }
}

fn query_results_key(results: QueryResults, is_reduced: bool) -> String {
    match results {
        QueryResults::Solutions(iter) => {
            // TODO: ordering
            let mut b = iter
                .into_iter()
                .filter_map(Result::ok)
                .map(|t| {
                    let mut b = t
                        .iter()
                        .map(|(var, val)| format!("{var}: {val}"))
                        .collect::<Vec<_>>();
                    b.sort_unstable();
                    b.join(" ")
                })
                .collect::<Vec<_>>();
            b.sort_unstable();
            if is_reduced {
                b.dedup();
            }
            b.join("\n")
        }
        QueryResults::Graph(iter) => {
            let graph = iter.filter_map(Result::ok).collect::<Graph>();
            if graph
                .iter()
                .map(|t| count_triple_blank_nodes(&t))
                .sum::<usize>()
                > 4
            {
                return String::new(); // canonicalization might be too slow
            };
            let mut triples = CanonicalizationProcessor::default()
                .canonicalize_graph(graph)
                .map(|t| t.to_string())
                .collect::<Vec<_>>();
            triples.sort_unstable();
            triples.join("\n")
        }
        QueryResults::Boolean(bool) => if bool { "true" } else { "false" }.into(),
    }
}

#[derive(Clone)]
struct StoreServiceHandler {
    store: Store,
}

impl DefaultServiceHandler for StoreServiceHandler {
    type Error = QueryEvaluationError;

    fn handle(
        &self,
        service_name: &NamedNode,
        pattern: &QueryExpression,
        base_iri: Option<&Iri<OxString>>,
    ) -> Result<QuerySolutionIter<'static>, QueryEvaluationError> {
        if !self
            .store
            .contains_named_graph(&service_name.clone().into())
            .map_err(|e| QueryEvaluationError::Dataset(Box::new(e)))?
        {
            return Err(QueryEvaluationError::Service("Graph does not exist".into()));
        }
        let QueryResults::Solutions(solutions) = SparqlEvaluator::new()
            .with_default_service_handler(self.clone())
            .for_query(
                SelectQuery {
                    dataset: Some(QueryDatasetSpecification {
                        default: vec![service_name.clone()],
                        named: None,
                    }),
                    expression: pattern.clone(),
                    base_iri: base_iri.cloned(),
                }
                .into(),
            )
            .on_store(&self.store)
            .execute()?
        else {
            unreachable!();
        };
        Ok(solutions)
    }
}

#[derive(Clone)]
struct DatasetServiceHandler {
    dataset: Dataset,
}

impl DefaultServiceHandler for DatasetServiceHandler {
    type Error = QueryEvaluationError;

    fn handle(
        &self,
        service_name: &NamedNode,
        pattern: &QueryExpression,
        base_iri: Option<&Iri<OxString>>,
    ) -> Result<QuerySolutionIter<'static>, QueryEvaluationError> {
        if self
            .dataset
            .quads_for_graph_name(&service_name.clone().into())
            .next()
            .is_none()
        {
            return Err(QueryEvaluationError::Service("Graph does not exist".into()));
        }

        let dataset = self
            .dataset
            .iter()
            .flat_map(|q| {
                if q.graph_name.is_default_graph() {
                    vec![]
                } else if q.graph_name == *service_name {
                    vec![
                        {
                            let mut q = q.clone();
                            q.graph_name = GraphName::DefaultGraph;
                            q
                        },
                        q,
                    ]
                } else {
                    vec![q]
                }
            })
            .collect::<Dataset>();
        let evaluator = QueryEvaluator::new().with_default_service_handler(DatasetServiceHandler {
            dataset: dataset.clone(),
        });
        let QueryResults::Solutions(iter) = evaluator
            .prepare(
                &SelectQuery {
                    dataset: None,
                    expression: pattern.clone(),
                    base_iri: base_iri.cloned(),
                }
                .into(),
            )
            .execute(&dataset)?
        else {
            panic!()
        };
        Ok(QuerySolutionIter::new(
            iter.variables().into(),
            iter.collect::<Vec<_>>(),
        ))
    }
}

struct DatasetWithStatistics<'a> {
    dataset: &'a Dataset,
    seed: u64,
}

impl DatasetWithStatistics<'_> {
    fn quads(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Vec<InternalQuad<Term>> {
        let predicate = predicate.map(|predicate| Term::from(predicate.clone()));
        let graph_name = graph_name.map(|graph_name| match graph_name {
            GraphName::NamedNode(graph_name) => Some(Term::from(graph_name.clone())),
            GraphName::BlankNode(graph_name) => Some(Term::from(graph_name.clone())),
            GraphName::DefaultGraph => None,
        });
        self.dataset
            .internal_quads_for_pattern(
                subject,
                predicate.as_ref(),
                object,
                graph_name.as_ref().map(Option::as_ref),
            )
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn statistic(&self, key: impl Hash, value: impl FnOnce() -> usize) -> Precision<u64> {
        if self.seed % 4 == 0 {
            return Precision::Absent;
        }
        let value = u64::try_from(value()).unwrap();
        let mut hasher = DefaultHasher::new();
        (self.seed, key).hash(&mut hasher);
        if hasher.finish() % 2 == 0 {
            Precision::Exact(value)
        } else {
            Precision::Inexact(value)
        }
    }
}

impl<'a> QueryableDataset<'a> for DatasetWithStatistics<'a> {
    type InternalTerm = Term;
    type Error = Infallible;

    fn internal_quads_for_pattern(
        &self,
        subject: Option<&Term>,
        predicate: Option<&Term>,
        object: Option<&Term>,
        graph_name: Option<Option<&Term>>,
    ) -> impl Iterator<Item = Result<InternalQuad<Term>, Infallible>> + use<'a> {
        self.dataset
            .internal_quads_for_pattern(subject, predicate, object, graph_name)
    }

    fn internalize_term(&self, term: Term) -> Result<Term, Infallible> {
        Ok(term)
    }

    fn externalize_term(&self, term: Term) -> Result<Term, Infallible> {
        Ok(term)
    }

    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.statistic((0, subject, predicate, object, graph_name), || {
            self.quads(subject, predicate, object, graph_name).len()
        })
    }

    fn distinct_subject_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.statistic((1, predicate, graph_name), || {
            self.quads(None, predicate, None, graph_name)
                .into_iter()
                .map(|quad| quad.subject)
                .collect::<HashSet<_>>()
                .len()
        })
    }

    fn distinct_object_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.statistic((2, predicate, graph_name), || {
            self.quads(None, predicate, None, graph_name)
                .into_iter()
                .map(|quad| quad.object)
                .collect::<HashSet<_>>()
                .len()
        })
    }

    fn distinct_predicate_count(&self, graph_name: Option<&GraphName>) -> Precision<u64> {
        self.statistic((3, graph_name), || {
            self.quads(None, None, None, graph_name)
                .into_iter()
                .map(|quad| quad.predicate)
                .collect::<HashSet<_>>()
                .len()
        })
    }

    fn named_graph_count(&self) -> Precision<u64> {
        self.statistic(4, || {
            self.quads(None, None, None, None)
                .into_iter()
                .filter_map(|quad| quad.graph_name)
                .collect::<HashSet<_>>()
                .len()
        })
    }
}
