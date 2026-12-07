use crate::context::has_keyword_form;
use crate::error::JsonLdPrefixError;
#[cfg(feature = "async-tokio")]
use json_event_parser::TokioAsyncWriterJsonSerializer;
use json_event_parser::{JsonEvent, WriterJsonSerializer};
use oxiri::{Iri, IriParseError};
#[cfg(feature = "rdf-12")]
use oxrdf::BaseDirection;
use oxrdf::vocab::xsd;
use oxrdf::{GraphName, NamedNode, NamedOrBlankNode, Quad, Term, Triple};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::io::Write;
#[cfg(feature = "async-tokio")]
use tokio::io::AsyncWrite;

/// A [JSON-LD](https://www.w3.org/TR/json-ld/) serializer.
///
/// Returns [Streaming JSON-LD](https://www.w3.org/TR/json-ld11-streaming/).
///
/// It does not implement exactly the [RDF as JSON-LD Algorithm](https://www.w3.org/TR/json-ld-api/#serialize-rdf-as-json-ld-algorithm)
/// to be a streaming serializer but aims at being close to it.
/// Features like `@json` and `@list` generation are not implemented.
///
/// ```
/// use oxrdf::{GraphName, Literal, NamedNode, Quad};
/// use oxrdf::vocab::rdf;
/// use oxjsonld::JsonLdSerializer;
///
/// let mut serializer = JsonLdSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
///     GraphName::DefaultGraph
/// ))?;
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
///     GraphName::DefaultGraph
/// ))?;
/// assert_eq!(
///     b"{\"@context\":{\"schema\":\"http://schema.org/\"},\"@graph\":[{\"@id\":\"http://example.com#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"http://schema.org/Person\"}],\"http://schema.org/name\":[{\"@language\":\"en\",\"@value\":\"Foo Bar\"}]}]}",
///     serializer.finish()?.as_slice()
/// );
/// # Result::<_, Box<dyn std::error::Error>>::Ok(())
/// ```
#[derive(Default, Clone)]
#[must_use]
pub struct JsonLdSerializer {
    prefixes: BTreeMap<String, String>,
    base_iri: Option<Iri<String>>,
}

impl JsonLdSerializer {
    /// Builds a new [`JsonLdSerializer`].
    #[inline]
    pub fn new() -> Self {
        Self {
            prefixes: BTreeMap::new(),
            base_iri: None,
        }
    }

    /// Adds a prefix to the JSON-LD context. Use an empty name to set `@vocab`.
    ///
    /// Returns an error if the name looks like a keyword, contains a colon or slash,
    /// or the mapping is not an absolute IRI.
    pub fn with_prefix(
        mut self,
        prefix_name: &str,
        prefix_iri: &str,
    ) -> Result<Self, JsonLdPrefixError> {
        if has_keyword_form(prefix_name) || prefix_name.contains([':', '/']) {
            return Err(JsonLdPrefixError::InvalidName(prefix_name.into()));
        }
        self.prefixes.insert(
            prefix_name.into(),
            Iri::parse(prefix_iri.into())?.into_inner(),
        );
        Ok(self)
    }

    /// Allows to set the base IRI for serialization.
    ///
    /// Corresponds to the [`base` option from the algorithm specification](https://www.w3.org/TR/json-ld-api/#dom-jsonldoptions-base).
    /// ```
    /// use oxrdf::{GraphName, NamedNode, Quad};
    /// use oxjsonld::JsonLdSerializer;
    ///
    /// let mut serializer = JsonLdSerializer::new()
    ///     .with_base_iri("http://example.com")?
    ///     .with_prefix("ex", "http://example.com/ns#")?
    ///     .for_writer(Vec::new());
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")?,
    ///     NamedNode::new("http://example.com/ns#Person")?,
    ///     GraphName::DefaultGraph
    /// ))?;
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://example.com/ns#parent")?,
    ///     NamedNode::new("http://example.com#other")?,
    ///     GraphName::DefaultGraph
    /// ))?;
    /// assert_eq!(
    ///     b"{\"@context\":{\"@base\":\"http://example.com\",\"ex\":\"http://example.com/ns#\"},\"@graph\":[{\"@id\":\"#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"/ns#Person\"}],\"http://example.com/ns#parent\":[{\"@id\":\"#other\"}]}]}",
    ///     serializer.finish()?.as_slice()
    /// );
    /// # Result::<_,Box<dyn std::error::Error>>::Ok(())
    /// ```
    #[inline]
    pub fn with_base_iri(mut self, base_iri: &str) -> Result<Self, IriParseError> {
        self.base_iri = Some(Iri::parse(base_iri.into())?);
        Ok(self)
    }

    /// Serializes a JSON-LD file to a [`Write`] implementation.
    ///
    /// This writer does unbuffered writes.
    ///
    /// ```
    /// use oxrdf::{GraphName, Literal, NamedNode, Quad};
    /// use oxrdf::vocab::rdf;
    /// use oxjsonld::JsonLdSerializer;
    ///
    /// let mut serializer = JsonLdSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     rdf::TYPE,
    ///     NamedNode::new("http://schema.org/Person")?,
    ///     GraphName::DefaultGraph
    /// ))?;
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://schema.org/name")?,
    ///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
    ///     GraphName::DefaultGraph
    /// ))?;
    /// assert_eq!(
    ///     b"{\"@context\":{\"schema\":\"http://schema.org/\"},\"@graph\":[{\"@id\":\"http://example.com#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"http://schema.org/Person\"}],\"http://schema.org/name\":[{\"@language\":\"en\",\"@value\":\"Foo Bar\"}]}]}",
    ///     serializer.finish()?.as_slice()
    /// );
    /// # Result::<_, Box<dyn std::error::Error>>::Ok(())
    /// ```
    pub fn for_writer<W: Write>(self, writer: W) -> WriterJsonLdSerializer<W> {
        WriterJsonLdSerializer {
            writer: WriterJsonSerializer::new(writer),
            inner: self.inner_writer(),
        }
    }

    /// Serializes a JSON-LD file to a [`AsyncWrite`] implementation.
    ///
    /// This writer does unbuffered writes.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use oxrdf::{NamedNode, Quad, Literal, GraphName};
    /// use oxrdf::vocab::rdf;
    /// use oxjsonld::JsonLdSerializer;
    ///
    /// let mut serializer = JsonLdSerializer::new().with_prefix("schema", "http://schema.org/")?.for_tokio_async_writer(Vec::new());
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     rdf::TYPE,
    ///     NamedNode::new("http://schema.org/Person")?,
    ///     GraphName::DefaultGraph
    /// )).await?;
    /// serializer.serialize_quad(&Quad::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://schema.org/name")?,
    ///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
    ///     GraphName::DefaultGraph
    /// )).await?;
    /// assert_eq!(
    ///     b"{\"@context\":{\"schema\":\"http://schema.org/\"},\"@graph\":[{\"@id\":\"http://example.com#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"http://schema.org/Person\"}],\"http://schema.org/name\":[{\"@language\":\"en\",\"@value\":\"Foo Bar\"}]}]}",
    ///     serializer.finish().await?.as_slice()
    /// );
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "async-tokio")]
    pub fn for_tokio_async_writer<W: AsyncWrite + Unpin>(
        self,
        writer: W,
    ) -> TokioAsyncWriterJsonLdSerializer<W> {
        TokioAsyncWriterJsonLdSerializer {
            writer: TokioAsyncWriterJsonSerializer::new(writer),
            inner: self.inner_writer(),
        }
    }

    fn inner_writer(self) -> InnerJsonLdWriter {
        InnerJsonLdWriter {
            started: false,
            current_graph_name: None,
            current_subject: None,
            current_predicate: None,
            emitted_predicates: BTreeSet::new(),
            prefixes: self.prefixes,
            base_iri: self.base_iri,
        }
    }
}

/// Serializes a JSON-LD file to a [`Write`] implementation.
///
/// Can be built using [`JsonLdSerializer::for_writer`].
///
/// ```
/// use oxrdf::{GraphName, Literal, NamedNode, Quad};
/// use oxrdf::vocab::rdf;
/// use oxjsonld::JsonLdSerializer;
///
/// let mut serializer = JsonLdSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
///     GraphName::DefaultGraph
/// ))?;
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
///     GraphName::DefaultGraph
/// ))?;
/// assert_eq!(
///     b"{\"@context\":{\"schema\":\"http://schema.org/\"},\"@graph\":[{\"@id\":\"http://example.com#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"http://schema.org/Person\"}],\"http://schema.org/name\":[{\"@language\":\"en\",\"@value\":\"Foo Bar\"}]}]}",
///     serializer.finish()?.as_slice()
/// );
/// # Result::<_, Box<dyn std::error::Error>>::Ok(())
/// ```
#[must_use]
pub struct WriterJsonLdSerializer<W: Write> {
    writer: WriterJsonSerializer<W>,
    inner: InnerJsonLdWriter,
}

impl<W: Write> WriterJsonLdSerializer<W> {
    /// Serializes an extra quad.
    pub fn serialize_quad(&mut self, quad: &Quad) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_quad(
            &quad.subject,
            &quad.predicate,
            &quad.object,
            &quad.graph_name,
            &mut buffer,
        )?;
        self.flush_buffer(&mut buffer)
    }

    #[doc(hidden)]
    pub fn serialize_triple(&mut self, triple: &Triple) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_quad(
            &triple.subject,
            &triple.predicate,
            &triple.object,
            &GraphName::DefaultGraph,
            &mut buffer,
        )?;
        self.flush_buffer(&mut buffer)
    }

    /// Ends the write process and returns the underlying [`Write`].
    pub fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::new();
        self.inner.finish(&mut buffer);
        self.flush_buffer(&mut buffer)?;
        self.writer.finish()
    }

    fn flush_buffer(&mut self, buffer: &mut Vec<JsonEvent<'_>>) -> io::Result<()> {
        for event in buffer.drain(0..) {
            self.writer.serialize_event(event)?;
        }
        Ok(())
    }
}

/// Serializes a JSON-LD file to a [`AsyncWrite`] implementation.
///
/// Can be built using [`JsonLdSerializer::for_tokio_async_writer`].
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use oxrdf::{NamedNode, Quad, Literal, GraphName};
/// use oxrdf::vocab::rdf;
/// use oxjsonld::JsonLdSerializer;
///
/// let mut serializer = JsonLdSerializer::new().with_prefix("schema", "http://schema.org/")?.for_tokio_async_writer(Vec::new());
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
///     GraphName::DefaultGraph
/// )).await?;
/// serializer.serialize_quad(&Quad::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
///     GraphName::DefaultGraph
/// )).await?;
/// assert_eq!(
///     b"{\"@context\":{\"schema\":\"http://schema.org/\"},\"@graph\":[{\"@id\":\"http://example.com#me\",\"http://www.w3.org/1999/02/22-rdf-syntax-ns#type\":[{\"@id\":\"http://schema.org/Person\"}],\"http://schema.org/name\":[{\"@language\":\"en\",\"@value\":\"Foo Bar\"}]}]}",
///     serializer.finish().await?.as_slice()
/// );
/// # Ok(())
/// # }
/// ```
#[cfg(feature = "async-tokio")]
#[must_use]
pub struct TokioAsyncWriterJsonLdSerializer<W: AsyncWrite + Unpin> {
    writer: TokioAsyncWriterJsonSerializer<W>,
    inner: InnerJsonLdWriter,
}

#[cfg(feature = "async-tokio")]
impl<W: AsyncWrite + Unpin> TokioAsyncWriterJsonLdSerializer<W> {
    /// Serializes an extra quad.
    pub async fn serialize_quad(&mut self, quad: &Quad) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_quad(
            &quad.subject,
            &quad.predicate,
            &quad.object,
            &quad.graph_name,
            &mut buffer,
        )?;
        self.flush_buffer(&mut buffer).await
    }

    #[doc(hidden)]
    pub async fn serialize_triple(&mut self, triple: &Triple) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_quad(
            &triple.subject,
            &triple.predicate,
            &triple.object,
            &GraphName::DefaultGraph,
            &mut buffer,
        )?;
        self.flush_buffer(&mut buffer).await
    }

    /// Ends the write process and returns the underlying [`Write`].
    pub async fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::new();
        self.inner.finish(&mut buffer);
        self.flush_buffer(&mut buffer).await?;
        self.writer.finish()
    }

    async fn flush_buffer(&mut self, buffer: &mut Vec<JsonEvent<'_>>) -> io::Result<()> {
        for event in buffer.drain(0..) {
            self.writer.serialize_event(event).await?;
        }
        Ok(())
    }
}

pub struct InnerJsonLdWriter {
    started: bool,
    current_graph_name: Option<GraphName>,
    current_subject: Option<NamedOrBlankNode>,
    current_predicate: Option<NamedNode>,
    emitted_predicates: BTreeSet<NamedNode>,
    prefixes: BTreeMap<String, String>,
    base_iri: Option<Iri<String>>,
}

impl InnerJsonLdWriter {
    fn serialize_quad<'a>(
        &mut self,
        subject: &'a NamedOrBlankNode,
        predicate: &'a NamedNode,
        object: &'a Term,
        graph_name: &'a GraphName,
        output: &mut Vec<JsonEvent<'a>>,
    ) -> io::Result<()> {
        if !self.started {
            self.serialize_start(output);
            self.started = true;
        }

        let conflicting_graph_prefix = if let GraphName::NamedNode(iri) = graph_name {
            self.conflicting_prefix(iri.as_str())
        } else {
            None
        };
        let conflicting_subject_prefix = if let NamedOrBlankNode::NamedNode(iri) = subject {
            self.conflicting_prefix(iri.as_str())
                .filter(|prefix| Some(*prefix) != conflicting_graph_prefix)
        } else {
            None
        };
        let inherited_prefixes = [conflicting_graph_prefix, conflicting_subject_prefix];
        let conflicting_predicate_prefix = self
            .conflicting_prefix(predicate.as_str())
            .filter(|prefix| !inherited_prefixes.contains(&Some(*prefix)));

        if self
            .current_graph_name
            .as_ref()
            .is_some_and(|current_graph_name| current_graph_name != graph_name)
        {
            self.close_graph_node(output);
        } else if self
            .current_subject
            .as_ref()
            .is_some_and(|current_subject| current_subject != subject)
        {
            self.close_subject_node(output);
        } else if let Some(previous_predicate) = self
            .current_predicate
            .take_if(|previous_predicate| previous_predicate != predicate)
        {
            let previous_prefix = self
                .conflicting_prefix(previous_predicate.as_str())
                .filter(|prefix| !inherited_prefixes.contains(&Some(*prefix)));
            if previous_prefix != conflicting_predicate_prefix
                || self.emitted_predicates.contains(predicate)
            {
                self.close_subject_node(output);
            } else {
                output.push(JsonEvent::EndArray);
                self.emitted_predicates.insert(previous_predicate);
            }
        }

        if self.current_graph_name.is_none() {
            if !graph_name.is_default_graph() {
                // We open a new graph name
                output.push(JsonEvent::StartObject);
                if let Some(conflicting_prefix) = conflicting_graph_prefix {
                    Self::serialize_prefix_override([conflicting_prefix], output);
                }
                output.push(JsonEvent::ObjectKey("@id".into()));
                output.push(JsonEvent::String(match &graph_name {
                    GraphName::NamedNode(iri) => self.named_node_id_value(iri),
                    GraphName::BlankNode(bnode) => bnode.to_string().into(),
                    GraphName::DefaultGraph => unreachable!(),
                }));
                output.push(JsonEvent::ObjectKey("@graph".into()));
                output.push(JsonEvent::StartArray);
            }
            self.current_graph_name = Some(graph_name.clone());
        }

        // We open a new subject block if useful (ie. new subject or already used predicate)
        if self.current_subject.is_none() {
            output.push(JsonEvent::StartObject);
            if conflicting_subject_prefix.is_some() || conflicting_predicate_prefix.is_some() {
                Self::serialize_prefix_override(
                    [conflicting_subject_prefix, conflicting_predicate_prefix]
                        .into_iter()
                        .flatten(),
                    output,
                );
            }
            output.push(JsonEvent::ObjectKey("@id".into()));
            output.push(JsonEvent::String(match &subject {
                NamedOrBlankNode::NamedNode(iri) => self.named_node_id_value(iri),
                NamedOrBlankNode::BlankNode(bnode) => bnode.to_string().into(),
            }));
            self.current_subject = Some(subject.clone());
        }

        // We open a predicate key
        if self.current_predicate.is_none() {
            output.push(JsonEvent::ObjectKey(
                // TODO: use @type
                predicate.as_str().into(), // TODO: prefixes including @vocab
            ));
            output.push(JsonEvent::StartArray);
            self.current_predicate = Some(predicate.clone());
        }

        self.serialize_term(
            object,
            [
                conflicting_graph_prefix,
                conflicting_subject_prefix,
                conflicting_predicate_prefix,
            ],
            output,
        )
    }

    fn close_subject_node(&mut self, output: &mut Vec<JsonEvent<'_>>) {
        if self.current_subject.take().is_some() {
            output.push(JsonEvent::EndArray);
            output.push(JsonEvent::EndObject);
            self.current_predicate = None;
            self.emitted_predicates.clear();
        }
    }

    fn close_graph_node(&mut self, output: &mut Vec<JsonEvent<'_>>) {
        self.close_subject_node(output);
        if self
            .current_graph_name
            .take()
            .is_some_and(|graph| !graph.is_default_graph())
        {
            output.push(JsonEvent::EndArray);
            output.push(JsonEvent::EndObject);
        }
    }

    fn conflicting_prefix<'a>(&self, iri: &'a str) -> Option<&'a str> {
        let (scheme, suffix) = iri.split_once(':')?;
        (!scheme.is_empty()
            && scheme != "_"
            && !suffix.starts_with("//")
            && self.prefixes.contains_key(scheme))
        .then_some(scheme)
    }

    fn serialize_prefix_override<'a>(
        prefixes: impl IntoIterator<Item = &'a str>,
        output: &mut Vec<JsonEvent<'_>>,
    ) {
        output.push(JsonEvent::ObjectKey("@context".into()));
        output.push(JsonEvent::StartObject);
        for prefix in prefixes {
            output.push(JsonEvent::ObjectKey(prefix.to_owned().into()));
            output.push(JsonEvent::Null);
        }
        output.push(JsonEvent::EndObject);
    }

    fn serialize_start(&self, output: &mut Vec<JsonEvent<'_>>) {
        if self.base_iri.is_some() || !self.prefixes.is_empty() {
            output.push(JsonEvent::StartObject);
            output.push(JsonEvent::ObjectKey("@context".into()));
            // Define ambiguous namespaces before the configured prefixes are in scope.
            // These terms start with a colon, so they cannot be used as prefixes.
            let needs_namespace_term = |prefix: &str, iri: &str| {
                !prefix.is_empty() && self.conflicting_prefix(iri).is_some()
            };
            let mut ambiguous_namespaces = self
                .prefixes
                .iter()
                .filter(|(prefix, iri)| needs_namespace_term(prefix, iri))
                .peekable();
            let has_ambiguous_namespaces = ambiguous_namespaces.peek().is_some();
            if has_ambiguous_namespaces {
                output.push(JsonEvent::StartArray);
                output.push(JsonEvent::StartObject);
                for (prefix, iri) in ambiguous_namespaces {
                    output.push(JsonEvent::ObjectKey(format!(":{prefix}").into()));
                    output.push(JsonEvent::String(iri.clone().into()));
                }
                output.push(JsonEvent::EndObject);
            }
            output.push(JsonEvent::StartObject);
            if let Some(base_iri) = &self.base_iri {
                output.push(JsonEvent::ObjectKey("@base".into()));
                output.push(JsonEvent::String(base_iri.to_string().into()));
            }
            for (prefix, iri) in &self.prefixes {
                output.push(JsonEvent::ObjectKey(if prefix.is_empty() {
                    "@vocab".into()
                } else {
                    prefix.clone().into()
                }));
                let value = if needs_namespace_term(prefix, iri) {
                    format!(":{prefix}")
                } else {
                    iri.clone()
                };
                output.push(JsonEvent::String(value.into()));
            }
            output.push(JsonEvent::EndObject);
            if has_ambiguous_namespaces {
                output.push(JsonEvent::EndArray);
            }
            output.push(JsonEvent::ObjectKey("@graph".into()));
        }
        output.push(JsonEvent::StartArray);
    }

    fn serialize_term<'a>(
        &self,
        term: &'a Term,
        disabled_prefixes: [Option<&str>; 3],
        output: &mut Vec<JsonEvent<'a>>,
    ) -> io::Result<()> {
        output.push(JsonEvent::StartObject);
        #[cfg_attr(feature = "rdf-12", expect(clippy::match_wildcard_for_single_variants))]
        #[cfg_attr(not(feature = "rdf-12"), expect(unreachable_patterns))]
        match term {
            Term::NamedNode(iri) => {
                self.serialize_iri_value(
                    "@id",
                    self.named_node_id_value(iri),
                    disabled_prefixes,
                    output,
                );
            }
            Term::BlankNode(bnode) => {
                output.push(JsonEvent::ObjectKey("@id".into()));
                output.push(JsonEvent::String(bnode.to_string().into()));
            }
            Term::Literal(literal) => {
                if let Some(language) = literal.language() {
                    output.push(JsonEvent::ObjectKey("@language".into()));
                    output.push(JsonEvent::String(language.into()));
                    #[cfg(feature = "rdf-12")]
                    if let Some(direction) = literal.direction() {
                        output.push(JsonEvent::ObjectKey("@direction".into()));
                        output.push(JsonEvent::String(
                            match direction {
                                BaseDirection::Ltr => "ltr",
                                BaseDirection::Rtl => "rtl",
                            }
                            .into(),
                        ));
                    }
                } else if *literal.datatype() != xsd::STRING {
                    self.serialize_iri_value(
                        "@type",
                        Self::named_node_type_value(literal.datatype()).into(),
                        disabled_prefixes,
                        output,
                    );
                }
                output.push(JsonEvent::ObjectKey("@value".into()));
                output.push(JsonEvent::String(literal.value().into()));
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "JSON-LD does not support RDF 1.2 yet",
                ));
            }
        }
        output.push(JsonEvent::EndObject);
        Ok(())
    }

    fn serialize_iri_value<'a>(
        &self,
        key: &'static str,
        iri: Cow<'a, str>,
        disabled_prefixes: [Option<&str>; 3],
        output: &mut Vec<JsonEvent<'a>>,
    ) {
        if let Some(prefix) = self
            .conflicting_prefix(&iri)
            .filter(|prefix| !disabled_prefixes.contains(&Some(*prefix)))
        {
            Self::serialize_prefix_override([prefix], output);
        }
        output.push(JsonEvent::ObjectKey(key.into()));
        output.push(JsonEvent::String(iri));
    }

    fn named_node_id_value<'a>(&self, iri: &'a NamedNode) -> Cow<'a, str> {
        if let Some(base_iri) = &self.base_iri {
            if let Ok(relative) = base_iri.relativize(&Iri::parse_unchecked(iri.as_str())) {
                let relative = relative.into_inner();
                // We check the relative IRI is not considered as absolute or a keyword by IRI expansion
                if !relative
                    .split_once(':')
                    .is_some_and(|(prefix, suffix)| prefix == "_" || suffix.starts_with("//"))
                    && !has_keyword_form(&relative)
                {
                    return relative.into();
                }
            }
        }
        iri.as_str().into()
    }

    fn named_node_type_value(iri: &NamedNode) -> &str {
        iri.as_str() // TODO: use prefixes?
    }

    fn finish(&mut self, output: &mut Vec<JsonEvent<'static>>) {
        if !self.started {
            self.serialize_start(output);
        }
        self.close_graph_node(output);
        output.push(JsonEvent::EndArray);
        if self.base_iri.is_some() || !self.prefixes.is_empty() {
            output.push(JsonEvent::EndObject);
        }
    }
}
