//! A low-level callback API to build custom RDF term representations while parsing.

use crate::{TurtleParseError, TurtleSyntaxError};
use std::io;

/// Receives the terms and quads of an [N-Triples](https://www.w3.org/TR/n-triples/) or [N-Quads](https://www.w3.org/TR/n-quads/) document.
///
/// It allows building custom term representations (arena, interned ids...) without
/// allocating intermediate [`oxrdf`] terms.
/// The `&str` given to the methods are borrowed from the parser buffer when possible
/// and only valid during the method call.
///
/// The parser validates the input before calling the sink:
/// IRIs are absolute (unless the parser is lenient), language tags are lowercase and literals
/// with `rdf:langString` or `rdf:dirLangString` datatypes are rejected (unless the parser is lenient).
///
/// Any error returned by a method stops the parsing and is returned as [`QuadSinkError::Sink`].
/// The first syntax error also stops the parsing.
/// Like with the owned parsers output, [`quad`](Self::quad) might be called before a syntax error
/// later in the same line (e.g. a missing final dot) is reported.
///
/// Use it with [`NTriplesParser::parse_slice_with`](crate::NTriplesParser::parse_slice_with),
/// [`NQuadsParser::parse_reader_with`](crate::NQuadsParser::parse_reader_with)...
///
/// Counts the triples and literals of a file without allocating:
/// ```
/// use oxttl::{NTriplesParser, QuadSink};
/// use std::convert::Infallible;
///
/// #[derive(Default)]
/// struct Counter {
///     triples: usize,
///     literals: usize,
/// }
///
/// impl QuadSink for Counter {
///     type Subject = ();
///     type Predicate = ();
///     type Object = ();
///     type GraphName = ();
///     type Error = Infallible;
///
///     fn named_node_subject(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn blank_node_subject(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn predicate(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn named_node_object(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn blank_node_object(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn simple_literal(&mut self, _: &str) -> Result<(), Infallible> {
///         self.literals += 1;
///         Ok(())
///     }
///     fn language_tagged_literal(
///         &mut self,
///         _: &str,
///         _: &str,
///         _: Option<&str>,
///     ) -> Result<(), Infallible> {
///         self.literals += 1;
///         Ok(())
///     }
///     fn typed_literal(&mut self, _: &str, _: &str) -> Result<(), Infallible> {
///         self.literals += 1;
///         Ok(())
///     }
///     fn triple_term(&mut self, _: (), _: (), _: ()) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn named_node_graph_name(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn blank_node_graph_name(&mut self, _: &str) -> Result<(), Infallible> {
///         Ok(())
///     }
///     fn quad(&mut self, _: (), _: (), _: (), _: Option<()>) -> Result<(), Infallible> {
///         self.triples += 1;
///         Ok(())
///     }
/// }
///
/// let file = r#"<http://example.com/foo> <http://schema.org/name> "Foo" .
/// <http://example.com/foo> <http://schema.org/knows> <http://example.com/bar> ."#;
///
/// let mut counter = Counter::default();
/// NTriplesParser::new().parse_slice_with(file, &mut counter)?;
/// assert_eq!(counter.triples, 2);
/// assert_eq!(counter.literals, 1);
/// # Result::<_, Box<dyn std::error::Error>>::Ok(())
/// ```
pub trait QuadSink {
    /// The representation of a triple subject.
    type Subject;
    /// The representation of a triple predicate.
    type Predicate;
    /// The representation of a triple object.
    type Object;
    /// The representation of a graph name. The default graph is represented by `None` in [`quad`](Self::quad).
    type GraphName;
    /// The error returned by the sink to stop the parsing.
    type Error;

    /// Builds a subject from an IRI.
    fn named_node_subject(&mut self, iri: &str) -> Result<Self::Subject, Self::Error>;

    /// Builds a subject from a blank node identifier (without the `_:` prefix).
    fn blank_node_subject(&mut self, id: &str) -> Result<Self::Subject, Self::Error>;

    /// Builds a predicate from an IRI.
    fn predicate(&mut self, iri: &str) -> Result<Self::Predicate, Self::Error>;

    /// Builds an object from an IRI.
    fn named_node_object(&mut self, iri: &str) -> Result<Self::Object, Self::Error>;

    /// Builds an object from a blank node identifier (without the `_:` prefix).
    fn blank_node_object(&mut self, id: &str) -> Result<Self::Object, Self::Error>;

    /// Builds an object from a simple literal, i.e. a literal with the `xsd:string` datatype.
    ///
    /// Literals explicitly typed with `xsd:string` are also given to this method.
    fn simple_literal(&mut self, value: &str) -> Result<Self::Object, Self::Error>;

    /// Builds an object from a language-tagged string.
    ///
    /// The language tag is lowercase.
    /// `direction` is the [base direction](https://www.w3.org/TR/rdf12-concepts/#dfn-base-direction)
    /// (`"ltr"` or `"rtl"`). It is always `None` if the `rdf-12` feature is disabled.
    fn language_tagged_literal(
        &mut self,
        value: &str,
        language: &str,
        direction: Option<&str>,
    ) -> Result<Self::Object, Self::Error>;

    /// Builds an object from a literal with a datatype IRI other than `xsd:string`.
    fn typed_literal(&mut self, value: &str, datatype: &str) -> Result<Self::Object, Self::Error>;

    /// Builds an object from an RDF 1.2 [triple term](https://www.w3.org/TR/rdf12-concepts/#dfn-triple-term).
    ///
    /// The nesting depth is bounded by the parser.
    /// This method is never called if the `rdf-12` feature is disabled.
    fn triple_term(
        &mut self,
        subject: Self::Subject,
        predicate: Self::Predicate,
        object: Self::Object,
    ) -> Result<Self::Object, Self::Error>;

    /// Builds a graph name from an IRI.
    ///
    /// Never called by the N-Triples parser.
    fn named_node_graph_name(&mut self, iri: &str) -> Result<Self::GraphName, Self::Error>;

    /// Builds a graph name from a blank node identifier (without the `_:` prefix).
    ///
    /// Never called by the N-Triples parser.
    fn blank_node_graph_name(&mut self, id: &str) -> Result<Self::GraphName, Self::Error>;

    /// Receives a parsed quad. `graph_name` is `None` for the default graph.
    fn quad(
        &mut self,
        subject: Self::Subject,
        predicate: Self::Predicate,
        object: Self::Object,
        graph_name: Option<Self::GraphName>,
    ) -> Result<(), Self::Error>;
}

impl<S: QuadSink + ?Sized> QuadSink for &mut S {
    type Subject = S::Subject;
    type Predicate = S::Predicate;
    type Object = S::Object;
    type GraphName = S::GraphName;
    type Error = S::Error;

    #[inline]
    fn named_node_subject(&mut self, iri: &str) -> Result<Self::Subject, Self::Error> {
        (**self).named_node_subject(iri)
    }

    #[inline]
    fn blank_node_subject(&mut self, id: &str) -> Result<Self::Subject, Self::Error> {
        (**self).blank_node_subject(id)
    }

    #[inline]
    fn predicate(&mut self, iri: &str) -> Result<Self::Predicate, Self::Error> {
        (**self).predicate(iri)
    }

    #[inline]
    fn named_node_object(&mut self, iri: &str) -> Result<Self::Object, Self::Error> {
        (**self).named_node_object(iri)
    }

    #[inline]
    fn blank_node_object(&mut self, id: &str) -> Result<Self::Object, Self::Error> {
        (**self).blank_node_object(id)
    }

    #[inline]
    fn simple_literal(&mut self, value: &str) -> Result<Self::Object, Self::Error> {
        (**self).simple_literal(value)
    }

    #[inline]
    fn language_tagged_literal(
        &mut self,
        value: &str,
        language: &str,
        direction: Option<&str>,
    ) -> Result<Self::Object, Self::Error> {
        (**self).language_tagged_literal(value, language, direction)
    }

    #[inline]
    fn typed_literal(&mut self, value: &str, datatype: &str) -> Result<Self::Object, Self::Error> {
        (**self).typed_literal(value, datatype)
    }

    #[inline]
    fn triple_term(
        &mut self,
        subject: Self::Subject,
        predicate: Self::Predicate,
        object: Self::Object,
    ) -> Result<Self::Object, Self::Error> {
        (**self).triple_term(subject, predicate, object)
    }

    #[inline]
    fn named_node_graph_name(&mut self, iri: &str) -> Result<Self::GraphName, Self::Error> {
        (**self).named_node_graph_name(iri)
    }

    #[inline]
    fn blank_node_graph_name(&mut self, id: &str) -> Result<Self::GraphName, Self::Error> {
        (**self).blank_node_graph_name(id)
    }

    #[inline]
    fn quad(
        &mut self,
        subject: Self::Subject,
        predicate: Self::Predicate,
        object: Self::Object,
        graph_name: Option<Self::GraphName>,
    ) -> Result<(), Self::Error> {
        (**self).quad(subject, predicate, object, graph_name)
    }
}

/// Error returned when parsing into a [`QuadSink`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum QuadSinkError<E> {
    /// I/O error during parsing (file not found...).
    #[error(transparent)]
    Io(#[from] io::Error),
    /// An error in the file syntax.
    #[error(transparent)]
    Syntax(#[from] TurtleSyntaxError),
    /// An error returned by the sink.
    #[error(transparent)]
    Sink(E),
}

impl<E> From<TurtleParseError> for QuadSinkError<E> {
    #[inline]
    fn from(error: TurtleParseError) -> Self {
        match error {
            TurtleParseError::Io(e) => Self::Io(e),
            TurtleParseError::Syntax(e) => Self::Syntax(e),
        }
    }
}
