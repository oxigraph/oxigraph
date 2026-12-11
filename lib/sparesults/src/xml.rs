//! Implementation of [SPARQL Query Results XML Format](https://www.w3.org/TR/rdf-sparql-XMLres/)

use crate::MAX_NUMBER_OF_NESTED_TRIPLES;
use crate::error::{QueryResultsParseError, QueryResultsSyntaxError};
use oxrdf::vocab::{rdf, xsd};
use oxrdf::*;
use oxstr::{OxStr, OxString};
use quick_xml::escape::{EscapeError, resolve_xml_entity};
use quick_xml::events::{BytesDecl, BytesEnd, BytesRef, BytesStart, BytesText, Event};
use quick_xml::reader::Config;
use quick_xml::{Error, Reader, Writer, XmlVersion};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::mem::take;
#[cfg(feature = "async-tokio")]
use std::sync::Arc;
#[cfg(feature = "async-tokio")]
use tokio::io::{AsyncRead, AsyncWrite, BufReader as AsyncBufReader};

pub fn write_boolean_xml_result<W: Write>(writer: W, value: bool) -> io::Result<W> {
    let mut writer = Writer::new(writer);
    for event in inner_write_boolean_xml_result(value) {
        writer.write_event(event)?;
    }
    Ok(writer.into_inner())
}

#[cfg(feature = "async-tokio")]
pub async fn tokio_async_write_boolean_xml_result<W: AsyncWrite + Unpin>(
    writer: W,
    value: bool,
) -> io::Result<W> {
    let mut writer = Writer::new(writer);
    for event in inner_write_boolean_xml_result(value) {
        writer
            .write_event_async(event)
            .await
            .map_err(map_xml_error)?;
    }
    Ok(writer.into_inner())
}

fn inner_write_boolean_xml_result(value: bool) -> [Event<'static>; 8] {
    [
        Event::Decl(BytesDecl::new("1.0", None, None)),
        Event::Start(
            BytesStart::new("sparql")
                .with_attributes([("xmlns", "http://www.w3.org/2005/sparql-results#")]),
        ),
        Event::Start(BytesStart::new("head")),
        Event::End(BytesEnd::new("head")),
        Event::Start(BytesStart::new("boolean")),
        Event::Text(BytesText::new(if value { "true" } else { "false" })),
        Event::End(BytesEnd::new("boolean")),
        Event::End(BytesEnd::new("sparql")),
    ]
}

pub struct WriterXmlSolutionsSerializer<W: Write> {
    inner: InnerXmlSolutionsSerializer,
    writer: Writer<W>,
}

impl<W: Write> WriterXmlSolutionsSerializer<W> {
    pub fn start(writer: W, variables: &[Variable]) -> io::Result<Self> {
        let mut writer = Writer::new(writer);
        let mut buffer = Vec::with_capacity(48);
        let inner = InnerXmlSolutionsSerializer::start(&mut buffer, variables);
        Self::do_write(&mut writer, buffer)?;
        Ok(Self { inner, writer })
    }

    pub fn serialize<'a>(
        &mut self,
        solution: impl IntoIterator<Item = (&'a Variable, &'a Term)>,
    ) -> io::Result<()> {
        let mut buffer = Vec::with_capacity(48);
        self.inner.write(&mut buffer, solution);
        Self::do_write(&mut self.writer, buffer)
    }

    pub fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::with_capacity(4);
        self.inner.finish(&mut buffer);
        Self::do_write(&mut self.writer, buffer)?;
        Ok(self.writer.into_inner())
    }

    fn do_write(writer: &mut Writer<W>, output: Vec<Event<'_>>) -> io::Result<()> {
        for event in output {
            writer.write_event(event)?;
        }
        Ok(())
    }
}

#[cfg(feature = "async-tokio")]
pub struct TokioAsyncWriterXmlSolutionsSerializer<W: AsyncWrite + Unpin> {
    inner: InnerXmlSolutionsSerializer,
    writer: Writer<W>,
}

#[cfg(feature = "async-tokio")]
impl<W: AsyncWrite + Unpin> TokioAsyncWriterXmlSolutionsSerializer<W> {
    pub async fn start(writer: W, variables: &[Variable]) -> io::Result<Self> {
        let mut writer = Writer::new(writer);
        let mut buffer = Vec::with_capacity(48);
        let inner = InnerXmlSolutionsSerializer::start(&mut buffer, variables);
        Self::do_write(&mut writer, buffer).await?;
        Ok(Self { inner, writer })
    }

    pub async fn serialize<'a>(
        &mut self,
        solution: impl IntoIterator<Item = (&'a Variable, &'a Term)>,
    ) -> io::Result<()> {
        let mut buffer = Vec::with_capacity(48);
        self.inner.write(&mut buffer, solution);
        Self::do_write(&mut self.writer, buffer).await
    }

    pub async fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::with_capacity(4);
        self.inner.finish(&mut buffer);
        Self::do_write(&mut self.writer, buffer).await?;
        Ok(self.writer.into_inner())
    }

    async fn do_write(writer: &mut Writer<W>, output: Vec<Event<'_>>) -> io::Result<()> {
        for event in output {
            writer
                .write_event_async(event)
                .await
                .map_err(map_xml_error)?;
        }
        Ok(())
    }
}

struct InnerXmlSolutionsSerializer;

impl InnerXmlSolutionsSerializer {
    fn start<'a>(output: &mut Vec<Event<'a>>, variables: &'a [Variable]) -> Self {
        output.push(Event::Decl(BytesDecl::new("1.0", None, None)));
        output.push(Event::Start(BytesStart::new("sparql").with_attributes([(
            "xmlns",
            "http://www.w3.org/2005/sparql-results#",
        )])));
        output.push(Event::Start(BytesStart::new("head")));
        for variable in variables {
            output.push(Event::Empty(
                BytesStart::new("variable").with_attributes([("name", variable.as_str())]),
            ));
        }
        output.push(Event::End(BytesEnd::new("head")));
        output.push(Event::Start(BytesStart::new("results")));
        Self {}
    }

    #[expect(clippy::unused_self)]
    fn write<'a>(
        &self,
        output: &mut Vec<Event<'a>>,
        solution: impl IntoIterator<Item = (&'a Variable, &'a Term)>,
    ) {
        output.push(Event::Start(BytesStart::new("result")));
        for (variable, value) in solution {
            output.push(Event::Start(
                BytesStart::new("binding").with_attributes([("name", variable.as_str())]),
            ));
            write_xml_term(output, value);
            output.push(Event::End(BytesEnd::new("binding")));
        }
        output.push(Event::End(BytesEnd::new("result")));
    }

    #[expect(clippy::unused_self)]
    fn finish(self, output: &mut Vec<Event<'_>>) {
        output.push(Event::End(BytesEnd::new("results")));
        output.push(Event::End(BytesEnd::new("sparql")));
    }
}

fn write_xml_term<'a>(output: &mut Vec<Event<'a>>, term: &'a Term) {
    match term {
        Term::NamedNode(uri) => write_xml_named_node(output, uri),
        Term::BlankNode(bnode) => write_xml_blank_node(output, bnode),
        Term::Literal(literal) => {
            let mut start = BytesStart::new("literal");
            if let Some(language) = literal.language() {
                start.push_attribute(("xml:lang", language));
                #[cfg(feature = "sparql-12")]
                if let Some(direction) = literal.direction() {
                    start.push_attribute((
                        "its:dir",
                        match direction {
                            BaseDirection::Ltr => "ltr",
                            BaseDirection::Rtl => "rtl",
                        },
                    ));
                    // TODO: put it in the root?
                    start.push_attribute(("xmlns:its", "http://www.w3.org/2005/11/its"));
                    start.push_attribute(("its:version", "2.0"));
                }
            } else if *literal.datatype() != xsd::STRING {
                start.push_attribute(("datatype", literal.datatype().as_str()))
            }
            output.push(Event::Start(start));
            output.push(Event::Text(BytesText::from_escaped(
                escape_including_bound_whitespaces(literal.value()),
            )));
            output.push(Event::End(BytesEnd::new("literal")));
        }
        #[cfg(feature = "sparql-12")]
        Term::Triple(triple) => {
            output.push(Event::Start(BytesStart::new("triple")));
            output.push(Event::Start(BytesStart::new("subject")));
            match &triple.subject {
                NamedOrBlankNode::NamedNode(uri) => write_xml_named_node(output, uri),
                NamedOrBlankNode::BlankNode(bnode) => write_xml_blank_node(output, bnode),
            }
            output.push(Event::End(BytesEnd::new("subject")));
            output.push(Event::Start(BytesStart::new("predicate")));
            write_xml_named_node(output, &triple.predicate);
            output.push(Event::End(BytesEnd::new("predicate")));
            output.push(Event::Start(BytesStart::new("object")));
            write_xml_term(output, &triple.object);
            output.push(Event::End(BytesEnd::new("object")));
            output.push(Event::End(BytesEnd::new("triple")));
        }
    }
}

fn write_xml_named_node<'a>(output: &mut Vec<Event<'a>>, uri: &'a NamedNode) {
    output.push(Event::Start(BytesStart::new("uri")));
    output.push(Event::Text(BytesText::new(uri.as_str())));
    output.push(Event::End(BytesEnd::new("uri")));
}

fn write_xml_blank_node<'a>(output: &mut Vec<Event<'a>>, bnode: &'a BlankNode) {
    output.push(Event::Start(BytesStart::new("bnode")));
    output.push(Event::Text(BytesText::new(bnode.as_str())));
    output.push(Event::End(BytesEnd::new("bnode")));
}

#[expect(clippy::large_enum_variant)]
pub enum ReaderXmlQueryResultsParserOutput<R: Read> {
    Solutions {
        variables: Vec<Variable>,
        solutions: ReaderXmlSolutionsParser<R>,
    },
    Boolean(bool),
}

impl<R: Read> ReaderXmlQueryResultsParserOutput<R> {
    pub fn read(reader: R) -> Result<Self, QueryResultsParseError> {
        let mut reader = Reader::from_reader(BufReader::new(reader));
        XmlInnerQueryResultsParser::set_options(reader.config_mut());
        let mut reader_buffer = Vec::new();
        let mut inner = XmlInnerQueryResultsParser {
            state: ResultsState::Start,
            variables: Vec::new(),
            text_buffer: String::new(),
            xml_version: XmlVersion::Implicit1_0,
        };
        loop {
            reader_buffer.clear();
            let event = reader.read_event_into(&mut reader_buffer)?;
            if let Some(result) = inner.read_event(event)? {
                return Ok(match result {
                    XmlInnerQueryResults::Solutions {
                        variables,
                        solutions,
                    } => Self::Solutions {
                        variables,
                        solutions: ReaderXmlSolutionsParser {
                            reader,
                            inner: solutions,
                            reader_buffer,
                        },
                    },
                    XmlInnerQueryResults::Boolean(value) => Self::Boolean(value),
                });
            }
        }
    }
}

pub struct ReaderXmlSolutionsParser<R: Read> {
    reader: Reader<BufReader<R>>,
    inner: XmlInnerSolutionsParser,
    reader_buffer: Vec<u8>,
}

impl<R: Read> ReaderXmlSolutionsParser<R> {
    pub fn parse_next(&mut self) -> Result<Option<Vec<Option<Term>>>, QueryResultsParseError> {
        loop {
            self.reader_buffer.clear();
            let event = self.reader.read_event_into(&mut self.reader_buffer)?;
            if event == Event::Eof {
                self.inner.end()?;
                return Ok(None);
            }
            if let Some(solution) = self.inner.read_event(event)? {
                return Ok(Some(solution));
            }
        }
    }
}

#[cfg(feature = "async-tokio")]
#[expect(clippy::large_enum_variant)]
pub enum TokioAsyncReaderXmlQueryResultsParserOutput<R: AsyncRead + Unpin> {
    Solutions {
        variables: Vec<Variable>,
        solutions: TokioAsyncReaderXmlSolutionsParser<R>,
    },
    Boolean(bool),
}

#[cfg(feature = "async-tokio")]
impl<R: AsyncRead + Unpin> TokioAsyncReaderXmlQueryResultsParserOutput<R> {
    pub async fn read(reader: R) -> Result<Self, QueryResultsParseError> {
        let mut reader = Reader::from_reader(AsyncBufReader::new(reader));
        XmlInnerQueryResultsParser::set_options(reader.config_mut());
        let mut reader_buffer = Vec::new();
        let mut inner = XmlInnerQueryResultsParser {
            state: ResultsState::Start,
            variables: Vec::new(),
            text_buffer: String::new(),
            xml_version: XmlVersion::Implicit1_0,
        };
        loop {
            reader_buffer.clear();
            let event = reader.read_event_into_async(&mut reader_buffer).await?;
            if let Some(result) = inner.read_event(event)? {
                return Ok(match result {
                    XmlInnerQueryResults::Solutions {
                        variables,
                        solutions,
                    } => Self::Solutions {
                        variables,
                        solutions: TokioAsyncReaderXmlSolutionsParser {
                            reader,
                            inner: solutions,
                            reader_buffer,
                        },
                    },
                    XmlInnerQueryResults::Boolean(value) => Self::Boolean(value),
                });
            }
        }
    }
}

#[cfg(feature = "async-tokio")]
pub struct TokioAsyncReaderXmlSolutionsParser<R: AsyncRead + Unpin> {
    reader: Reader<AsyncBufReader<R>>,
    inner: XmlInnerSolutionsParser,
    reader_buffer: Vec<u8>,
}

#[cfg(feature = "async-tokio")]
impl<R: AsyncRead + Unpin> TokioAsyncReaderXmlSolutionsParser<R> {
    pub async fn parse_next(
        &mut self,
    ) -> Result<Option<Vec<Option<Term>>>, QueryResultsParseError> {
        loop {
            self.reader_buffer.clear();
            let event = self
                .reader
                .read_event_into_async(&mut self.reader_buffer)
                .await?;
            if event == Event::Eof {
                self.inner.end()?;
                return Ok(None);
            }
            if let Some(solution) = self.inner.read_event(event)? {
                return Ok(Some(solution));
            }
        }
    }
}

#[expect(clippy::large_enum_variant)]
pub enum SliceXmlQueryResultsParserOutput<'a> {
    Solutions {
        variables: Vec<Variable>,
        solutions: SliceXmlSolutionsParser<'a>,
    },
    Boolean(bool),
}

impl<'a> SliceXmlQueryResultsParserOutput<'a> {
    pub fn read(slice: &'a [u8]) -> Result<Self, QueryResultsSyntaxError> {
        Self::do_read(slice).map_err(|e| match e {
            QueryResultsParseError::Syntax(e) => e,
            QueryResultsParseError::Io(e) => {
                unreachable!("I/O error are not possible for slice but found {e}")
            }
        })
    }

    fn do_read(slice: &'a [u8]) -> Result<Self, QueryResultsParseError> {
        let mut reader = Reader::from_reader(slice);
        XmlInnerQueryResultsParser::set_options(reader.config_mut());
        let mut reader_buffer = Vec::new();
        let mut inner = XmlInnerQueryResultsParser {
            state: ResultsState::Start,
            variables: Vec::new(),
            text_buffer: String::new(),
            xml_version: XmlVersion::Implicit1_0,
        };
        loop {
            reader_buffer.clear();
            let event = reader.read_event_into(&mut reader_buffer)?;
            if let Some(result) = inner.read_event(event)? {
                return Ok(match result {
                    XmlInnerQueryResults::Solutions {
                        variables,
                        solutions,
                    } => Self::Solutions {
                        variables,
                        solutions: SliceXmlSolutionsParser {
                            reader,
                            inner: solutions,
                            reader_buffer,
                        },
                    },
                    XmlInnerQueryResults::Boolean(value) => Self::Boolean(value),
                });
            }
        }
    }
}

pub struct SliceXmlSolutionsParser<'a> {
    reader: Reader<&'a [u8]>,
    inner: XmlInnerSolutionsParser,
    reader_buffer: Vec<u8>,
}

impl SliceXmlSolutionsParser<'_> {
    pub fn parse_next(&mut self) -> Result<Option<Vec<Option<Term>>>, QueryResultsSyntaxError> {
        self.do_parse_next().map_err(|e| match e {
            QueryResultsParseError::Syntax(e) => e,
            QueryResultsParseError::Io(e) => {
                unreachable!("I/O error are not possible for slice but found {e}")
            }
        })
    }

    fn do_parse_next(&mut self) -> Result<Option<Vec<Option<Term>>>, QueryResultsParseError> {
        loop {
            self.reader_buffer.clear();
            let event = self.reader.read_event_into(&mut self.reader_buffer)?;
            if event == Event::Eof {
                self.inner.end()?;
                return Ok(None);
            }
            if let Some(solution) = self.inner.read_event(event)? {
                return Ok(Some(solution));
            }
        }
    }
}

#[expect(clippy::allow_attributes)]
#[allow(clippy::large_enum_variant)]
enum XmlInnerQueryResults {
    Solutions {
        variables: Vec<Variable>,
        solutions: XmlInnerSolutionsParser,
    },
    Boolean(bool),
}

#[derive(Clone, Copy)]
enum ResultsState {
    Start,
    Sparql,
    Head,
    AfterHead,
    Boolean,
    AfterBoolean(bool),
    AfterSparql(bool),
}

struct XmlInnerQueryResultsParser {
    state: ResultsState,
    variables: Vec<Variable>,
    text_buffer: String,
    xml_version: XmlVersion,
}

impl XmlInnerQueryResultsParser {
    fn set_options(config: &mut Config) {
        config.expand_empty_elements = true;
    }

    pub fn read_event(
        &mut self,
        event: Event<'_>,
    ) -> Result<Option<XmlInnerQueryResults>, QueryResultsParseError> {
        match event {
            Event::Start(event) => match self.state {
                ResultsState::Start => {
                    if event.local_name().into_inner() == "sparql" {
                        self.state = ResultsState::Sparql;
                        Ok(None)
                    } else {
                        Err(QueryResultsSyntaxError::msg(format!(
                            "Expecting <sparql> tag, found <{}>",
                            event.name().into_inner()
                        ))
                        .into())
                    }
                }
                ResultsState::Sparql => {
                    if event.local_name().into_inner() == "head" {
                        self.state = ResultsState::Head;
                        Ok(None)
                    } else {
                        Err(QueryResultsSyntaxError::msg(format!(
                            "Expecting <head> tag, found <{}>",
                            event.name().into_inner()
                        ))
                        .into())
                    }
                }
                ResultsState::Head => {
                    if event.local_name().into_inner() == "variable" {
                        let name = event
                            .attributes()
                            .filter_map(Result::ok)
                            .find(|attr| attr.key.local_name().into_inner() == "name")
                            .ok_or_else(|| {
                                QueryResultsSyntaxError::msg(
                                    "No name attribute found for the <variable> tag",
                                )
                            })?;
                        let name = name.normalized_value(self.xml_version)?;
                        let variable =
                            Variable::new(OxStr::from(name).into_owned()).map_err(|e| {
                                QueryResultsSyntaxError::msg(format!("Invalid variable name: {e}"))
                            })?;
                        if self.variables.contains(&variable) {
                            return Err(QueryResultsSyntaxError::msg(format!(
                                "The variable {variable} is declared twice"
                            ))
                            .into());
                        }
                        self.variables.push(variable);
                        Ok(None)
                    } else if event.local_name().into_inner() == "link" {
                        // no op
                        Ok(None)
                    } else {
                        Err(QueryResultsSyntaxError::msg(format!(
                            "Expecting <variable> or <link> tag, found <{}>",
                            event.name().into_inner()
                        ))
                        .into())
                    }
                }
                ResultsState::AfterHead => {
                    if event.local_name().into_inner() == "boolean" {
                        self.state = ResultsState::Boolean;
                        Ok(None)
                    } else if event.local_name().into_inner() == "results" {
                        let mut mapping = HashMap::new();
                        for (i, var) in self.variables.iter().enumerate() {
                            mapping.insert(var.clone().into_string(), i);
                        }
                        Ok(Some(XmlInnerQueryResults::Solutions {
                            variables: take(&mut self.variables),
                            solutions: XmlInnerSolutionsParser {
                                mapping,
                                state_stack: vec![State::Start, State::Start],
                                new_bindings: Vec::new(),
                                current_var: None,
                                term: None,
                                lang: None,
                                #[cfg(feature = "sparql-12")]
                                direction: None,
                                datatype: None,
                                subject_stack: Vec::new(),
                                predicate_stack: Vec::new(),
                                object_stack: Vec::new(),
                                text_buffer: String::new(),
                                first_text_event_end: 0,
                                last_text_event_start: None,
                                xml_version: self.xml_version,
                            },
                        }))
                    } else if event.local_name().into_inner() != "link"
                        && event.local_name().into_inner() != "results"
                        && event.local_name().into_inner() != "boolean"
                    {
                        Err(QueryResultsSyntaxError::msg(format!(
                            "Expecting sparql tag, found <{}>",
                            event.name().into_inner()
                        ))
                        .into())
                    } else {
                        Ok(None)
                    }
                }
                ResultsState::Boolean => Err(QueryResultsSyntaxError::msg(format!(
                    "Unexpected tag inside of <boolean> tag: <{}>",
                    event.name().into_inner()
                ))
                .into()),
                ResultsState::AfterBoolean(_) => Err(QueryResultsSyntaxError::msg(format!(
                    "Expecting </sparql> tag, found <{}>",
                    event.name().into_inner()
                ))
                .into()),
                ResultsState::AfterSparql(_) => Err(QueryResultsSyntaxError::msg(
                    "Extra XML is not allowed at the end of the document",
                )
                .into()),
            },
            Event::Text(event) => {
                self.text_buffer
                    .push_str(&event.xml_content(self.xml_version));
                Ok(None)
            }
            Event::GeneralRef(event) => {
                decode_xml_entity(&event, &mut self.text_buffer, self.xml_version)?;
                Ok(None)
            }
            Event::End(event) => {
                let value = take(&mut self.text_buffer);
                let value = value.trim_matches(|c| matches!(c, '\t' | '\n' | '\r' | ' '));
                match self.state {
                    ResultsState::Boolean => {
                        let value = if value == "true" {
                            true
                        } else if value == "false" {
                            false
                        } else {
                            return Err(QueryResultsSyntaxError::msg(format!(
                                "Unexpected boolean value. Found '{value}'"
                            ))
                            .into());
                        };
                        self.state = ResultsState::AfterBoolean(value);
                        Ok(None)
                    }
                    ResultsState::AfterBoolean(boolean) => {
                        if event.local_name().into_inner() == "sparql" && value.is_empty() {
                            self.state = ResultsState::AfterSparql(boolean);
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(
                                "Expecting </sparql> tag after the boolean result",
                            )
                            .into())
                        }
                    }
                    ResultsState::Head => {
                        if event.local_name().into_inner() == "head" {
                            self.state = ResultsState::AfterHead;
                        }
                        Ok(None)
                    }
                    _ => {
                        if value.is_empty() {
                            Err(QueryResultsSyntaxError::msg("Unexpected early file end. All results file must have a <head> and a <result> or <boolean> tag").into())
                        } else {
                            Err(QueryResultsSyntaxError::msg(format!(
                                "Unexpected textual value found: '{value}'"
                            ))
                            .into())
                        }
                    }
                }
            }
            Event::Eof => {
                if let ResultsState::AfterSparql(value) = self.state {
                    if self
                        .text_buffer
                        .trim_matches(|c| matches!(c, '\t' | '\n' | '\r' | ' '))
                        .is_empty()
                    {
                        Ok(Some(XmlInnerQueryResults::Boolean(value)))
                    } else {
                        Err(QueryResultsSyntaxError::msg(
                            "Extra XML is not allowed at the end of the document",
                        )
                        .into())
                    }
                } else {
                    Err(QueryResultsSyntaxError::msg("Unexpected early file end. All results file must have a <head> and a <result> or <boolean> tag").into())
                }
            }
            Event::Decl(event) => {
                self.xml_version = event.xml_version()?;
                Ok(None)
            }
            Event::Comment(_) | Event::PI(_) | Event::DocType(_) => Ok(None),
            Event::Empty(_) => unreachable!("Empty events are expended"),
            Event::CData(_) => Err(QueryResultsSyntaxError::msg(
                "<![CDATA[...]]> are not supported in SPARQL XML results",
            )
            .into()),
        }
    }
}

enum State {
    Start,
    Result,
    Binding,
    Uri,
    BNode,
    Literal,
    /// The lengths of the subject, predicate and object stacks when the triple started
    Triple([usize; 3]),
    Subject,
    Predicate,
    Object,
}

struct XmlInnerSolutionsParser {
    mapping: HashMap<OxString, usize>,
    state_stack: Vec<State>,
    new_bindings: Vec<Option<Term>>,
    current_var: Option<OxString>,
    term: Option<Term>,
    lang: Option<OxString>,
    #[cfg(feature = "sparql-12")]
    direction: Option<BaseDirection>,
    datatype: Option<NamedNode>,
    subject_stack: Vec<Term>,
    predicate_stack: Vec<Term>,
    object_stack: Vec<Term>,
    text_buffer: String,
    first_text_event_end: usize,
    last_text_event_start: Option<usize>,
    xml_version: XmlVersion,
}

impl XmlInnerSolutionsParser {
    fn stack_lengths(&self) -> [usize; 3] {
        [
            self.subject_stack.len(),
            self.predicate_stack.len(),
            self.object_stack.len(),
        ]
    }

    pub fn read_event(
        &mut self,
        event: Event<'_>,
    ) -> Result<Option<Vec<Option<Term>>>, QueryResultsParseError> {
        match event {
            Event::Start(event) => {
                self.text_buffer.clear();
                self.first_text_event_end = 0;
                self.last_text_event_start = None;
                match self.state_stack.last().ok_or_else(|| {
                    QueryResultsSyntaxError::msg(
                        "Extra XML is not allowed at the end of the document",
                    )
                })? {
                    State::Start => {
                        if event.local_name().into_inner() == "result" {
                            self.new_bindings = vec![None; self.mapping.len()];
                            self.state_stack.push(State::Result);
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(format!(
                                "Expecting <result>, found <{}>",
                                event.name().into_inner()
                            ))
                            .into())
                        }
                    }
                    State::Result => {
                        if event.local_name().into_inner() == "binding" {
                            let Some(attr) = event
                                .attributes()
                                .filter_map(Result::ok)
                                .find(|attr| attr.key.local_name().into_inner() == "name")
                            else {
                                return Err(QueryResultsSyntaxError::msg(
                                    "No name attribute found for the <binding> tag",
                                )
                                .into());
                            };
                            self.current_var = Some(
                                OxStr::from(attr.normalized_value(self.xml_version)?).into_owned(),
                            );
                            self.state_stack.push(State::Binding);
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(format!(
                                "Expecting <binding>, found <{}>",
                                event.name().into_inner()
                            ))
                            .into())
                        }
                    }
                    State::Binding | State::Subject | State::Predicate | State::Object => {
                        if self.term.is_some() {
                            return Err(QueryResultsSyntaxError::msg(
                                "There is already a value for the current binding",
                            )
                            .into());
                        }
                        if event.local_name().into_inner() == "uri" {
                            self.state_stack.push(State::Uri);
                            Ok(None)
                        } else if event.local_name().into_inner() == "bnode" {
                            self.state_stack.push(State::BNode);
                            Ok(None)
                        } else if event.local_name().into_inner() == "literal" {
                            for attr in event.attributes() {
                                let attr = attr.map_err(Error::from)?;
                                if attr.key.into_inner() == "xml:lang" {
                                    self.lang = Some(
                                        OxStr::from(attr.normalized_value(self.xml_version)?)
                                            .into_owned(),
                                    );
                                } else if attr.key.local_name().into_inner() == "datatype" {
                                    let iri = OxStr::from(attr.normalized_value(self.xml_version)?)
                                        .into_owned();
                                    self.datatype =
                                        Some(NamedNode::new(iri.clone()).map_err(|e| {
                                            QueryResultsSyntaxError::msg(format!(
                                                "Invalid datatype IRI '{iri}': {e}"
                                            ))
                                        })?);
                                }
                                #[cfg(feature = "sparql-12")]
                                if attr.key.into_inner() == "its:dir" {
                                    let value = attr.normalized_value(self.xml_version)?;
                                    self.direction = Some(if value == "ltr" {
                                        BaseDirection::Ltr
                                    } else if value == "rtl" {
                                        BaseDirection::Rtl
                                    } else {
                                        return Err(QueryResultsSyntaxError::msg(format!(
                                                    "Invalid its:dir value '{value}', expecting 'ltr' or 'rtl'"
                                                )).into());
                                    });
                                }
                            }
                            self.state_stack.push(State::Literal);
                            Ok(None)
                        } else if event.local_name().into_inner() == "triple" {
                            if self
                                .state_stack
                                .iter()
                                .filter(|s| matches!(s, State::Triple(_)))
                                .count()
                                >= MAX_NUMBER_OF_NESTED_TRIPLES
                            {
                                return Err(QueryResultsSyntaxError::msg(
                                    "Too many nested triple terms. The parser fails here to avoid a stack overflow.",
                                )
                                .into());
                            }
                            self.state_stack.push(State::Triple(self.stack_lengths()));
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(format!(
                                "Expecting <uri>, <bnode> or <literal> found <{}>",
                                event.name().into_inner()
                            ))
                            .into())
                        }
                    }
                    State::Triple(_) => {
                        if event.local_name().into_inner() == "subject" {
                            self.state_stack.push(State::Subject);
                            Ok(None)
                        } else if event.local_name().into_inner() == "predicate" {
                            self.state_stack.push(State::Predicate);
                            Ok(None)
                        } else if event.local_name().into_inner() == "object" {
                            self.state_stack.push(State::Object);
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(format!(
                                "Expecting <subject>, <predicate> or <object> found <{}>",
                                event.name().into_inner()
                            ))
                            .into())
                        }
                    }
                    State::Uri => Err(QueryResultsSyntaxError::msg(format!(
                        "<uri> must only contain a string, found <{}>",
                        event.name().into_inner()
                    ))
                    .into()),
                    State::BNode => Err(QueryResultsSyntaxError::msg(format!(
                        "<bnode> must only contain a string, found <{}>",
                        event.name().into_inner()
                    ))
                    .into()),
                    State::Literal => Err(QueryResultsSyntaxError::msg(format!(
                        "<literal> must only contain a string, found <{}>",
                        event.name().into_inner()
                    ))
                    .into()),
                }
            }
            Event::Text(event) => {
                let start = self.text_buffer.len();
                self.text_buffer
                    .push_str(&event.xml_content(self.xml_version));
                if start == 0 {
                    self.first_text_event_end = self.text_buffer.len();
                }
                self.last_text_event_start = Some(start);
                Ok(None)
            }
            Event::End(_) => {
                let state = self.state_stack.pop().ok_or_else(|| {
                    QueryResultsSyntaxError::msg(
                        "Extra XML is not allowed at the end of the document",
                    )
                })?;
                let start = self.first_text_event_end
                    - self.text_buffer[..self.first_text_event_end]
                        .trim_start_matches(['\t', '\n', '\r', ' '])
                        .len();
                let end = self
                    .last_text_event_start
                    .map_or(self.text_buffer.len(), |start| {
                        start
                            + self.text_buffer[start..]
                                .trim_end_matches(['\t', '\n', '\r', ' '])
                                .len()
                    });
                let value =
                    OxString::new_owned(self.text_buffer.get(start..end).unwrap_or_default());
                self.text_buffer.clear();
                self.first_text_event_end = 0;
                self.last_text_event_start = None;
                match state {
                    State::Start => Ok(None),
                    State::Result => Ok(Some(take(&mut self.new_bindings))),
                    State::Binding => {
                        if let Some(var) = &self.current_var {
                            if let Some(var) = self.mapping.get(var.as_str()) {
                                self.new_bindings[*var] = self.term.take()
                            } else {
                                return Err(
                                    QueryResultsSyntaxError::msg(format!("The variable '{var}' is used in a binding but not declared in the variables list")).into()
                                );
                            }
                        } else {
                            return Err(QueryResultsSyntaxError::msg(
                                "No name found for <binding> tag",
                            )
                            .into());
                        }
                        Ok(None)
                    }
                    State::Subject => {
                        if let Some(subject) = self.term.take() {
                            self.subject_stack.push(subject)
                        }
                        Ok(None)
                    }
                    State::Predicate => {
                        if let Some(predicate) = self.term.take() {
                            self.predicate_stack.push(predicate)
                        }
                        Ok(None)
                    }
                    State::Object => {
                        if let Some(object) = self.term.take() {
                            self.object_stack.push(object)
                        }
                        Ok(None)
                    }
                    State::Uri => {
                        self.term = Some(
                            NamedNode::new(value.clone())
                                .map_err(|e| {
                                    QueryResultsSyntaxError::msg(format!(
                                        "Invalid IRI value '{value}': {e}"
                                    ))
                                })?
                                .into(),
                        );
                        Ok(None)
                    }
                    State::BNode => {
                        self.term = Some(
                            if value.is_empty() {
                                BlankNode::default()
                            } else {
                                BlankNode::new(value.clone()).map_err(|e| {
                                    QueryResultsSyntaxError::msg(format!(
                                        "Invalid blank node value '{value}': {e}"
                                    ))
                                })?
                            }
                            .into(),
                        );
                        Ok(None)
                    }
                    State::Literal => {
                        self.term = Some(
                            build_literal(
                                value,
                                self.lang.take(),
                                #[cfg(feature = "sparql-12")]
                                self.direction.take(),
                                self.datatype.take(),
                            )?
                            .into(),
                        );
                        Ok(None)
                    }
                    State::Triple(lengths) => {
                        // exactly one of each, so a repeated child cannot leave a term for an enclosing triple
                        if self.stack_lengths() != lengths.map(|l| l + 1) {
                            return Err(QueryResultsSyntaxError::msg(
                                "A <triple> must contain exactly one <subject>, one <predicate> and one <object>",
                            )
                            .into());
                        }
                        #[cfg(feature = "sparql-12")]
                        if let (Some(subject), Some(predicate), Some(object)) = (
                            self.subject_stack.pop(),
                            self.predicate_stack.pop(),
                            self.object_stack.pop(),
                        ) {
                            self.term = Some(
                                Triple::new(
                                    match subject {
                                        Term::NamedNode(subject) => NamedOrBlankNode::from(subject),
                                        Term::BlankNode(subject) => NamedOrBlankNode::from(subject),
                                        Term::Triple(_) => {
                                            return Err(QueryResultsSyntaxError::msg(
                                                "The <subject> value cannot be a <triple>",
                                            )
                                            .into());
                                        }
                                        Term::Literal(_) => {
                                            return Err(QueryResultsSyntaxError::msg(
                                                "The <subject> value cannot be a <literal>",
                                            )
                                            .into());
                                        }
                                    },
                                    if let Term::NamedNode(predicate) = predicate {
                                        predicate
                                    } else {
                                        return Err(QueryResultsSyntaxError::msg(
                                            "The <predicate> value must be an <uri>",
                                        )
                                        .into());
                                    },
                                    object,
                                )
                                .into(),
                            );
                            Ok(None)
                        } else {
                            Err(QueryResultsSyntaxError::msg(
                                "A <triple> must contain a <subject>, a <predicate> and an <object>",
                            )
                                .into())
                        }
                        #[cfg(not(feature = "sparql-12"))]
                        {
                            Err(QueryResultsSyntaxError::msg(
                                "The <triple> tag is only supported in RDF 1.2",
                            )
                            .into())
                        }
                    }
                }
            }
            Event::Decl(event) => {
                self.xml_version = event.xml_version()?;
                Ok(None)
            }
            Event::Eof | Event::Comment(_) | Event::PI(_) | Event::DocType(_) => Ok(None),
            Event::GeneralRef(event) => {
                decode_xml_entity(&event, &mut self.text_buffer, self.xml_version)?;
                self.last_text_event_start = None;
                Ok(None)
            }
            Event::Empty(_) => unreachable!("Empty events are expended"),
            Event::CData(_) => Err(QueryResultsSyntaxError::msg(
                "<![CDATA[...]]> are not supported in SPARQL XML results",
            )
            .into()),
        }
    }

    /// Fails once if the document ends with the `<results>` or `<sparql>` tag still open, or with text after them.
    fn end(&mut self) -> Result<(), QueryResultsSyntaxError> {
        if !take(&mut self.state_stack).is_empty() {
            self.text_buffer.clear();
            Err(QueryResultsSyntaxError::msg(
                "Unexpected early file end. The <results> and <sparql> tags must be closed",
            ))
        } else if take(&mut self.text_buffer)
            .trim_matches(['\t', '\n', '\r', ' '])
            .is_empty()
        {
            Ok(())
        } else {
            Err(QueryResultsSyntaxError::msg(
                "Extra XML is not allowed at the end of the document",
            ))
        }
    }
}

fn build_literal(
    value: OxString,
    lang: Option<OxString>,
    #[cfg(feature = "sparql-12")] direction: Option<BaseDirection>,
    datatype: Option<NamedNode>,
) -> Result<Literal, QueryResultsSyntaxError> {
    if let Some(lang) = lang {
        #[cfg(feature = "sparql-12")]
        if let Some(direction) = direction {
            if let Some(datatype) = datatype {
                if datatype != rdf::DIR_LANG_STRING {
                    return Err(QueryResultsSyntaxError::msg(format!(
                        "its:dir value '{direction}' provided with the datatype {datatype}"
                    )));
                }
            }
            return Literal::new_directional_language_tagged(value, lang.clone(), direction)
                .map_err(|e| {
                    QueryResultsSyntaxError::msg(format!("Invalid xml:lang value '{lang}': {e}"))
                });
        }
        if let Some(datatype) = datatype {
            if datatype != rdf::LANG_STRING {
                return Err(QueryResultsSyntaxError::msg(format!(
                    "xml:lang value '{lang}' provided with the datatype {datatype}"
                )));
            }
        }
        Literal::new_language_tagged(value, lang.clone()).map_err(|e| {
            QueryResultsSyntaxError::msg(format!("Invalid xml:lang value '{lang}': {e}"))
        })
    } else {
        #[cfg(feature = "sparql-12")]
        if direction.is_some() {
            return Err(QueryResultsSyntaxError::msg(
                "its:dir can only be present alongside xml:lang",
            ));
        }
        if let Some(datatype) = datatype {
            Literal::new_typed(value, datatype)
                .map_err(|e| QueryResultsSyntaxError::msg(e.to_string()))
        } else {
            Ok(value.into())
        }
    }
}

/// Escapes characters to avoid parsing issues (<, >, &...) or normalization (\r, whitespace at the beginning or end...)
fn escape_including_bound_whitespaces(value: &str) -> Cow<'_, str> {
    let mut escaped = None;
    let mut previous_index = 0;
    let mut push_escaped = |escape: &'static str, c: char, i: usize| {
        let buf = escaped.get_or_insert_with(|| String::with_capacity(value.len()));
        buf.push_str(&value[previous_index..i]);
        buf.push_str(escape);
        previous_index = i + c.len_utf8();
    };

    for (i, c) in value.char_indices() {
        match c {
            '<' => push_escaped("&lt;", c, i),
            '>' => push_escaped("&gt;", c, i),
            '\'' => push_escaped("&apos;", c, i),
            '&' => push_escaped("&amp;", c, i),
            '"' => push_escaped("&quot;", c, i),
            '\r' => push_escaped("&#13;", c, i),
            '\u{85}' => push_escaped("&#133;", c, i),
            '\u{2028}' => push_escaped("&#8232;", c, i),
            '\t' if i == 0 || i == value.len() - 1 => push_escaped("&#9;", c, i),
            '\n' if i == 0 || i == value.len() - 1 => push_escaped("&#10;", c, i),
            ' ' if i == 0 || i == value.len() - 1 => push_escaped("&#32;", c, i),
            _ => (),
        }
    }
    if let Some(mut escaped) = escaped {
        escaped.push_str(&value[previous_index..]);
        escaped.into()
    } else {
        value.into()
    }
}

fn decode_xml_entity(
    event: &BytesRef<'_>,
    buffer: &mut String,
    xml_version: XmlVersion,
) -> Result<(), Error> {
    if let Some(char_ref) = event.resolve_char_ref()? {
        buffer.push(char_ref);
        return Ok(());
    }
    let reference = event.xml_content(xml_version);
    let Some(value) = resolve_xml_entity(&reference) else {
        return Err(EscapeError::UnrecognizedEntity(0..event.len(), reference.into()).into());
    };
    buffer.push_str(value);
    Ok(())
}

#[cfg(feature = "async-tokio")]
fn map_xml_error(error: Error) -> io::Error {
    match error {
        Error::Io(error) => {
            Arc::try_unwrap(error).unwrap_or_else(|error| io::Error::new(error.kind(), error))
        }
        _ => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNCLOSED_RESULTS: &str = r#"<sparql xmlns="http://www.w3.org/2005/sparql-results#"><head><variable name="s"/></head><results><result><binding name="s"><literal>one</literal></binding></result>"#;
    const INCOMPLETE_ENDS: [&str; 4] = [
        "",
        "</results>",
        "</results></sparql>junk",
        r#"<result><binding name="s"><literal>tw"#,
    ];

    #[test]
    fn slice_solutions_require_complete_document() {
        let data = format!("{UNCLOSED_RESULTS}</results></sparql>\n<!-- end --><?end?>\n");
        let SliceXmlQueryResultsParserOutput::Solutions { mut solutions, .. } =
            SliceXmlQueryResultsParserOutput::read(data.as_bytes()).unwrap()
        else {
            unreachable!()
        };
        assert!(solutions.parse_next().unwrap().is_some());
        assert!(solutions.parse_next().unwrap().is_none());

        for end in INCOMPLETE_ENDS {
            let data = format!("{UNCLOSED_RESULTS}{end}");
            let SliceXmlQueryResultsParserOutput::Solutions { mut solutions, .. } =
                SliceXmlQueryResultsParserOutput::read(data.as_bytes()).unwrap()
            else {
                unreachable!()
            };
            assert!(solutions.parse_next().unwrap().is_some());
            solutions.parse_next().unwrap_err();
            assert!(solutions.parse_next().unwrap().is_none());
        }
    }

    #[cfg(feature = "async-tokio")]
    #[tokio::test]
    async fn tokio_solutions_require_complete_document() {
        for end in INCOMPLETE_ENDS {
            let data = format!("{UNCLOSED_RESULTS}{end}");
            let TokioAsyncReaderXmlQueryResultsParserOutput::Solutions { mut solutions, .. } =
                TokioAsyncReaderXmlQueryResultsParserOutput::read(data.as_bytes())
                    .await
                    .unwrap()
            else {
                unreachable!()
            };
            assert!(solutions.parse_next().await.unwrap().is_some());
            solutions.parse_next().await.unwrap_err();
            assert!(solutions.parse_next().await.unwrap().is_none());
        }
    }
}
