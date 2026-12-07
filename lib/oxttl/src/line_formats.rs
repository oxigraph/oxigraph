//! Shared parser implementation for N-Triples and N-Quads.

#[cfg(feature = "rdf-12")]
use crate::MAX_NUMBER_OF_NESTED_TRIPLES;
use crate::lexer::{N3Lexer, N3LexerMode, N3LexerOptions, N3Token};
use crate::sink::{QuadSink, QuadSinkError};
use crate::toolkit::{Lexer, Parser, RuleRecognizer, RuleRecognizerError, TokenOrLineJump};
#[cfg(feature = "rdf-12")]
use oxrdf::Triple;
use oxrdf::vocab::{rdf, xsd};
use oxrdf::{
    BlankNode, GraphName, Literal, MalformedLanguageTaggedLiteral, NamedNode, NamedOrBlankNode,
    Quad, Term,
};
use oxstr::OxString;
use std::convert::Infallible;
use std::io::Read;

/// Connects a [`QuadSink`] to the [`RuleRecognizer`] outputs.
pub trait NQuadsSinkDriver {
    type Sink: QuadSink;
    type Output;

    fn sink(&mut self) -> &mut Self::Sink;

    /// Called after each successful [`QuadSink::quad`] call.
    fn after_quad(&mut self, results: &mut Vec<Self::Output>);

    /// Called when the sink returned an error. The parsing is stopped after it.
    fn fail(&mut self, error: <Self::Sink as QuadSink>::Error, results: &mut Vec<Self::Output>);
}

type SinkError<D> = <<D as NQuadsSinkDriver>::Sink as QuadSink>::Error;

/// The [`QuadSink`] building [`oxrdf`] quads, used by the parser iterators.
#[derive(Default)]
pub struct OxrdfQuadSink {
    pending: Option<Quad>,
}

impl QuadSink for OxrdfQuadSink {
    type Subject = NamedOrBlankNode;
    type Predicate = NamedNode;
    type Object = Term;
    type GraphName = GraphName;
    type Error = Infallible;

    #[inline]
    fn named_node_subject(&mut self, iri: &str) -> Result<NamedOrBlankNode, Infallible> {
        Ok(NamedNode::new_unchecked(OxString::new_owned(iri)).into())
    }

    #[inline]
    fn blank_node_subject(&mut self, id: &str) -> Result<NamedOrBlankNode, Infallible> {
        Ok(BlankNode::new_unchecked(OxString::new_owned(id)).into())
    }

    #[inline]
    fn predicate(&mut self, iri: &str) -> Result<NamedNode, Infallible> {
        Ok(NamedNode::new_unchecked(OxString::new_owned(iri)))
    }

    #[inline]
    fn named_node_object(&mut self, iri: &str) -> Result<Term, Infallible> {
        Ok(NamedNode::new_unchecked(OxString::new_owned(iri)).into())
    }

    #[inline]
    fn blank_node_object(&mut self, id: &str) -> Result<Term, Infallible> {
        Ok(BlankNode::new_unchecked(OxString::new_owned(id)).into())
    }

    #[inline]
    fn simple_literal(&mut self, value: &str) -> Result<Term, Infallible> {
        Ok(Literal::from(OxString::new_owned(value)).into())
    }

    #[inline]
    fn language_tagged_literal(
        &mut self,
        value: &str,
        language: &str,
        direction: Option<&str>,
    ) -> Result<Term, Infallible> {
        let value = OxString::new_owned(value);
        let language = OxString::new_owned(language);
        #[cfg(feature = "rdf-12")]
        if let Some(direction) = direction {
            let direction = if direction == "rtl" {
                oxrdf::BaseDirection::Rtl
            } else {
                oxrdf::BaseDirection::Ltr
            };
            return Ok(Literal::new_directional_language_tagged_unchecked(
                value, language, direction,
            )
            .into());
        }
        #[cfg(not(feature = "rdf-12"))]
        let _: Option<&str> = direction;
        Ok(Literal::new_language_tagged_unchecked(value, language).into())
    }

    #[inline]
    fn typed_literal(&mut self, value: &str, datatype: &str) -> Result<Term, Infallible> {
        Ok(Literal::new_typed_unchecked(
            OxString::new_owned(value),
            NamedNode::new_unchecked(OxString::new_owned(datatype)),
        )
        .into())
    }

    #[cfg(feature = "rdf-12")]
    #[inline]
    fn triple_term(
        &mut self,
        subject: NamedOrBlankNode,
        predicate: NamedNode,
        object: Term,
    ) -> Result<Term, Infallible> {
        Ok(Triple {
            subject,
            predicate,
            object,
        }
        .into())
    }

    #[cfg(not(feature = "rdf-12"))]
    #[inline]
    fn triple_term(
        &mut self,
        _subject: NamedOrBlankNode,
        _predicate: NamedNode,
        object: Term,
    ) -> Result<Term, Infallible> {
        // Never called by the parser without the rdf-12 feature
        Ok(object)
    }

    #[inline]
    fn named_node_graph_name(&mut self, iri: &str) -> Result<GraphName, Infallible> {
        Ok(NamedNode::new_unchecked(OxString::new_owned(iri)).into())
    }

    #[inline]
    fn blank_node_graph_name(&mut self, id: &str) -> Result<GraphName, Infallible> {
        Ok(BlankNode::new_unchecked(OxString::new_owned(id)).into())
    }

    #[inline]
    fn quad(
        &mut self,
        subject: NamedOrBlankNode,
        predicate: NamedNode,
        object: Term,
        graph_name: Option<GraphName>,
    ) -> Result<(), Infallible> {
        self.pending = Some(Quad {
            subject,
            predicate,
            object,
            graph_name: graph_name.unwrap_or_default(),
        });
        Ok(())
    }
}

impl NQuadsSinkDriver for OxrdfQuadSink {
    type Sink = Self;
    type Output = Quad;

    #[inline]
    fn sink(&mut self) -> &mut Self {
        self
    }

    #[inline]
    fn after_quad(&mut self, results: &mut Vec<Quad>) {
        results.extend(self.pending.take());
    }

    #[inline]
    fn fail(&mut self, error: Infallible, _results: &mut Vec<Quad>) {
        match error {}
    }
}

/// Wraps a user-provided [`QuadSink`].
///
/// The recognizer output is only used to notify the driver loop of sink errors.
pub struct ExternalQuadSink<S: QuadSink> {
    pub sink: S,
    pub error: Option<S::Error>,
}

impl<S: QuadSink> NQuadsSinkDriver for ExternalQuadSink<S> {
    type Sink = S;
    type Output = ();

    #[inline]
    fn sink(&mut self) -> &mut S {
        &mut self.sink
    }

    #[inline]
    fn after_quad(&mut self, _results: &mut Vec<()>) {}

    #[inline]
    fn fail(&mut self, error: S::Error, results: &mut Vec<()>) {
        self.error = Some(error);
        results.push(());
    }
}

pub struct NQuadsRecognizer<D: NQuadsSinkDriver> {
    stack: Vec<NQuadsState>,
    subjects: Vec<<D::Sink as QuadSink>::Subject>,
    predicates: Vec<<D::Sink as QuadSink>::Predicate>,
    objects: Vec<<D::Sink as QuadSink>::Object>,
    /// Value of the literal being parsed
    literal_value: String,
    /// Buffer to lowercase language tags
    language: String,
    lenient: bool,
    /// The sink failed, nothing should be done anymore
    stopped: bool,
}

pub struct NQuadsRecognizerContext<D> {
    with_graph_name: bool,
    lexer_options: N3LexerOptions,
    driver: D,
}

enum NQuadsState {
    ExpectSubject,
    #[cfg(feature = "rdf-12")]
    ExpectVersion,
    ExpectPredicate,
    ExpectedObject,
    ExpectPossibleGraphOrEndOfQuotedTriple,
    ExpectDot,
    ExpectLiteralAnnotationOrGraphNameOrDot,
    ExpectLiteralDatatype,
    ExpectLineJump,
    RecoverToLineJump,
    #[cfg(feature = "rdf-12")]
    AfterQuotedTriple,
}

impl<D: NQuadsSinkDriver> RuleRecognizer for NQuadsRecognizer<D> {
    type TokenRecognizer = N3Lexer;
    type Output = D::Output;
    type Context = NQuadsRecognizerContext<D>;

    fn set_error_recovery_state(&mut self) {
        self.stack.clear();
        self.stack.push(NQuadsState::RecoverToLineJump);
        self.subjects.clear();
        self.predicates.clear();
        self.objects.clear();
    }

    fn recognize_next(
        &mut self,
        token: TokenOrLineJump<N3Token<'_>>,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        errors: &mut Vec<RuleRecognizerError>,
    ) {
        if self.stopped {
            return;
        }
        if let Err(e) = self.recognize_token(token, context, results, errors) {
            self.stop(e, context, results);
        }
    }

    fn recognize_end(
        mut self,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        errors: &mut Vec<RuleRecognizerError>,
    ) {
        if self.stopped {
            return;
        }
        if let Err(e) = self.recognize_eof(context, results, errors) {
            self.stop(e, context, results);
        }
    }

    fn lexer_options(context: &NQuadsRecognizerContext<D>) -> &N3LexerOptions {
        &context.lexer_options
    }
}

impl<D: NQuadsSinkDriver> NQuadsRecognizer<D> {
    pub fn new_parser(with_graph_name: bool, lenient: bool, driver: D) -> Parser<Self> {
        Parser::new(
            Lexer::new(N3Lexer::new(N3LexerMode::NTriples, lenient), Some(b"#")),
            Self {
                stack: vec![NQuadsState::ExpectSubject],
                subjects: Vec::new(),
                predicates: Vec::new(),
                objects: Vec::new(),
                literal_value: String::new(),
                language: String::new(),
                lenient,
                stopped: false,
            },
            NQuadsRecognizerContext {
                with_graph_name,
                lexer_options: N3LexerOptions::default(),
                driver,
            },
        )
    }

    fn stop(
        &mut self,
        error: SinkError<D>,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
    ) {
        self.stopped = true;
        self.stack.clear();
        self.subjects.clear();
        self.predicates.clear();
        self.objects.clear();
        context.driver.fail(error, results);
    }

    fn recognize_token(
        &mut self,
        token: TokenOrLineJump<N3Token<'_>>,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        errors: &mut Vec<RuleRecognizerError>,
    ) -> Result<(), SinkError<D>> {
        match self.stack.pop().unwrap_or(NQuadsState::ExpectSubject) {
            NQuadsState::ExpectSubject => match token {
                TokenOrLineJump::Token(token) => match token {
                    #[cfg(feature = "rdf-12")]
                    N3Token::PlainKeyword("VERSION") if self.stack.is_empty() => {
                        self.stack.push(NQuadsState::ExpectVersion);
                    }
                    N3Token::IriRef(s) => {
                        self.subjects
                            .push(context.driver.sink().named_node_subject(&s)?);
                        self.stack.push(NQuadsState::ExpectPredicate);
                    }
                    N3Token::BlankNodeLabel(s) => {
                        self.subjects
                            .push(context.driver.sink().blank_node_subject(s)?);
                        self.stack.push(NQuadsState::ExpectPredicate);
                    }
                    _ => self.error(
                        context,
                        results,
                        errors,
                        TokenOrLineJump::Token(token),
                        "The subject of a triple must be an IRI or a blank node",
                    )?,
                },
                TokenOrLineJump::LineJump => {
                    if !self.stack.is_empty() {
                        self.error(
                            context,
                            results,
                            errors,
                            token,
                            "line jumps are not allowed inside of quoted triples",
                        )?
                    }
                }
            },
            #[cfg(feature = "rdf-12")]
            NQuadsState::ExpectVersion => {
                if let TokenOrLineJump::Token(N3Token::String(_)) = token {
                    self.stack.push(NQuadsState::ExpectLineJump);
                } else {
                    self.error(
                        context,
                        results,
                        errors,
                        token,
                        "The VERSION keyword should be followed by a double quoted string like \"1.2\"",
                    )?
                }
            }
            NQuadsState::ExpectPredicate => match token {
                TokenOrLineJump::Token(N3Token::IriRef(p)) => {
                    self.predicates.push(context.driver.sink().predicate(&p)?);
                    self.stack.push(NQuadsState::ExpectedObject);
                }
                TokenOrLineJump::Token(_) => self.error(
                    context,
                    results,
                    errors,
                    token,
                    "The predicate of a triple must be an IRI",
                )?,
                TokenOrLineJump::LineJump => self.error(
                    context,
                    results,
                    errors,
                    token,
                    "line jumps are not allowed in the middle of triples",
                )?,
            },
            NQuadsState::ExpectedObject => match token {
                TokenOrLineJump::Token(token) => match token {
                    N3Token::IriRef(o) => {
                        self.objects
                            .push(context.driver.sink().named_node_object(&o)?);
                        self.stack
                            .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                    }
                    N3Token::BlankNodeLabel(o) => {
                        self.objects
                            .push(context.driver.sink().blank_node_object(o)?);
                        self.stack
                            .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                    }
                    N3Token::String(value) => {
                        // The token is not available anymore after the next one is lexed
                        self.literal_value.clear();
                        self.literal_value.push_str(&value);
                        self.stack
                            .push(NQuadsState::ExpectLiteralAnnotationOrGraphNameOrDot);
                    }
                    #[cfg(feature = "rdf-12")]
                    N3Token::Punctuation("<<(") => {
                        if self
                            .stack
                            .iter()
                            .filter(|s| matches!(s, NQuadsState::AfterQuotedTriple))
                            .count()
                            >= MAX_NUMBER_OF_NESTED_TRIPLES
                        {
                            self.error(
                                context,
                                results,
                                errors,
                                TokenOrLineJump::Token(token),
                                "Too many nested triple terms. The parser fails here to avoid a stack overflow.",
                            )?
                        } else {
                            self.stack.push(NQuadsState::AfterQuotedTriple);
                            self.stack.push(NQuadsState::ExpectSubject);
                        }
                    }
                    _ => self.error(
                        context,
                        results,
                        errors,
                        TokenOrLineJump::Token(token),
                        "The object of a triple must be an IRI, a blank node or a literal",
                    )?,
                },
                TokenOrLineJump::LineJump => self.error(
                    context,
                    results,
                    errors,
                    token,
                    "line jumps are not allowed in the middle of triples",
                )?,
            },
            NQuadsState::ExpectLiteralAnnotationOrGraphNameOrDot => match token {
                #[cfg(feature = "rdf-12")]
                TokenOrLineJump::Token(N3Token::LangTag {
                    language,
                    direction,
                }) => {
                    let language = lowercase(language, &mut self.language);
                    let direction = direction.map(|d| match d {
                        oxrdf::BaseDirection::Ltr => "ltr",
                        oxrdf::BaseDirection::Rtl => "rtl",
                    });
                    self.objects
                        .push(context.driver.sink().language_tagged_literal(
                            &self.literal_value,
                            language,
                            direction,
                        )?);
                    self.stack
                        .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                }
                #[cfg(not(feature = "rdf-12"))]
                TokenOrLineJump::Token(N3Token::LangTag { language }) => {
                    let language = lowercase(language, &mut self.language);
                    self.objects
                        .push(context.driver.sink().language_tagged_literal(
                            &self.literal_value,
                            language,
                            None,
                        )?);
                    self.stack
                        .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                }
                TokenOrLineJump::Token(N3Token::Punctuation("^^")) => {
                    self.stack.push(NQuadsState::ExpectLiteralDatatype);
                }
                _ => {
                    self.objects
                        .push(context.driver.sink().simple_literal(&self.literal_value)?);
                    self.stack
                        .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                    self.recognize_token(token, context, results, errors)?
                }
            },
            NQuadsState::ExpectLiteralDatatype => match token {
                TokenOrLineJump::Token(N3Token::IriRef(d)) => {
                    if !self.lenient && is_language_tagged_string_datatype(&d) {
                        errors.push(MalformedLanguageTaggedLiteral.to_string().into());
                        self.set_error_recovery_state();
                        return Ok(());
                    }
                    let sink = context.driver.sink();
                    self.objects.push(if *d == *xsd::STRING.as_str() {
                        sink.simple_literal(&self.literal_value)?
                    } else {
                        sink.typed_literal(&self.literal_value, &d)?
                    });
                    self.stack
                        .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                }
                TokenOrLineJump::Token(_) => self.error(
                    context,
                    results,
                    errors,
                    token,
                    "A literal datatype must be an IRI",
                )?,
                TokenOrLineJump::LineJump => self.error(
                    context,
                    results,
                    errors,
                    token,
                    "line jumps are not allowed in the middle of triples",
                )?,
            },
            NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple => {
                if self.stack.is_empty() {
                    match token {
                        TokenOrLineJump::Token(N3Token::IriRef(g)) if context.with_graph_name => {
                            let graph_name = context.driver.sink().named_node_graph_name(&g)?;
                            self.emit_quad(context, results, Some(graph_name))?;
                            self.stack.push(NQuadsState::ExpectDot);
                        }
                        TokenOrLineJump::Token(N3Token::BlankNodeLabel(g))
                            if context.with_graph_name =>
                        {
                            let graph_name = context.driver.sink().blank_node_graph_name(g)?;
                            self.emit_quad(context, results, Some(graph_name))?;
                            self.stack.push(NQuadsState::ExpectDot);
                        }
                        _ => {
                            self.emit_quad(context, results, None)?;
                            self.stack.push(NQuadsState::ExpectDot);
                            self.recognize_token(token, context, results, errors)?
                        }
                    }
                } else if token != TokenOrLineJump::Token(N3Token::Punctuation(")>>")) {
                    self.error(
                        context,
                        results,
                        errors,
                        token,
                        "Expecting the end of a quoted triple ')>>'",
                    )?
                }
            }
            NQuadsState::ExpectDot => match token {
                TokenOrLineJump::Token(token) => {
                    if let N3Token::Punctuation(".") = token {
                        self.stack.push(NQuadsState::ExpectLineJump);
                    } else {
                        errors.push("Quads must be followed by a dot".into());
                        self.recognize_token(
                            TokenOrLineJump::Token(token),
                            context,
                            results,
                            errors,
                        )?
                    }
                }
                TokenOrLineJump::LineJump => {
                    self.error(
                        context,
                        results,
                        errors,
                        token,
                        "Quads must be followed by a dot",
                    )?;
                    self.recognize_token(TokenOrLineJump::LineJump, context, results, errors)?;
                }
            },
            NQuadsState::ExpectLineJump => {
                if let TokenOrLineJump::Token(token) = token {
                    errors.push(
                        format!(
                            "Only a single triple or quad can be written in a line, found {token:?}"
                        )
                        .into(),
                    );
                    self.recognize_token(TokenOrLineJump::Token(token), context, results, errors)?
                }
            }
            #[cfg(feature = "rdf-12")]
            NQuadsState::AfterQuotedTriple => {
                let (Some(subject), Some(predicate), Some(object)) = (
                    self.subjects.pop(),
                    self.predicates.pop(),
                    self.objects.pop(),
                ) else {
                    errors.push("Invalid parser state: missing triple term components".into());
                    self.set_error_recovery_state();
                    return Ok(());
                };
                self.objects.push(
                    context
                        .driver
                        .sink()
                        .triple_term(subject, predicate, object)?,
                );
                self.stack
                    .push(NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple);
                self.recognize_token(token, context, results, errors)?
            }
            NQuadsState::RecoverToLineJump => {
                if token != TokenOrLineJump::LineJump {
                    self.stack.push(NQuadsState::RecoverToLineJump);
                }
            }
        }
        Ok(())
    }

    fn recognize_eof(
        &mut self,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        errors: &mut Vec<RuleRecognizerError>,
    ) -> Result<(), SinkError<D>> {
        match &*self.stack {
            [NQuadsState::ExpectSubject | NQuadsState::ExpectLineJump] | [] => {}
            [NQuadsState::ExpectDot] => errors.push("Triples must be followed by a dot".into()),
            [NQuadsState::ExpectPossibleGraphOrEndOfQuotedTriple] => {
                self.emit_quad(context, results, None)?;
                errors.push("Triples must be followed by a dot".into())
            }
            [NQuadsState::ExpectLiteralAnnotationOrGraphNameOrDot] => {
                self.objects
                    .push(context.driver.sink().simple_literal(&self.literal_value)?);
                self.emit_quad(context, results, None)?;
                errors.push("Triples must be followed by a dot".into())
            }
            _ => errors.push("Unexpected end".into()), // TODO
        }
        Ok(())
    }

    fn error(
        &mut self,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        errors: &mut Vec<RuleRecognizerError>,
        token: TokenOrLineJump<N3Token<'_>>,
        msg: impl Into<RuleRecognizerError>,
    ) -> Result<(), SinkError<D>> {
        errors.push(msg.into());
        self.set_error_recovery_state();
        if token == TokenOrLineJump::LineJump {
            // We immediately recover
            self.recognize_token(token, context, results, errors)?
        }
        Ok(())
    }

    fn emit_quad(
        &mut self,
        context: &mut NQuadsRecognizerContext<D>,
        results: &mut Vec<D::Output>,
        graph_name: Option<<D::Sink as QuadSink>::GraphName>,
    ) -> Result<(), SinkError<D>> {
        let (Some(subject), Some(predicate), Some(object)) = (
            self.subjects.pop(),
            self.predicates.pop(),
            self.objects.pop(),
        ) else {
            // Should never happen: the state machine guarantees that the components are set
            return Ok(());
        };
        context
            .driver
            .sink()
            .quad(subject, predicate, object, graph_name)?;
        context.driver.after_quad(results);
        Ok(())
    }
}

fn is_language_tagged_string_datatype(datatype: &str) -> bool {
    #[cfg(feature = "rdf-12")]
    if datatype == rdf::DIR_LANG_STRING.as_str() {
        return true;
    }
    datatype == rdf::LANG_STRING.as_str()
}

/// Returns the input if already lowercase, writes the lowercased version in `buffer` if not
fn lowercase<'a>(value: &'a str, buffer: &'a mut String) -> &'a str {
    if value.bytes().any(|b| b.is_ascii_uppercase()) {
        buffer.clear();
        buffer.push_str(value);
        buffer.make_ascii_lowercase();
        buffer
    } else {
        value
    }
}

/// Parses a slice into a [`QuadSink`], stopping at the first syntax or sink error.
pub fn parse_slice_with<S: QuadSink>(
    slice: &[u8],
    with_graph_name: bool,
    lenient: bool,
    sink: S,
) -> Result<(), QuadSinkError<S::Error>> {
    let mut iter = NQuadsRecognizer::new_parser(
        with_graph_name,
        lenient,
        ExternalQuadSink { sink, error: None },
    )
    .for_slice(slice);
    while let Some(result) = iter.next() {
        result?;
        if let Some(error) = iter.parser.context.driver.error.take() {
            return Err(QuadSinkError::Sink(error));
        }
    }
    Ok(())
}

/// Parses a reader into a [`QuadSink`], stopping at the first I/O, syntax or sink error.
pub fn parse_reader_with<S: QuadSink>(
    reader: impl Read,
    max_buffer_size: usize,
    with_graph_name: bool,
    lenient: bool,
    sink: S,
) -> Result<(), QuadSinkError<S::Error>> {
    let mut iter = NQuadsRecognizer::new_parser(
        with_graph_name,
        lenient,
        ExternalQuadSink { sink, error: None },
    )
    .for_reader(reader, max_buffer_size);
    while let Some(result) = iter.next() {
        result?;
        if let Some(error) = iter.parser.context.driver.error.take() {
            return Err(QuadSinkError::Sink(error));
        }
    }
    Ok(())
}
