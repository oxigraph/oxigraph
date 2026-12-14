#![cfg(test)]
#![expect(clippy::panic, clippy::unwrap_used)]

use oxrdf::{GraphName, NamedOrBlankNode, Quad, Term, Triple};
use oxttl::{NQuadsParser, NTriplesParser, QuadSink, QuadSinkError};
use std::io::{self, Read};

/// Builds a textual representation of the terms and checks it matches the owned output.
#[derive(Default)]
struct Recorder {
    quads: Vec<String>,
    fail_on_quad: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
struct StopError;

impl std::fmt::Display for StopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stop")
    }
}

impl std::error::Error for StopError {}

impl QuadSink for Recorder {
    type Subject = String;
    type Predicate = String;
    type Object = String;
    type GraphName = String;
    type Error = StopError;

    fn named_node_subject(&mut self, iri: &str) -> Result<String, StopError> {
        Ok(format!("<{iri}>"))
    }

    fn blank_node_subject(&mut self, id: &str) -> Result<String, StopError> {
        Ok(format!("_:{id}"))
    }

    fn predicate(&mut self, iri: &str) -> Result<String, StopError> {
        Ok(format!("<{iri}>"))
    }

    fn named_node_object(&mut self, iri: &str) -> Result<String, StopError> {
        Ok(format!("<{iri}>"))
    }

    fn blank_node_object(&mut self, id: &str) -> Result<String, StopError> {
        Ok(format!("_:{id}"))
    }

    fn simple_literal(&mut self, value: &str) -> Result<String, StopError> {
        Ok(format!("{value:?}"))
    }

    fn language_tagged_literal(
        &mut self,
        value: &str,
        language: &str,
        direction: Option<&str>,
    ) -> Result<String, StopError> {
        Ok(if let Some(direction) = direction {
            format!("{value:?}@{language}--{direction}")
        } else {
            format!("{value:?}@{language}")
        })
    }

    fn typed_literal(&mut self, value: &str, datatype: &str) -> Result<String, StopError> {
        Ok(format!("{value:?}^^<{datatype}>"))
    }

    fn triple_term(
        &mut self,
        subject: String,
        predicate: String,
        object: String,
    ) -> Result<String, StopError> {
        Ok(format!("<<( {subject} {predicate} {object} )>>"))
    }

    fn named_node_graph_name(&mut self, iri: &str) -> Result<String, StopError> {
        Ok(format!("<{iri}>"))
    }

    fn blank_node_graph_name(&mut self, id: &str) -> Result<String, StopError> {
        Ok(format!("_:{id}"))
    }

    fn quad(
        &mut self,
        subject: String,
        predicate: String,
        object: String,
        graph_name: Option<String>,
    ) -> Result<(), StopError> {
        if self.fail_on_quad == Some(self.quads.len()) {
            return Err(StopError);
        }
        self.quads.push(if let Some(g) = graph_name {
            format!("{subject} {predicate} {object} {g}")
        } else {
            format!("{subject} {predicate} {object}")
        });
        Ok(())
    }
}

fn term_to_string(term: &Term) -> String {
    match term {
        Term::NamedNode(n) => n.to_string(),
        Term::BlankNode(n) => n.to_string(),
        Term::Literal(l) => {
            #[cfg(feature = "rdf-12")]
            if let Some(direction) = l.direction() {
                return format!("{:?}@{}--{direction}", l.value(), l.language().unwrap());
            }
            if let Some(language) = l.language() {
                format!("{:?}@{language}", l.value())
            } else if *l.datatype() == oxrdf::vocab::xsd::STRING {
                format!("{:?}", l.value())
            } else {
                format!("{:?}^^{}", l.value(), l.datatype())
            }
        }
        #[cfg(feature = "rdf-12")]
        Term::Triple(t) => format!("<<( {} )>>", triple_to_string(t)),
    }
}

fn triple_to_string(t: &Triple) -> String {
    let subject = match &t.subject {
        NamedOrBlankNode::NamedNode(n) => n.to_string(),
        NamedOrBlankNode::BlankNode(n) => n.to_string(),
    };
    format!("{subject} {} {}", t.predicate, term_to_string(&t.object))
}

fn quad_to_string(q: &Quad) -> String {
    let triple = triple_to_string(&Triple::new(
        q.subject.clone(),
        q.predicate.clone(),
        q.object.clone(),
    ));
    match &q.graph_name {
        GraphName::DefaultGraph => triple,
        g => format!("{triple} {g}"),
    }
}

/// Reader returning one byte at a time to exercise buffer refills.
struct OneByteReader<'a>(&'a [u8]);

impl Read for OneByteReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some((first, rest)) = self.0.split_first() else {
            return Ok(0);
        };
        let Some(target) = buf.first_mut() else {
            return Ok(0);
        };
        *target = *first;
        self.0 = rest;
        Ok(1)
    }
}

const NQUADS: &str = r#"<http://example.com/s> <http://example.com/p> <http://example.com/o> .
_:b1 <http://example.com/p> "foo\n\u00E9\U0001F600" <http://example.com/g> .
<http://example.com/s> <http://example.com/p> "bar"@EN-us _:g .
<http://example.com/s> <http://example.com/p> "1"^^<http://www.w3.org/2001/XMLSchema#integer> .
<http://example.com/s> <http://example.com/p> "s"^^<http://www.w3.org/2001/XMLSchema#string> .
<http://example.com/s> <http://example.com/p> _:o .
<http://ex\u00E9mple.com/s> <http://example.com/p> "" ."#;

fn owned_nquads(data: &str) -> Vec<String> {
    NQuadsParser::new()
        .for_slice(data)
        .map(|q| quad_to_string(&q.unwrap()))
        .collect()
}

#[test]
fn nquads_slice_matches_owned() {
    let mut recorder = Recorder::default();
    NQuadsParser::new()
        .parse_slice_with(NQUADS, &mut recorder)
        .unwrap();
    assert_eq!(recorder.quads, owned_nquads(NQUADS));
    assert_eq!(recorder.quads.len(), 7);
    assert_eq!(
        recorder.quads[2],
        r#"<http://example.com/s> <http://example.com/p> "bar"@en-us _:g"#
    );
    assert_eq!(
        recorder.quads[4],
        r#"<http://example.com/s> <http://example.com/p> "s""#
    );
}

#[test]
fn nquads_reader_matches_owned() {
    let mut recorder = Recorder::default();
    NQuadsParser::new()
        .parse_reader_with(OneByteReader(NQUADS.as_bytes()), &mut recorder)
        .unwrap();
    assert_eq!(recorder.quads, owned_nquads(NQUADS));
}

#[test]
fn ntriples_rejects_graph_name() {
    let mut recorder = Recorder::default();
    let result = NTriplesParser::new().parse_slice_with(
        "<http://example.com/s> <http://example.com/p> <http://example.com/o> <http://example.com/g> .",
        &mut recorder,
    );
    assert!(matches!(result, Err(QuadSinkError::Syntax(_))));
    // Like the owned output, the triple is emitted before the unexpected graph name is detected
    assert_eq!(recorder.quads.len(), 1);
}

#[test]
fn ntriples_without_final_newline() {
    let data = "<http://example.com/s> <http://example.com/p> \"o\" .\n<http://example.com/s> <http://example.com/p> \"o2\" .";
    for chunked in [false, true] {
        let mut recorder = Recorder::default();
        if chunked {
            NTriplesParser::new()
                .parse_reader_with(OneByteReader(data.as_bytes()), &mut recorder)
                .unwrap();
        } else {
            NTriplesParser::new()
                .parse_slice_with(data, &mut recorder)
                .unwrap();
        }
        assert_eq!(recorder.quads.len(), 2);
    }
}

#[test]
fn syntax_error_stops_parsing() {
    let data = "<http://example.com/s> <http://example.com/p> \"o\" .\n<http://example.com/s> <http://example.com/p> .\n<http://example.com/s> <http://example.com/p> \"o2\" .\n";
    let mut recorder = Recorder::default();
    let Err(QuadSinkError::Syntax(error)) =
        NTriplesParser::new().parse_slice_with(data, &mut recorder)
    else {
        panic!("syntax error expected")
    };
    assert_eq!(error.location().start.line, 1);
    assert_eq!(recorder.quads.len(), 1);
}

#[test]
fn sink_error_stops_parsing() {
    let data = "<http://example.com/s> <http://example.com/p> \"o\" .\n<http://example.com/s> <http://example.com/p> \"o2\" .\n<http://example.com/s> <http://example.com/p> \"o3\" .\n";
    for chunked in [false, true] {
        let mut recorder = Recorder {
            fail_on_quad: Some(1),
            ..Recorder::default()
        };
        let result = if chunked {
            NTriplesParser::new().parse_reader_with(OneByteReader(data.as_bytes()), &mut recorder)
        } else {
            NTriplesParser::new().parse_slice_with(data, &mut recorder)
        };
        assert!(matches!(result, Err(QuadSinkError::Sink(StopError))));
        assert_eq!(recorder.quads.len(), 1);
    }
}

#[test]
fn sink_error_at_end_of_input() {
    for data in [
        "<http://example.com/s> <http://example.com/p> <http://example.com/o>",
        "<http://example.com/s> <http://example.com/p> \"o\"",
    ] {
        let mut recorder = Recorder {
            fail_on_quad: Some(0),
            ..Recorder::default()
        };
        let result = NTriplesParser::new().parse_slice_with(data, &mut recorder);
        assert!(matches!(result, Err(QuadSinkError::Sink(StopError))));
    }
}

#[test]
fn io_error_is_returned() {
    struct FailingReader;
    impl Read for FailingReader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("boom"))
        }
    }
    let result = NTriplesParser::new().parse_reader_with(FailingReader, Recorder::default());
    assert!(matches!(result, Err(QuadSinkError::Io(_))));
}

#[test]
fn lang_string_datatype_requires_lenient() {
    let data = "<http://example.com/s> <http://example.com/p> \"o\"^^<http://www.w3.org/1999/02/22-rdf-syntax-ns#langString> .\n";
    assert!(matches!(
        NTriplesParser::new().parse_slice_with(data, Recorder::default()),
        Err(QuadSinkError::Syntax(_))
    ));
    let mut recorder = Recorder::default();
    NTriplesParser::new()
        .lenient()
        .parse_slice_with(data, &mut recorder)
        .unwrap();
    assert_eq!(recorder.quads.len(), 1);
}

#[test]
fn relative_iri_requires_lenient() {
    let data = "<s> <http://example.com/p> <http://example.com/o> .\n";
    assert!(matches!(
        NTriplesParser::new().parse_slice_with(data, Recorder::default()),
        Err(QuadSinkError::Syntax(_))
    ));
    let mut recorder = Recorder::default();
    NTriplesParser::new()
        .lenient()
        .parse_slice_with(data, &mut recorder)
        .unwrap();
    assert_eq!(
        recorder.quads,
        ["<s> <http://example.com/p> <http://example.com/o>"]
    );
}

#[cfg(feature = "rdf-12")]
#[test]
fn rdf12_triple_terms_and_directions() {
    let data = r#"VERSION "1.2"
<http://example.com/s> <http://example.com/p> <<( _:a <http://example.com/q> <<( <http://example.com/x> <http://example.com/y> "z"@EN--rtl )>> )>> <http://example.com/g> .
<http://example.com/s> <http://example.com/p> "v"@fr--ltr .
"#;
    let mut recorder = Recorder::default();
    NQuadsParser::new()
        .parse_slice_with(data, &mut recorder)
        .unwrap();
    assert_eq!(recorder.quads, owned_nquads(data));
    assert_eq!(
        recorder.quads[0],
        r#"<http://example.com/s> <http://example.com/p> <<( _:a <http://example.com/q> <<( <http://example.com/x> <http://example.com/y> "z"@en--rtl )>> )>> <http://example.com/g>"#
    );
    assert_eq!(
        recorder.quads[1],
        r#"<http://example.com/s> <http://example.com/p> "v"@fr--ltr"#
    );
}

#[cfg(feature = "rdf-12")]
#[test]
fn rdf12_nesting_depth_limit() {
    fn nested(depth: usize) -> String {
        let mut object = "<http://example.com/o>".to_owned();
        for _ in 0..depth {
            object = format!("<<( <http://example.com/s> <http://example.com/p> {object} )>>");
        }
        format!("<http://example.com/s> <http://example.com/p> {object} .\n")
    }
    let mut recorder = Recorder::default();
    NTriplesParser::new()
        .parse_slice_with(&nested(128), &mut recorder)
        .unwrap();
    assert_eq!(recorder.quads.len(), 1);
    assert!(matches!(
        NTriplesParser::new().parse_slice_with(&nested(129), Recorder::default()),
        Err(QuadSinkError::Syntax(_))
    ));
    // Owned output has the same limit
    assert!(
        NTriplesParser::new()
            .for_slice(&nested(129))
            .any(|r| r.is_err())
    );
}
