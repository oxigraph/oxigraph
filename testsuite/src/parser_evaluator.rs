use crate::evaluator::TestEvaluator;
use crate::files::{guess_rdf_format, load_dataset, load_n3, read_file, read_file_to_string};
use crate::manifest::Test;
use crate::report::{format_diff, rdf_diff};
use crate::vocab::jld;
use anyhow::{Context, Result, bail, ensure};
use json_event_parser::{JsonEvent, SliceJsonParser};
use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{BlankNode, Dataset, Quad, Term};
use oxjsonld::{
    JsonLdParser, JsonLdProcessingMode, JsonLdProfile, JsonLdProfileSet, JsonLdRemoteDocument,
    JsonLdSerializer, JsonLdSyntaxError,
};
use oxrdfcanon::RdfCanonicalizer;
use oxstr::OxString;
use oxttl::n3::{N3Quad, N3Term};
use std::collections::HashMap;
use std::fmt::Write;
use std::io;

pub fn register_parser_tests(evaluator: &mut TestEvaluator) {
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestNTriplesPositiveSyntax",
        |t| evaluate_positive_syntax_test(t, RdfFormat::NTriples),
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestNQuadsPositiveSyntax",
        |t| evaluate_positive_syntax_test(t, RdfFormat::NQuads),
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestTurtlePositiveSyntax",
        |t| evaluate_positive_syntax_test(t, RdfFormat::Turtle),
    );
    evaluator.register("http://www.w3.org/ns/rdftest#TestTrigPositiveSyntax", |t| {
        evaluate_positive_syntax_test(t, RdfFormat::TriG)
    });
    evaluator.register(
        "https://w3c.github.io/N3/tests/test.n3#TestN3PositiveSyntax",
        evaluate_positive_n3_syntax_test,
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestNTriplesNegativeSyntax",
        |t| evaluate_negative_syntax_test(t, RdfFormat::NTriples),
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestNQuadsNegativeSyntax",
        |t| evaluate_negative_syntax_test(t, RdfFormat::NQuads),
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestTurtleNegativeSyntax",
        |t| evaluate_negative_syntax_test(t, RdfFormat::Turtle),
    );
    evaluator.register("http://www.w3.org/ns/rdftest#TestTrigNegativeSyntax", |t| {
        evaluate_negative_syntax_test(t, RdfFormat::TriG)
    });
    evaluator.register("http://www.w3.org/ns/rdftest#TestXMLNegativeSyntax", |t| {
        evaluate_negative_syntax_test(t, RdfFormat::RdfXml)
    });
    evaluator.register(
        "https://w3c.github.io/N3/tests/test.n3#TestN3NegativeSyntax",
        evaluate_negative_n3_syntax_test,
    );
    evaluator.register("http://www.w3.org/ns/rdftest#TestTurtleEval", |t| {
        evaluate_eval_test(t, RdfFormat::Turtle, false, false)
    });
    evaluator.register("http://www.w3.org/ns/rdftest#TestTrigEval", |t| {
        evaluate_eval_test(t, RdfFormat::TriG, false, false)
    });
    evaluator.register("http://www.w3.org/ns/rdftest#TestXMLEval", |t| {
        evaluate_eval_test(t, RdfFormat::RdfXml, false, false)
    });
    evaluator.register("https://w3c.github.io/N3/tests/test.n3#TestN3Eval", |t| {
        evaluate_n3_eval_test(t, false)
    });
    evaluator.register("http://www.w3.org/ns/rdftest#TestTurtleNegativeEval", |t| {
        evaluate_negative_syntax_test(t, RdfFormat::Turtle)
    });
    evaluator.register(
        "https://w3c.github.io/json-ld-api/tests/vocab#FromRDFTest",
        evaluate_jsonld_from_rdf_test,
    );
    evaluator.register(
        "https://w3c.github.io/json-ld-api/tests/vocab#ToRDFTest",
        evaluate_jsonld_to_rdf_test,
    );
    evaluator.register(
        "http://www.w3.org/ns/rdftest#TestNTriplesPositiveC14N",
        |t| evaluate_positive_c14n_test(t, RdfFormat::NTriples),
    );
    evaluator.register("http://www.w3.org/ns/rdftest#TestNQuadsPositiveC14N", |t| {
        evaluate_positive_c14n_test(t, RdfFormat::NQuads)
    });
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestNTripleRecovery",
        |t| evaluate_eval_test(t, RdfFormat::NTriples, true, false),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestNQuadRecovery",
        |t| evaluate_eval_test(t, RdfFormat::NQuads, true, false),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestTurtleRecovery",
        |t| evaluate_eval_test(t, RdfFormat::Turtle, true, false),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestTriGRecovery",
        |t| evaluate_eval_test(t, RdfFormat::TriG, true, false),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestN3Recovery",
        |t| evaluate_n3_eval_test(t, true),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestUncheckedTurtle",
        |t| evaluate_eval_test(t, RdfFormat::Turtle, true, true),
    );
    evaluator.register(
        "https://github.com/oxigraph/oxigraph/tests#TestUncheckedJsonLd",
        |t| {
            evaluate_eval_test(
                t,
                RdfFormat::JsonLd {
                    profile: JsonLdProfileSet::empty(),
                },
                false,
                true,
            )
        },
    );
}

fn evaluate_positive_syntax_test(test: &Test, format: RdfFormat) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    load_dataset(action, format, false, false).context("Parse error")?;
    Ok(())
}

fn evaluate_positive_n3_syntax_test(test: &Test) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    load_n3(action, false).context("Parse error")?;
    Ok(())
}

fn evaluate_negative_syntax_test(test: &Test, format: RdfFormat) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    let Err(error) = load_dataset(action, format, false, false) else {
        bail!("File parsed without errors even if it should not");
    };
    // We ensure we do not fail because of an I/O error but a syntax one
    for parent_error in error.chain() {
        if parent_error.is::<io::Error>() {
            return Err(error);
        }
    }
    if let Some(result) = &test.result {
        let expected = read_file_to_string(result)?;
        ensure!(
            expected == error.to_string(),
            "Not expected error message:\n{}",
            format_diff(&expected, &error.to_string(), "message")
        );
    }
    Ok(())
}

fn evaluate_negative_n3_syntax_test(test: &Test) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    ensure!(
        load_n3(action, false).is_err(),
        "File parsed without errors even if it should not"
    );
    Ok(())
}

fn evaluate_eval_test(
    test: &Test,
    format: RdfFormat,
    ignore_errors: bool,
    lenient: bool,
) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    let actual_dataset = load_dataset(action, format, ignore_errors, lenient)
        .with_context(|| format!("Parse error on file {action}"))?;
    let processor = RdfCanonicalizer::default();
    let actual_dataset = processor
        .canonicalize_dataset(actual_dataset)?
        .collect::<Dataset>();
    let results = test.result.as_ref().context("No tests result found")?;
    let expected_dataset = load_dataset(results, guess_rdf_format(results)?, false, lenient)
        .with_context(|| format!("Parse error on file {results}"))?;
    let expected_dataset = processor
        .canonicalize_dataset(expected_dataset)?
        .collect::<Dataset>();
    ensure!(
        expected_dataset == actual_dataset,
        "The two files are not isomorphic. Diff:\n{}",
        rdf_diff(expected_dataset, actual_dataset, "quads")
    );
    Ok(())
}

fn evaluate_jsonld_to_rdf_test(test: &Test) -> Result<()> {
    let mut profile = JsonLdProfileSet::empty();
    if test.kinds.contains(&jld::STREAM_TEST) {
        profile |= JsonLdProfile::Streaming;
    }
    let mut processing_mode = JsonLdProcessingMode::JsonLd1_1;
    if let Some(opt) = test.option.get(&jld::PROCESSING_MODE) {
        let Term::Literal(opt) = opt else {
            bail!("The processingMode must be a literal");
        };
        let Some(opt) = JsonLdProcessingMode::from_id(opt.value()) else {
            bail!("The processingMode '{}' is not supported", opt.value());
        };
        processing_mode = opt;
    }
    let base_url = test.option.get(&jld::BASE).and_then(|t| {
        if let Term::NamedNode(i) = t {
            Some(i.as_str())
        } else {
            None
        }
    });
    if test.kinds.contains(&jld::POSITIVE_EVALUATION_TEST) {
        let action = test.action.as_deref().context("No action found")?;
        let actual_dataset = parse_json_ld(action, profile, processing_mode, base_url)?
            .with_context(|| format!("Parse error on file {action}"))?;
        let processor = RdfCanonicalizer::default();
        let actual_dataset = processor
            .canonicalize_dataset(actual_dataset)?
            .collect::<Dataset>();
        let results = test.result.as_ref().context("No tests result found")?;
        let expected_dataset = load_dataset(results, guess_rdf_format(results)?, false, false)
            .with_context(|| format!("Parse error on file {results}"))?;
        let expected_dataset = processor
            .canonicalize_dataset(expected_dataset)?
            .collect::<Dataset>();
        ensure!(
            expected_dataset == actual_dataset,
            "The two files are not isomorphic. Diff:\n{}",
            rdf_diff(expected_dataset, actual_dataset, "quads")
        );
        Ok(())
    } else if test.kinds.contains(&jld::NEGATIVE_EVALUATION_TEST) {
        let action = test.action.as_deref().context("No action found")?;
        let result = parse_json_ld(action, profile, processing_mode, base_url)?;
        ensure!(
            result.is_err(),
            "Properly parsed file even if it should not"
        );
        let actual_error = result.unwrap_err();
        let actual_error_code = actual_error.code().map(|c| c.to_string());
        ensure!(
            test.result.as_deref() == actual_error_code.as_deref(),
            "Different error code, found {:?} with message '{}' instead of {:?}",
            actual_error_code,
            actual_error,
            test.result,
        );
        Ok(())
    } else if test.kinds.contains(&jld::POSITIVE_SYNTAX_TEST) {
        let action = test.action.as_deref().context("No action found")?;
        parse_json_ld(action, profile, processing_mode, base_url)?
            .with_context(|| format!("Parse error on file {action}"))?;
        Ok(())
    } else {
        bail!("Unknown JSON-LD test type: {:?}", test.kinds);
    }
}

fn evaluate_jsonld_from_rdf_test(test: &Test) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    let mut parser =
        RdfParser::from_format(guess_rdf_format(action)?).for_reader(read_file(action)?);
    // Read through the prelude so RDF fixtures can configure the JSON-LD writer.
    let first = parser.next();
    let mut serializer = JsonLdSerializer::new();
    if let Some(base_iri) = parser.base_iri() {
        serializer = serializer.with_base_iri(base_iri)?;
    }
    for (prefix, iri) in parser.prefixes() {
        serializer = serializer.with_prefix(prefix, iri)?;
    }
    let mut serializer = serializer.for_writer(Vec::new());
    for quad in first.into_iter().chain(parser) {
        let quad = quad?;
        serializer.serialize_quad(&quad)?;
    }
    let actual_json = String::from_utf8(serializer.finish()?)?;

    let result = test.result.as_ref().context("No tests result found")?;
    let expected_json = read_file_to_string(result)?;

    ensure!(
        are_json_equals(&expected_json, &actual_json)?,
        "Expected JSON:\n{expected_json}\nActual JSON:\n{actual_json}"
    );

    Ok(())
}

fn evaluate_n3_eval_test(test: &Test, ignore_errors: bool) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    let actual_dataset = n3_to_dataset(
        load_n3(action, ignore_errors).with_context(|| format!("Parse error on file {action}"))?,
    );
    let processor = RdfCanonicalizer::default();
    let actual_dataset = processor
        .canonicalize_dataset(actual_dataset)?
        .collect::<Dataset>();
    let results = test.result.as_ref().context("No tests result found")?;
    let expected_dataset = n3_to_dataset(
        load_n3(results, false).with_context(|| format!("Parse error on file {results}"))?,
    );
    let expected_dataset = processor
        .canonicalize_dataset(expected_dataset)?
        .collect::<Dataset>();
    ensure!(
        expected_dataset == actual_dataset,
        "The two files are not isomorphic. Diff:\n{}",
        rdf_diff(expected_dataset, actual_dataset, "quads")
    );
    Ok(())
}

fn evaluate_positive_c14n_test(test: &Test, format: RdfFormat) -> Result<()> {
    let action = test.action.as_deref().context("No action found")?;
    // We avoid using Dataset struct to avoid reordering quads
    let mut actual = String::new();
    for q in RdfParser::from_format(format).for_reader(read_file(action)?) {
        writeln!(actual, "{} .", q?)?;
    }
    let results = test.result.as_ref().context("No tests result found")?;
    let expected =
        read_file_to_string(results).with_context(|| format!("Read error on file {results}"))?;
    ensure!(
        expected == actual,
        "The two files are not equal. Diff:\n{}",
        format_diff(&expected, &actual, "c14n")
    );
    Ok(())
}

fn n3_to_dataset(quads: Vec<N3Quad>) -> Dataset {
    quads
        .into_iter()
        .filter_map(|q| {
            Some(Quad {
                subject: match q.subject {
                    N3Term::NamedNode(n) => n.into(),
                    N3Term::BlankNode(n) => n.into(),
                    N3Term::Literal(_) => return None,
                    #[cfg(feature = "rdf-12")]
                    N3Term::Triple(_) => return None,
                    N3Term::Variable(v) => BlankNode::new_unchecked(v.into_string()).into(),
                },
                predicate: match q.predicate {
                    N3Term::NamedNode(n) => n,
                    _ => return None,
                },
                object: match q.object {
                    N3Term::NamedNode(n) => n.into(),
                    N3Term::BlankNode(n) => n.into(),
                    #[cfg(feature = "rdf-12")]
                    N3Term::Triple(n) => n.into(),
                    N3Term::Literal(n) => n.into(),
                    N3Term::Variable(v) => BlankNode::new_unchecked(v.into_string()).into(),
                },
                graph_name: q.graph_name,
            })
        })
        .collect()
}

fn parse_json_ld(
    url: &str,
    profile: JsonLdProfileSet,
    processing_mode: JsonLdProcessingMode,
    base_url: Option<&str>,
) -> Result<Result<Dataset, JsonLdSyntaxError>> {
    Ok(JsonLdParser::new()
        .with_profile(profile)
        .with_processing_mode(processing_mode)
        .with_base_iri(base_url.unwrap_or(url))?
        .for_slice(&read_file_to_string(url)?)
        .with_load_document_callback(|url, _| {
            Ok(JsonLdRemoteDocument {
                document: read_file_to_string(url)?.into(),
                document_url: OxString::new_owned(url),
            })
        })
        .collect())
}

fn are_json_equals(left: &str, right: &str) -> Result<bool> {
    #[derive(Eq, PartialEq)]
    enum JsonNode {
        Null,
        Boolean(bool),
        String(String),
        Number(String),
        Object(HashMap<String, JsonNode>),
        Array(Vec<JsonNode>),
    }

    fn json_to_node(data: &str) -> Result<JsonNode> {
        let mut stack = Vec::new();
        let mut current_keys = Vec::new();
        for event in SliceJsonParser::new(data.as_bytes()) {
            if let Some(node) = match event? {
                JsonEvent::String(s) => Some(JsonNode::String(s.into())),
                JsonEvent::Number(n) => Some(JsonNode::Number(n.into())),
                JsonEvent::Boolean(b) => Some(JsonNode::Boolean(b)),
                JsonEvent::Null => Some(JsonNode::Null),
                JsonEvent::StartArray => {
                    stack.push(JsonNode::Array(Vec::new()));
                    None
                }
                JsonEvent::EndArray | JsonEvent::EndObject => stack.pop(),
                JsonEvent::StartObject => {
                    stack.push(JsonNode::Object(HashMap::new()));
                    None
                }
                JsonEvent::ObjectKey(key) => {
                    current_keys.push(key.into());
                    None
                }
            } {
                match stack.pop() {
                    Some(JsonNode::Array(mut l)) => {
                        l.push(node);
                        stack.push(JsonNode::Array(l));
                    }
                    Some(JsonNode::Object(mut o)) => {
                        if let Some(k) = current_keys.pop() {
                            o.insert(k, node);
                        }
                        stack.push(JsonNode::Object(o))
                    }
                    Some(_) => unreachable!(),
                    None => return Ok(node),
                }
            }
        }
        bail!("Missing JSON value")
    }

    Ok(json_to_node(left)? == json_to_node(right)?)
}
