use crate::evaluator::TestEvaluator;
use crate::files::*;
use crate::manifest::*;
use crate::report::{format_diff, rdf_diff};
use crate::vocab::*;
use anyhow::{Context, Result, bail, ensure};
use oxigraph::io::RdfParser;
use oxigraph::model::vocab::rdf;
use oxigraph::model::{
    BlankNode, Dataset, Graph, GraphName, Literal, NamedNode, NamedOrBlankNode, Quad, Term, Triple,
    Variable,
};
use oxigraph::sparql::results::{
    QueryResultsFormat, QueryResultsParser, ReaderQueryResultsParserOutput,
};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use oxiri::Iri;
use oxrdfcanon::RdfCanonicalizer;
use oxstr::OxString;
use spareval::{DefaultServiceHandler, QueryEvaluationError, QueryEvaluator, QuerySolutionIter};
use spargebra::SparqlParser;
use spargebra::algebra::QueryExpression;
use spargebra::query::{Query, SelectQuery};
use spargeo::register_geosparql;
use sparopt::{Optimizer, Precision, Statistics};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::io;
use std::str::FromStr;
use std::sync::Arc;

pub fn register_sparql_tests(evaluator: &mut TestEvaluator) {
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#PositiveSyntaxTest",
        evaluate_positive_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#PositiveSyntaxTest11",
        evaluate_positive_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#NegativeSyntaxTest",
        evaluate_negative_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#NegativeSyntaxTest11",
        evaluate_negative_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#QueryEvaluationTest",
        evaluate_evaluation_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#PositiveUpdateSyntaxTest",
        evaluate_positive_update_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#PositiveUpdateSyntaxTest11",
        evaluate_positive_update_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#NegativeUpdateSyntaxTest",
        evaluate_negative_update_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#NegativeUpdateSyntaxTest11",
        evaluate_negative_update_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#UpdateEvaluationTest",
        evaluate_update_evaluation_test,
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#PositiveJsonResultsSyntaxTest",
        |t| evaluate_positive_result_syntax_test(t, QueryResultsFormat::Json),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#NegativeJsonResultsSyntaxTest",
        |t| evaluate_negative_result_syntax_test(t, QueryResultsFormat::Json),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#PositiveXmlResultsSyntaxTest",
        |t| evaluate_positive_result_syntax_test(t, QueryResultsFormat::Xml),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#NegativeXmlResultsSyntaxTest",
        |t| evaluate_negative_result_syntax_test(t, QueryResultsFormat::Xml),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#NegativeTsvResultsSyntaxTest",
        |t| evaluate_negative_result_syntax_test(t, QueryResultsFormat::Tsv),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#QueryOptimizationTest",
        evaluate_query_optimization_test,
    );
}

fn evaluate_positive_syntax_test(test: &Test) -> Result<()> {
    let query_file = test.action.as_deref().context("No action found")?;
    SparqlParser::new()
        .with_base_iri(query_file)?
        .parse_query(&read_file_to_string(query_file)?)
        .context("Not able to parse")?;
    Ok(())
}

fn evaluate_negative_syntax_test(test: &Test) -> Result<()> {
    let query_file = test.action.as_deref().context("No action found")?;
    ensure!(
        SparqlParser::new()
            .with_base_iri(query_file)?
            .parse_query(&read_file_to_string(query_file)?)
            .is_err(),
        "Oxigraph parses even if it should not."
    );
    Ok(())
}

fn evaluate_positive_result_syntax_test(test: &Test, format: QueryResultsFormat) -> Result<()> {
    let action_file = test.action.as_deref().context("No action found")?;
    let actual_results = StaticQueryResults::from_query_results(
        QueryResultsParser::from_format(format)
            .for_reader(read_file(action_file)?)?
            .into(),
        true,
    )?;
    if let Some(result_file) = test.result.as_deref() {
        let expected_results = StaticQueryResults::from_query_results(
            QueryResultsParser::from_format(format)
                .for_reader(read_file(result_file)?)?
                .into(),
            true,
        )?;
        ensure!(
            are_query_results_isomorphic(&expected_results, &actual_results, false),
            "Not isomorphic results:\n{}\n",
            results_diff(expected_results, actual_results),
        );
    }
    Ok(())
}

fn evaluate_negative_result_syntax_test(test: &Test, format: QueryResultsFormat) -> Result<()> {
    let action_file = test.action.as_deref().context("No action found")?;
    ensure!(
        QueryResultsParser::from_format(format)
            .for_reader(read_file(action_file)?)
            .and_then(|output| {
                if let ReaderQueryResultsParserOutput::Solutions(mut output) = output {
                    output.try_for_each(|solution| solution.map(drop))?;
                }
                Ok(())
            })
            .is_err(),
        "Oxigraph parses even if it should not."
    );
    Ok(())
}

fn evaluate_evaluation_test(test: &Test) -> Result<()> {
    let dataset = load_test_dataset(test)?;
    let query_file = test.query.as_deref().context("No action found")?;
    let query = SparqlParser::new()
        .with_base_iri(query_file)?
        .parse_query(&read_file_to_string(query_file)?)
        .context("Failure to parse query")?;

    let evaluator = register_geosparql(QueryEvaluator::new())
        .with_default_service_handler(StaticServiceHandler::new(&test.service_data)?);

    let expected_results = load_sparql_query_result(test.result.as_ref().unwrap())
        .context("Error constructing expected graph")?;
    let with_order = if let StaticQueryResults::Solutions { ordered, .. } = &expected_results {
        *ordered
    } else {
        false
    };

    for evaluator in [evaluator.clone(), evaluator.without_optimizations()] {
        let actual_results = evaluator.prepare(&query).execute(&dataset)?;
        let actual_results = StaticQueryResults::from_query_results(actual_results, with_order)
            .with_context(|| format!("Error when executing {query}"))?;

        ensure!(
            are_query_results_isomorphic(&expected_results, &actual_results, test.lax_cardinality),
            "Not isomorphic results.\n{}\nParsed query:\n{query}\nData:\n{dataset}\n",
            results_diff(expected_results, actual_results),
        );
    }
    Ok(())
}

fn evaluate_positive_update_syntax_test(test: &Test) -> Result<()> {
    let update_file = test.action.as_deref().context("No action found")?;
    SparqlParser::new()
        .with_base_iri(update_file)?
        .parse_update(&read_file_to_string(update_file)?)
        .context("Not able to parse")?;
    Ok(())
}

fn evaluate_negative_update_syntax_test(test: &Test) -> Result<()> {
    let update_file = test.action.as_deref().context("No action found")?;
    ensure!(
        SparqlParser::new()
            .with_base_iri(update_file)?
            .parse_update(&read_file_to_string(update_file)?)
            .is_err(),
        "Oxigraph parses even if it should not."
    );
    Ok(())
}

fn evaluate_update_evaluation_test(test: &Test) -> Result<()> {
    let store = Store::new()?;
    if let Some(data) = &test.data {
        load_to_store(data, &store, GraphName::DefaultGraph)?;
    }
    for (name, value) in &test.graph_data {
        load_to_store(value, &store, name.clone())?;
    }

    let result_store = Store::new()?;
    if let Some(data) = &test.result {
        load_to_store(data, &result_store, GraphName::DefaultGraph)?;
    }
    for (name, value) in &test.result_graph_data {
        load_to_store(value, &result_store, name.clone())?;
    }

    let update_file = test.update.as_deref().context("No action found")?;
    let update = SparqlParser::new()
        .with_base_iri(update_file)?
        .parse_update(&read_file_to_string(update_file)?)
        .context("Failure to parse update")?;

    SparqlEvaluator::new()
        .for_update(update.clone())
        .on_store(&store)
        .execute()
        .context("Failure to execute update")?;
    let store_dataset: Dataset = store.iter().collect::<Result<_, _>>()?;
    let processor = RdfCanonicalizer::default();
    let store_dataset = processor
        .canonicalize_dataset(store_dataset)?
        .collect::<Dataset>();
    let result_store_dataset: Dataset = result_store.iter().collect::<Result<_, _>>()?;
    let result_store_dataset = processor
        .canonicalize_dataset(result_store_dataset)?
        .collect::<Dataset>();
    ensure!(
        store_dataset == result_store_dataset,
        "Not isomorphic result dataset.\nDiff:\n{}\nParsed update:\n{}\n",
        rdf_diff(result_store_dataset, store_dataset, "quads"),
        update
    );
    Ok(())
}

fn load_sparql_query_result(url: &str) -> Result<StaticQueryResults> {
    if let Some(format) = url
        .rsplit_once('.')
        .and_then(|(_, extension)| QueryResultsFormat::from_extension(extension))
    {
        StaticQueryResults::from_query_results(
            QueryResultsParser::from_format(format)
                .for_reader(read_file(url)?)?
                .into(),
            false,
        )
    } else {
        StaticQueryResults::from_graph(load_graph(url, guess_rdf_format(url)?, false)?)
    }
}

#[derive(Clone)]
struct StaticServiceHandler {
    services: Arc<HashMap<NamedNode, Dataset>>,
}

impl StaticServiceHandler {
    fn new(services: &[(OxString, OxString)]) -> Result<Self> {
        Ok(Self {
            services: Arc::new(
                services
                    .iter()
                    .map(|(name, data)| {
                        let name = NamedNode::new(name.clone())?;
                        let dataset = load_dataset(data, guess_rdf_format(data)?, false, false)?;
                        Ok((name, dataset))
                    })
                    .collect::<Result<_>>()?,
            ),
        })
    }
}

impl DefaultServiceHandler for StaticServiceHandler {
    type Error = QueryEvaluationError;

    fn handle(
        &self,
        service_name: &NamedNode,
        expression: &QueryExpression,
        base_iri: Option<&Iri<OxString>>,
    ) -> Result<QuerySolutionIter<'static>, QueryEvaluationError> {
        let dataset = self.services.get(service_name).ok_or_else(|| {
            QueryEvaluationError::Service(Box::new(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Service {service_name} not found"),
            )))
        })?;

        let evaluator =
            register_geosparql(QueryEvaluator::new()).with_default_service_handler(self.clone());
        let QueryResults::Solutions(iter) = evaluator
            .prepare(
                &SelectQuery {
                    dataset: None,
                    expression: expression.clone(),
                    base_iri: base_iri.cloned(),
                }
                .into(),
            )
            .execute(dataset)?
        else {
            return Err(QueryEvaluationError::Service(Box::new(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expecting solutions",
            ))));
        };
        Ok(QuerySolutionIter::new(
            iter.variables().into(),
            iter.collect::<Vec<_>>(),
        ))
    }
}

fn to_graph(result: QueryResults<'_>, with_order: bool) -> Result<Graph> {
    Ok(match result {
        QueryResults::Graph(graph) => graph.collect::<Result<Graph, _>>()?,
        QueryResults::Boolean(value) => {
            let mut graph = Graph::new();
            let result_set = BlankNode::default();
            graph.insert(Triple::new(result_set.clone(), rdf::TYPE, rs::RESULT_SET));
            graph.insert(Triple::new(result_set, rs::BOOLEAN, Literal::from(value)));
            graph
        }
        QueryResults::Solutions(solutions) => {
            let mut graph = Graph::new();
            let result_set = BlankNode::default();
            graph.insert(Triple::new(result_set.clone(), rdf::TYPE, rs::RESULT_SET));
            for variable in solutions.variables() {
                graph.insert(Triple::new(
                    result_set.clone(),
                    rs::RESULT_VARIABLE,
                    Literal::from(variable.clone().into_string()),
                ));
            }
            for (i, solution) in solutions.enumerate() {
                let solution = solution?;
                let solution_id = BlankNode::default();
                graph.insert(Triple::new(
                    result_set.clone(),
                    rs::SOLUTION,
                    solution_id.clone(),
                ));
                for (variable, value) in &solution {
                    let binding = BlankNode::default();
                    graph.insert(Triple::new(
                        solution_id.clone(),
                        rs::BINDING,
                        binding.clone(),
                    ));
                    graph.insert(Triple::new(binding.clone(), rs::VALUE, value.clone()));
                    graph.insert(Triple::new(
                        binding,
                        rs::VARIABLE,
                        Literal::from(variable.clone().into_string()),
                    ));
                }
                if with_order {
                    graph.insert(Triple::new(
                        solution_id,
                        rs::INDEX,
                        Literal::from((i + 1) as i128),
                    ));
                }
            }
            graph
        }
    })
}

fn are_query_results_isomorphic(
    expected: &StaticQueryResults,
    actual: &StaticQueryResults,
    lax_cardinality: bool,
) -> bool {
    match (expected, actual) {
        (
            StaticQueryResults::Solutions {
                variables: expected_variables,
                solutions: expected_solutions,
                ordered,
            },
            StaticQueryResults::Solutions {
                variables: actual_variables,
                solutions: actual_solutions,
                ..
            },
        ) => {
            expected_variables == actual_variables
                && (lax_cardinality || expected_solutions.len() == actual_solutions.len())
                && if *ordered {
                    expected_solutions.iter().zip(actual_solutions).all(
                        |(expected_solution, actual_solution)| {
                            compare_solutions(expected_solution, actual_solution)
                        },
                    )
                } else if lax_cardinality {
                    expected_solutions.iter().all(|expected_solution| {
                        actual_solutions.iter().any(|actual_solution| {
                            compare_solutions(expected_solution, actual_solution)
                        })
                    }) && actual_solutions.iter().all(|expected_solution| {
                        expected_solutions.iter().any(|actual_solution| {
                            compare_solutions(expected_solution, actual_solution)
                        })
                    })
                } else {
                    let mut unmatched = actual_solutions.iter().collect::<Vec<_>>();
                    expected_solutions.iter().all(|expected_solution| {
                        let Some(index) = unmatched.iter().position(|actual_solution| {
                            // Checking both directions makes blank node renaming bijective.
                            compare_solutions(expected_solution, actual_solution)
                                && compare_solutions(actual_solution, expected_solution)
                        }) else {
                            return false;
                        };
                        unmatched.swap_remove(index);
                        true
                    })
                }
        }
        (StaticQueryResults::Boolean(expected), StaticQueryResults::Boolean(actual)) => {
            expected == actual
        }
        (StaticQueryResults::Graph(expected), StaticQueryResults::Graph(actual)) => {
            expected == actual
        }
        _ => false,
    }
}

fn compare_solutions(expected: &[(Variable, Term)], actual: &[(Variable, Term)]) -> bool {
    let mut bnode_map = HashMap::new();
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(
            move |((expected_variable, expected_value), (actual_variable, actual_value))| {
                expected_variable == actual_variable
                    && compare_terms(expected_value, actual_value, &mut bnode_map)
            },
        )
}

fn compare_terms<'a>(
    expected: &'a Term,
    actual: &'a Term,
    bnode_map: &mut HashMap<&'a BlankNode, &'a BlankNode>,
) -> bool {
    match (expected, actual) {
        (Term::BlankNode(expected), Term::BlankNode(actual)) => {
            expected == *bnode_map.entry(actual).or_insert(expected)
        }
        #[cfg(feature = "rdf-12")]
        (Term::Triple(expected), Term::Triple(actual)) => {
            let subjects_match = if let (
                NamedOrBlankNode::BlankNode(expected),
                NamedOrBlankNode::BlankNode(actual),
            ) = (&expected.subject, &actual.subject)
            {
                expected == *bnode_map.entry(actual).or_insert(expected)
            } else {
                expected.subject == actual.subject
            };
            subjects_match
                && expected.predicate == actual.predicate
                && compare_terms(&expected.object, &actual.object, bnode_map)
        }
        (expected, actual) => expected == actual,
    }
}

enum StaticQueryResults {
    Graph(Box<Graph>),
    Solutions {
        variables: Vec<Variable>,
        solutions: Vec<Vec<(Variable, Term)>>,
        ordered: bool,
    },
    Boolean(bool),
}

impl StaticQueryResults {
    fn from_query_results(results: QueryResults<'_>, with_order: bool) -> Result<Self> {
        Self::from_graph(to_graph(results, with_order)?)
    }

    fn from_graph(graph: Graph) -> Result<Self> {
        // Hack to normalize literals
        let store = Store::new()?;
        store.extend(
            graph
                .into_iter()
                .map(|triple| triple.in_graph(GraphName::DefaultGraph)),
        )?;
        let graph = store
            .iter()
            .map(|q| Ok(Triple::from(q?)))
            .collect::<Result<Graph>>()?;

        if let Some(result_set) =
            graph.subject_for_predicate_object(&rdf::TYPE, &rs::RESULT_SET.into())
        {
            if let Some(bool) = graph.object_for_subject_predicate(&result_set, &rs::BOOLEAN) {
                // Boolean query
                Ok(Self::Boolean(bool == Literal::from(true)))
            } else {
                // Regular query
                let mut variables: Vec<Variable> = graph
                    .objects_for_subject_predicate(&result_set, &rs::RESULT_VARIABLE)
                    .map(|object| {
                        let Term::Literal(l) = object else {
                            bail!("Invalid rs:resultVariable: {object}")
                        };
                        Ok(Variable::new_unchecked(l.into_value()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                variables.sort();

                let mut solutions = graph
                    .objects_for_subject_predicate(&result_set, &rs::SOLUTION)
                    .map(|object| {
                        let Term::BlankNode(solution) = object else {
                            bail!("Invalid rs:solution: {object}")
                        };
                        let solution = solution.into();
                        let mut bindings = graph
                            .objects_for_subject_predicate(&solution, &rs::BINDING)
                            .map(|object| {
                                let Term::BlankNode(binding) = object else {
                                    bail!("Invalid rs:binding: {object}")
                                };
                                let binding: NamedOrBlankNode = binding.into();
                                let (Some(Term::Literal(variable)), Some(value)) = (
                                    graph.object_for_subject_predicate(&binding, &rs::VARIABLE),
                                    graph.object_for_subject_predicate(&binding, &rs::VALUE),
                                ) else {
                                    bail!("Invalid rs:binding: {binding}")
                                };
                                Ok((Variable::new_unchecked(variable.into_value()), value))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                        let index = graph
                            .object_for_subject_predicate(&solution, &rs::INDEX)
                            .map(|object| {
                                let Term::Literal(l) = object else {
                                    bail!("Invalid rs:index: {object}")
                                };
                                Ok(u64::from_str(l.value())?)
                            })
                            .transpose()?;
                        Ok((bindings, index))
                    })
                    .collect::<Result<Vec<_>>>()?;
                solutions.sort_by_key(|(_, index)| *index);

                let ordered = solutions.iter().all(|(_, index)| index.is_some());

                Ok(Self::Solutions {
                    variables,
                    solutions: solutions
                        .into_iter()
                        .map(|(solution, _)| solution)
                        .collect(),
                    ordered,
                })
            }
        } else {
            let processor = RdfCanonicalizer::default();
            let graph = processor.canonicalize_graph(graph)?.collect::<Graph>();
            Ok(Self::Graph(Box::new(graph)))
        }
    }
}

fn results_diff(expected: StaticQueryResults, actual: StaticQueryResults) -> String {
    match expected {
        StaticQueryResults::Solutions {
            variables: expected_variables,
            solutions: expected_solutions,
            ordered,
        } => match actual {
            StaticQueryResults::Solutions {
                variables: actual_variables,
                solutions: actual_solutions,
                ..
            } => {
                let mut out = String::new();
                if expected_variables != actual_variables {
                    write!(
                        &mut out,
                        "Variables diff:\n{}",
                        format_diff(
                            &expected_variables
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("\n"),
                            &actual_variables
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("\n"),
                            "variables",
                        )
                    )
                    .unwrap();
                }
                write!(
                    &mut out,
                    "Solutions diff:\n{}",
                    format_diff(
                        &solutions_to_string(expected_solutions, ordered),
                        &solutions_to_string(actual_solutions, ordered),
                        "solutions",
                    )
                )
                .unwrap();
                out
            }
            StaticQueryResults::Boolean(actual) => {
                format!("Expecting solutions but found the boolean {actual}")
            }
            StaticQueryResults::Graph(actual) => {
                format!("Expecting solutions but found the graph:\n{actual}")
            }
        },
        StaticQueryResults::Graph(expected) => match actual {
            StaticQueryResults::Solutions { .. } => "Expecting a graph but found solutions".into(),
            StaticQueryResults::Boolean(actual) => {
                format!("Expecting a graph but found the boolean {actual}")
            }
            StaticQueryResults::Graph(actual) => rdf_diff(*expected, *actual, "triples"),
        },
        StaticQueryResults::Boolean(expected) => match actual {
            StaticQueryResults::Solutions { .. } => {
                "Expecting a boolean but found solutions".into()
            }
            StaticQueryResults::Boolean(actual) => {
                format!("Expecting {expected} but found {actual}")
            }
            StaticQueryResults::Graph(actual) => {
                format!("Expecting solutions but found the graph:\n{actual}")
            }
        },
    }
}

fn solutions_to_string(solutions: Vec<Vec<(Variable, Term)>>, ordered: bool) -> String {
    let mut lines = solutions
        .into_iter()
        .map(|mut s| {
            let mut out = String::new();
            out.write_str("{").unwrap();
            s.sort_unstable_by(|(v1, _), (v2, _)| v1.cmp(v2));
            for (variable, value) in s {
                write!(&mut out, "{variable} = {value} ").unwrap();
            }
            out.write_str("}").unwrap();
            out
        })
        .collect::<Vec<_>>();
    if !ordered {
        lines.sort_unstable();
    }
    lines.join("\n")
}

fn load_to_store(url: &str, store: &Store, to_graph_name: impl Into<GraphName>) -> Result<()> {
    store.load_from_reader(
        RdfParser::from_format(guess_rdf_format(url)?)
            .with_base_iri(url)?
            .with_default_graph(to_graph_name),
        read_file(url)?,
    )?;
    Ok(())
}

fn load_test_dataset(test: &Test) -> Result<Dataset> {
    let mut dataset = Dataset::new();
    if let Some(data) = &test.data {
        load_to_dataset(data, &mut dataset, GraphName::DefaultGraph)?;
    }
    for (name, value) in &test.graph_data {
        load_to_dataset(value, &mut dataset, name.clone())?;
    }
    Ok(dataset)
}

fn load_to_dataset(
    url: &str,
    dataset: &mut Dataset,
    to_graph_name: impl Into<GraphName>,
) -> Result<()> {
    for quad in RdfParser::from_format(guess_rdf_format(url)?)
        .with_base_iri(url)?
        .with_default_graph(to_graph_name)
        .rename_blank_nodes()
        .for_reader(read_file(url)?)
    {
        dataset.insert(quad?);
    }
    Ok(())
}

fn evaluate_query_optimization_test(test: &Test) -> Result<()> {
    let action = test
        .action
        .as_deref()
        .or(test.query.as_deref())
        .context("No action found")?;
    let Query::Select(SelectQuery {
        expression: pattern,
        ..
    }) = SparqlParser::new()
        .with_base_iri(action)?
        .parse_query(&read_file_to_string(action)?)?
    else {
        bail!("Only SELECT queries are supported in query sparql-optimization tests")
    };
    let pattern = (&pattern).into();
    let actual = (&if test.data.is_none() && test.graph_data.is_empty() {
        Optimizer::optimize_query_expression(pattern)
    } else {
        let dataset = load_test_dataset(test)?;
        Optimizer::optimize_query_expression_with(pattern, &DatasetStatistics(&dataset))
    })
        .into();
    let result = test.result.as_ref().context("No tests result found")?;
    let Query::Select(SelectQuery {
        expression: expected,
        ..
    }) = SparqlParser::new()
        .with_base_iri(result)?
        .parse_query(&read_file_to_string(result)?)?
    else {
        bail!("Only SELECT queries are supported in query sparql-optimization tests")
    };
    ensure!(
        expected == actual,
        "Not equal queries.\nDiff:\n{}\n",
        format_diff(
            &SelectQuery {
                expression: expected,
                dataset: None,
                base_iri: None
            }
            .to_sse(),
            &SelectQuery {
                expression: actual,
                dataset: None,
                base_iri: None
            }
            .to_sse(),
            "query"
        )
    );
    Ok(())
}

struct DatasetStatistics<'a>(&'a Dataset);

impl DatasetStatistics<'_> {
    fn quads(
        &self,
        subject: Option<&NamedOrBlankNode>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> impl Iterator<Item = Quad> {
        let named_graphs_only = graph_name.is_none();
        self.0
            .quads_for_pattern(subject, predicate, object, graph_name)
            .filter(move |quad| !named_graphs_only || !quad.graph_name.is_default_graph())
    }
}

impl Statistics for DatasetStatistics<'_> {
    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        let subject = match subject {
            Some(Term::NamedNode(node)) => Some(node.clone().into()),
            Some(Term::BlankNode(node)) => Some(node.clone().into()),
            Some(_) => return Precision::Exact(0),
            None => None,
        };
        Precision::Exact(
            self.quads(subject.as_ref(), predicate, object, graph_name)
                .count()
                .try_into()
                .unwrap(),
        )
    }

    fn distinct_subject_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        Precision::Exact(
            self.quads(None, predicate, None, graph_name)
                .map(|quad| quad.subject)
                .collect::<HashSet<_>>()
                .len()
                .try_into()
                .unwrap(),
        )
    }

    fn distinct_object_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        Precision::Exact(
            self.quads(None, predicate, None, graph_name)
                .map(|quad| quad.object)
                .collect::<HashSet<_>>()
                .len()
                .try_into()
                .unwrap(),
        )
    }

    fn distinct_predicate_count(&self, graph_name: Option<&GraphName>) -> Precision<u64> {
        Precision::Exact(
            self.quads(None, None, None, graph_name)
                .map(|quad| quad.predicate)
                .collect::<HashSet<_>>()
                .len()
                .try_into()
                .unwrap(),
        )
    }

    fn named_graph_count(&self) -> Precision<u64> {
        Precision::Exact(
            self.quads(None, None, None, None)
                .map(|quad| quad.graph_name)
                .collect::<HashSet<_>>()
                .len()
                .try_into()
                .unwrap(),
        )
    }
}
