use crate::error::RdfXmlPrefixError;
use crate::utils::*;
use oxiri::{Iri, IriParseError};
#[cfg(feature = "rdf-12")]
use oxrdf::BaseDirection;
use oxrdf::vocab::{rdf, xsd};
use oxrdf::{NamedNode, NamedOrBlankNode, Term, Triple};
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io;
use std::io::Write;
#[cfg(feature = "async-tokio")]
use tokio::io::AsyncWrite;

/// A [RDF/XML](https://www.w3.org/TR/rdf-syntax-grammar/) serializer.
///
/// ```
/// use oxrdf::{Literal, NamedNode, Triple};
/// use oxrdf::vocab::rdf;
/// use oxrdfxml::RdfXmlSerializer;
///
/// let mut serializer = RdfXmlSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
/// ))?;
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
/// ))?;
/// assert_eq!(
///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:schema=\"http://schema.org/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<schema:Person rdf:about=\"http://example.com#me\">\n\t\t<schema:name xml:lang=\"en\">Foo Bar</schema:name>\n\t</schema:Person>\n</rdf:RDF>",
///     serializer.finish()?.as_slice()
/// );
/// # Result::<_, Box<dyn std::error::Error>>::Ok(())
/// ```
#[derive(Default, Clone)]
#[must_use]
pub struct RdfXmlSerializer {
    prefixes: BTreeMap<String, String>,
    base_iri: Option<Iri<String>>,
}

impl RdfXmlSerializer {
    /// Builds a new [`RdfXmlSerializer`].
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a namespace prefix. Use an empty name to declare the default namespace.
    ///
    /// Returns an error for an invalid XML prefix, namespace IRI, or reserved namespace binding.
    pub fn with_prefix(
        mut self,
        prefix_name: &str,
        prefix_iri: &str,
    ) -> Result<Self, RdfXmlPrefixError> {
        if !prefix_name.is_empty() && !is_nc_name(prefix_name) {
            return Err(RdfXmlPrefixError::InvalidName(prefix_name.into()));
        }
        let prefix_iri = Iri::parse(prefix_iri)?.into_inner();
        if prefix_name == "xmlns"
            || prefix_iri == "http://www.w3.org/2000/xmlns/"
            || (prefix_name == "xml") != (prefix_iri == "http://www.w3.org/XML/1998/namespace")
        {
            return Err(RdfXmlPrefixError::InvalidNamespaceBinding {
                prefix: prefix_name.into(),
                iri: prefix_iri.into(),
            });
        }
        if prefix_name == "oxprefix" {
            return Ok(self); // It is reserved
        }
        self.prefixes.insert(prefix_name.into(), prefix_iri.into());
        Ok(self)
    }

    /// ```
    /// use oxrdf::{NamedNode, Triple};
    /// use oxrdfxml::RdfXmlSerializer;
    ///
    /// let mut serializer = RdfXmlSerializer::new()
    ///     .with_base_iri("http://example.com")?
    ///     .with_prefix("ex", "http://example.com/ns#")?
    ///     .for_writer(Vec::new());
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")?,
    ///     NamedNode::new("http://example.com/ns#Person")?,
    /// ))?;
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://example.com/ns#parent")?,
    ///     NamedNode::new("http://example.com#other")?,
    /// ))?;
    /// assert_eq!(
    ///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xml:base=\"http://example.com\" xmlns:ex=\"http://example.com/ns#\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<ex:Person rdf:about=\"#me\">\n\t\t<ex:parent rdf:resource=\"#other\"/>\n\t</ex:Person>\n</rdf:RDF>",
    ///     serializer.finish()?.as_slice()
    /// );
    /// # Result::<_,Box<dyn std::error::Error>>::Ok(())
    /// ```
    #[inline]
    pub fn with_base_iri(mut self, base_iri: &str) -> Result<Self, IriParseError> {
        self.base_iri = Some(Iri::parse(base_iri.into())?);
        Ok(self)
    }

    /// Serializes a RDF/XML file to a [`Write`] implementation.
    ///
    /// This writer does unbuffered writes.
    ///
    /// ```
    /// use oxrdf::{Literal, NamedNode, Triple};
    /// use oxrdf::vocab::rdf;
    /// use oxrdfxml::RdfXmlSerializer;
    ///
    /// let mut serializer = RdfXmlSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     rdf::TYPE,
    ///     NamedNode::new("http://schema.org/Person")?,
    /// ))?;
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://schema.org/name")?,
    ///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
    /// ))?;
    /// assert_eq!(
    ///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:schema=\"http://schema.org/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<schema:Person rdf:about=\"http://example.com#me\">\n\t\t<schema:name xml:lang=\"en\">Foo Bar</schema:name>\n\t</schema:Person>\n</rdf:RDF>",
    ///     serializer.finish()?.as_slice()
    /// );
    /// # Result::<_, Box<dyn std::error::Error>>::Ok(())
    /// ```
    pub fn for_writer<W: Write>(self, writer: W) -> WriterRdfXmlSerializer<W> {
        WriterRdfXmlSerializer {
            writer: Writer::new_with_indent(writer, '\t', 1),
            inner: self.inner_writer(),
        }
    }

    /// Serializes a RDF/XML file to a [`AsyncWrite`] implementation.
    ///
    /// This writer does unbuffered writes.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use oxrdf::{NamedNode, Triple, Literal};
    /// use oxrdf::vocab::rdf;
    /// use oxrdfxml::RdfXmlSerializer;
    ///
    /// let mut serializer = RdfXmlSerializer::new().with_prefix("schema", "http://schema.org/")?.for_tokio_async_writer(Vec::new());
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     rdf::TYPE,
    ///     NamedNode::new("http://schema.org/Person")?,
    /// )).await?;
    /// serializer.serialize_triple(&Triple::new(
    ///     NamedNode::new("http://example.com#me")?,
    ///     NamedNode::new("http://schema.org/name")?,
    ///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
    /// )).await?;
    /// assert_eq!(
    ///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:schema=\"http://schema.org/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<schema:Person rdf:about=\"http://example.com#me\">\n\t\t<schema:name xml:lang=\"en\">Foo Bar</schema:name>\n\t</schema:Person>\n</rdf:RDF>",
    ///     serializer.finish().await?.as_slice()
    /// );
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "async-tokio")]
    pub fn for_tokio_async_writer<W: AsyncWrite + Unpin>(
        self,
        writer: W,
    ) -> TokioAsyncWriterRdfXmlSerializer<W> {
        TokioAsyncWriterRdfXmlSerializer {
            writer: Writer::new_with_indent(writer, '\t', 1),
            inner: self.inner_writer(),
        }
    }

    fn inner_writer(mut self) -> InnerRdfXmlWriter {
        // Makes sure 'rdf' and 'its' are the proper prefixes, by first removing them
        self.prefixes.remove("rdf");
        self.prefixes.remove("its");
        let custom_default_prefix = self.prefixes.contains_key("");
        // The serializer want to have the URL first, we swap
        let mut prefixes = self
            .prefixes
            .into_iter()
            .map(|(key, value)| (value, key))
            .collect::<BTreeMap<_, _>>();
        prefixes.insert(
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#".into(),
            "rdf".into(),
        );
        prefixes.insert("http://www.w3.org/2005/11/its".into(), "its".into());
        InnerRdfXmlWriter {
            current_subject: None,
            custom_default_prefix,
            prefixes_by_iri: prefixes,
            base_iri: self.base_iri,
        }
    }
}

/// Serializes a RDF/XML file to a [`Write`] implementation.
///
/// Can be built using [`RdfXmlSerializer::for_writer`].
///
/// ```
/// use oxrdf::{Literal, NamedNode, Triple};
/// use oxrdf::vocab::rdf;
/// use oxrdfxml::RdfXmlSerializer;
///
/// let mut serializer = RdfXmlSerializer::new().with_prefix("schema", "http://schema.org/")?.for_writer(Vec::new());
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
/// ))?;
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
/// ))?;
/// assert_eq!(
///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:schema=\"http://schema.org/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<schema:Person rdf:about=\"http://example.com#me\">\n\t\t<schema:name xml:lang=\"en\">Foo Bar</schema:name>\n\t</schema:Person>\n</rdf:RDF>",
///     serializer.finish()?.as_slice()
/// );
/// # Result::<_, Box<dyn std::error::Error>>::Ok(())
/// ```
#[must_use]
pub struct WriterRdfXmlSerializer<W: Write> {
    writer: Writer<W>,
    inner: InnerRdfXmlWriter,
}

impl<W: Write> WriterRdfXmlSerializer<W> {
    /// Serializes an extra triple.
    pub fn serialize_triple(&mut self, t: &Triple) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_triple(t, &mut buffer)?;
        self.flush_buffer(buffer)
    }

    /// Ends the write process and returns the underlying [`Write`].
    pub fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::new();
        self.inner.finish(&mut buffer);
        self.flush_buffer(buffer)?;
        Ok(self.writer.into_inner())
    }

    fn flush_buffer(&mut self, buffer: Vec<Event<'_>>) -> io::Result<()> {
        for event in buffer {
            self.writer.write_event(event)?;
        }
        Ok(())
    }
}

/// Serializes a RDF/XML file to a [`AsyncWrite`] implementation.
///
/// Can be built using [`RdfXmlSerializer::for_tokio_async_writer`].
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use oxrdf::{NamedNode, Triple, Literal};
/// use oxrdf::vocab::rdf;
/// use oxrdfxml::RdfXmlSerializer;
///
/// let mut serializer = RdfXmlSerializer::new().with_prefix("schema", "http://schema.org/")?.for_tokio_async_writer(Vec::new());
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     rdf::TYPE,
///     NamedNode::new("http://schema.org/Person")?,
/// )).await?;
/// serializer.serialize_triple(&Triple::new(
///     NamedNode::new("http://example.com#me")?,
///     NamedNode::new("http://schema.org/name")?,
///     Literal::new_language_tagged_unchecked("Foo Bar", "en"),
/// )).await?;
/// assert_eq!(
///     b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:schema=\"http://schema.org/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<schema:Person rdf:about=\"http://example.com#me\">\n\t\t<schema:name xml:lang=\"en\">Foo Bar</schema:name>\n\t</schema:Person>\n</rdf:RDF>",
///     serializer.finish().await?.as_slice()
/// );
/// # Ok(())
/// # }
/// ```
#[cfg(feature = "async-tokio")]
#[must_use]
pub struct TokioAsyncWriterRdfXmlSerializer<W: AsyncWrite + Unpin> {
    writer: Writer<W>,
    inner: InnerRdfXmlWriter,
}

#[cfg(feature = "async-tokio")]
impl<W: AsyncWrite + Unpin> TokioAsyncWriterRdfXmlSerializer<W> {
    /// Serializes an extra triple.
    pub async fn serialize_triple(&mut self, t: &Triple) -> io::Result<()> {
        let mut buffer = Vec::new();
        self.inner.serialize_triple(t, &mut buffer)?;
        self.flush_buffer(buffer).await
    }

    /// Ends the write process and returns the underlying [`Write`].
    pub async fn finish(mut self) -> io::Result<W> {
        let mut buffer = Vec::new();
        self.inner.finish(&mut buffer);
        self.flush_buffer(buffer).await?;
        Ok(self.writer.into_inner())
    }

    async fn flush_buffer(&mut self, buffer: Vec<Event<'_>>) -> io::Result<()> {
        for event in buffer {
            self.writer.write_event_async(event).await?;
        }
        Ok(())
    }
}

const RESERVED_SYNTAX_TERMS: [&str; 9] = [
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#Description",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#li",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#RDF",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#ID",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#about",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#parseType",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#resource",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#nodeID",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#datatype",
];

struct InnerRdfXmlWriter {
    current_subject: Option<(NamedOrBlankNode, Cow<'static, str>)>,
    custom_default_prefix: bool,
    prefixes_by_iri: BTreeMap<String, String>,
    base_iri: Option<Iri<String>>,
}

impl InnerRdfXmlWriter {
    fn serialize_triple<'a>(
        &mut self,
        triple: &'a Triple,
        output: &mut Vec<Event<'a>>,
    ) -> io::Result<()> {
        if self.current_subject.is_none() {
            self.write_start(output);
        }

        if self.current_subject.as_ref().map(|(subject, _)| subject) != Some(&triple.subject) {
            if let Some((_, tag)) = self.current_subject.take() {
                output.push(Event::End(BytesEnd::new(tag)));
            }

            let type_tag = if triple.predicate == rdf::TYPE
                && let Term::NamedNode(iri) = &triple.object
                && !RESERVED_SYNTAX_TERMS.contains(&iri.as_str())
            {
                let (namespace, local_name) = split_iri(iri.as_str());
                // Avoid adding an undeclared namespace that ends inside the last IRI segment.
                if namespace.ends_with(|c| is_name_char(c) && c != ':')
                    && !self.prefixes_by_iri.contains_key(namespace)
                {
                    None
                } else {
                    self.qname_and_xmlns(namespace, local_name)
                }
            } else {
                None
            };
            let with_type_tag = type_tag.is_some();
            let (tag, xmlns) = if let Some((tag, xmlns)) = type_tag {
                (Cow::Owned(tag.into_owned()), xmlns)
            } else {
                (Cow::Borrowed("rdf:Description"), None)
            };
            let mut description_start = BytesStart::new(tag.as_ref());
            if let Some(xmlns) = xmlns {
                description_start.push_attribute(xmlns);
            }
            description_start.push_attribute(self.subject_attribute(&triple.subject));
            output.push(Event::Start(description_start.into_owned()));
            self.current_subject = Some((triple.subject.clone(), tag));
            if with_type_tag {
                return Ok(());
            }
        }
        self.write_predicate_object(&triple.predicate, &triple.object, output)
    }

    fn write_predicate_object<'a>(
        &mut self,
        predicate: &'a NamedNode,
        object: &'a Term,
        output: &mut Vec<Event<'a>>,
    ) -> io::Result<()> {
        if RESERVED_SYNTAX_TERMS.contains(&predicate.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "RDF/XML reserved syntax term is not allowed as a predicate",
            ));
        }

        let (namespace, local_name) = split_iri(predicate.as_str());
        let Some((prop_qname, prop_xmlns)) = self.qname_and_xmlns(namespace, local_name) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "The predicate IRI {} cannot be serialized as RDF/XML because it has no valid QName local part",
                    predicate.as_str()
                ),
            ));
        };
        let mut property_open = BytesStart::new(prop_qname.clone());
        if let Some(prop_xmlns) = prop_xmlns {
            property_open.push_attribute(prop_xmlns);
        }
        match object {
            Term::NamedNode(node) => {
                property_open
                    .push_attribute(("rdf:resource", relative_iri(node.as_str(), &self.base_iri)));
                output.push(Event::Empty(property_open));
            }
            Term::BlankNode(node) => {
                property_open.push_attribute(("rdf:nodeID", node.as_str()));
                output.push(Event::Empty(property_open));
            }
            Term::Literal(literal) => {
                if let Some(language) = literal.language() {
                    property_open.push_attribute(("xml:lang", language));
                } else if *literal.datatype() != xsd::STRING {
                    property_open.push_attribute((
                        "rdf:datatype",
                        relative_iri(literal.datatype().as_str(), &self.base_iri),
                    ));
                }
                #[cfg(feature = "rdf-12")]
                if let Some(base_direction) = literal.direction() {
                    property_open.push_attribute(("rdf:version", "1.2-basic"));
                    property_open.push_attribute(("its:version", "2.0"));
                    property_open.push_attribute((
                        "its:dir",
                        match base_direction {
                            BaseDirection::Ltr => "ltr",
                            BaseDirection::Rtl => "rtl",
                        },
                    ));
                }
                output.push(Event::Start(property_open));
                output.push(Event::Text(BytesText::new(literal.value())));
                output.push(Event::End(BytesEnd::new(prop_qname)));
            }
            #[cfg(feature = "rdf-12")]
            Term::Triple(triple) => {
                property_open.push_attribute(("rdf:version", "1.2"));
                property_open.push_attribute(("rdf:parseType", "Triple"));
                output.push(Event::Start(property_open));
                let mut subject_start = BytesStart::new("rdf:Description");
                subject_start.push_attribute(self.subject_attribute(&triple.subject));
                output.push(Event::Start(subject_start));
                self.write_predicate_object(&triple.predicate, &triple.object, output)?;
                output.push(Event::End(BytesEnd::new("rdf:Description")));
                output.push(Event::End(BytesEnd::new(prop_qname)));
            }
        }
        Ok(())
    }

    fn write_start(&self, output: &mut Vec<Event<'_>>) {
        output.push(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)));
        let mut rdf_open = BytesStart::new("rdf:RDF");
        if let Some(base_iri) = &self.base_iri {
            rdf_open.push_attribute(("xml:base", base_iri.as_str()));
        }
        for (prefix_value, prefix_name) in &self.prefixes_by_iri {
            rdf_open.push_attribute((
                if prefix_name.is_empty() {
                    "xmlns".into()
                } else {
                    format!("xmlns:{prefix_name}")
                }
                .as_str(),
                prefix_value.as_str(),
            ));
        }
        output.push(Event::Start(rdf_open))
    }

    fn finish(&mut self, output: &mut Vec<Event<'static>>) {
        if let Some((_, tag)) = self.current_subject.take() {
            output.push(Event::End(BytesEnd::new(tag)));
        } else {
            self.write_start(output);
        }
        output.push(Event::End(BytesEnd::new("rdf:RDF")));
    }

    fn subject_attribute<'a>(&self, subject: &'a NamedOrBlankNode) -> (&'static str, Cow<'a, str>) {
        match subject {
            NamedOrBlankNode::NamedNode(node) => {
                ("rdf:about", relative_iri(node.as_str(), &self.base_iri))
            }
            NamedOrBlankNode::BlankNode(node) => ("rdf:nodeID", node.as_str().into()),
        }
    }

    fn qname_and_xmlns<'a>(
        &self,
        namespace: &'a str,
        local_name: &'a str,
    ) -> Option<(Cow<'a, str>, Option<(&'a str, &'a str)>)> {
        if local_name.is_empty() {
            return None;
        }
        Some(if let Some(prefix) = self.prefixes_by_iri.get(namespace) {
            (
                if prefix.is_empty() {
                    Cow::Borrowed(local_name)
                } else {
                    Cow::Owned(format!("{prefix}:{local_name}"))
                },
                None,
            )
        } else if namespace == "http://www.w3.org/2000/xmlns/" {
            (Cow::Owned(format!("xmlns:{local_name}")), None)
        } else if !self.custom_default_prefix {
            (Cow::Borrowed(local_name), Some(("xmlns", namespace)))
        } else {
            // TODO: does not work on recursive elements
            (
                Cow::Owned(format!("oxprefix:{local_name}")),
                Some(("xmlns:oxprefix", namespace)),
            )
        })
    }
}

fn split_iri(iri: &str) -> (&str, &str) {
    if let Some(position_base) = iri.rfind(|c| !is_name_char(c) || c == ':')
        && let Some(position_add) = iri[position_base..].find(|c| is_name_start_char(c) && c != ':')
    {
        return iri.split_at(position_base + position_add);
    }
    (iri, "")
}

fn relative_iri<'a>(iri: &'a str, base_iri: &Option<Iri<String>>) -> Cow<'a, str> {
    if let Some(base_iri) = base_iri
        && let Ok(relative) = base_iri.relativize(&Iri::parse_unchecked(iri))
    {
        return relative.into_inner().into();
    }
    iri.into()
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;
    use oxrdf::NamedNode;
    use std::error::Error;

    #[test]
    fn test_split_iri() {
        assert_eq!(
            split_iri("http://schema.org/Person"),
            ("http://schema.org/", "Person")
        );
        assert_eq!(split_iri("http://schema.org/"), ("http://schema.org/", ""));
        assert_eq!(
            split_iri("http://schema.org#foo"),
            ("http://schema.org#", "foo")
        );
        assert_eq!(split_iri("urn:isbn:foo"), ("urn:isbn:", "foo"));
    }

    #[test]
    fn test_invalid_qname_predicate() -> Result<(), Box<dyn Error>> {
        let mut serializer = RdfXmlSerializer::new().for_writer(Vec::new());
        let error = serializer
            .serialize_triple(&Triple::new(
                NamedNode::new("http://example.com/s")?,
                NamedNode::new("http://example.com/123")?,
                NamedNode::new("http://example.com/o")?,
            ))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        Ok(())
    }

    #[test]
    fn test_invalid_qname_type() -> Result<(), Box<dyn Error>> {
        let mut serializer = RdfXmlSerializer::new().for_writer(Vec::new());
        serializer.serialize_triple(&Triple::new(
            NamedNode::new("http://example.com/s")?,
            rdf::TYPE,
            NamedNode::new("http://example.com/123")?,
        ))?;
        assert_eq!(
            serializer.finish()?,
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<rdf:Description rdf:about=\"http://example.com/s\">\n\t\t<rdf:type rdf:resource=\"http://example.com/123\"/>\n\t</rdf:Description>\n</rdf:RDF>"
        );
        Ok(())
    }

    #[test]
    fn test_type_with_mid_name_split() -> Result<(), Box<dyn Error>> {
        let mut serializer = RdfXmlSerializer::new().for_writer(Vec::new());
        serializer.serialize_triple(&Triple::new(
            NamedNode::new("http://example.com/s")?,
            rdf::TYPE,
            NamedNode::new("http://example.com/1Class")?,
        ))?;
        assert_eq!(
            String::from_utf8_lossy(&serializer.finish()?),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<rdf:Description rdf:about=\"http://example.com/s\">\n\t\t<rdf:type rdf:resource=\"http://example.com/1Class\"/>\n\t</rdf:Description>\n</rdf:RDF>"
        );
        Ok(())
    }

    #[test]
    fn test_type_with_mid_name_split_and_declared_prefix() -> Result<(), Box<dyn Error>> {
        let mut serializer = RdfXmlSerializer::new()
            .with_prefix("ex", "http://example.com/1")?
            .for_writer(Vec::new());
        serializer.serialize_triple(&Triple::new(
            NamedNode::new("http://example.com/s")?,
            rdf::TYPE,
            NamedNode::new("http://example.com/1Class")?,
        ))?;
        assert_eq!(
            String::from_utf8_lossy(&serializer.finish()?),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:ex=\"http://example.com/1\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<ex:Class rdf:about=\"http://example.com/s\">\n\t</ex:Class>\n</rdf:RDF>"
        );
        Ok(())
    }

    #[test]
    fn test_custom_rdf_ns() -> Result<(), Box<dyn Error>> {
        let output = RdfXmlSerializer::new()
            .with_prefix("rdf", "http://example.com/")?
            .for_writer(Vec::new())
            .finish()?;
        assert_eq!(output, b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n</rdf:RDF>");
        Ok(())
    }

    #[test]
    fn test_custom_empty_ns() -> Result<(), Box<dyn Error>> {
        let mut serializer = RdfXmlSerializer::new()
            .with_prefix("", "http://example.com/")?
            .for_writer(Vec::new());
        serializer.serialize_triple(&Triple::new(
            NamedNode::new("http://example.com/s")?,
            rdf::TYPE,
            NamedNode::new("http://example.org/o")?,
        ))?;
        serializer.serialize_triple(&Triple::new(
            NamedNode::new("http://example.com/s")?,
            NamedNode::new("http://example.com/p")?,
            NamedNode::new("http://example.com/o2")?,
        ))?;
        let output = serializer.finish()?;
        assert_eq!(
            String::from_utf8_lossy(&output),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rdf:RDF xmlns=\"http://example.com/\" xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:its=\"http://www.w3.org/2005/11/its\">\n\t<oxprefix:o xmlns:oxprefix=\"http://example.org/\" rdf:about=\"http://example.com/s\">\n\t\t<p rdf:resource=\"http://example.com/o2\"/>\n\t</oxprefix:o>\n</rdf:RDF>"
        );
        Ok(())
    }
}
