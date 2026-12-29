use crate::format_err;
use crate::model::*;
use crate::reflect::*;
use crate::utils::{IntoAsyncIter, to_option, to_option_ref, try_async_iter};
use js_sys::{IntoIter, Uint8Array, try_iter};
use oxigraph::io::{RdfFormat, RdfParseError, RdfParser, ReaderQuadParser};
use oxigraph::model::GraphName;
use oxrdfio::TokioAsyncReaderQuadParser;
use std::error::Error;
use std::fmt::{Debug, Formatter};
use std::io::{Cursor, Read};
use std::pin::{Pin, pin};
use std::task::{Context, Poll, ready};
use std::{fmt, io};
use tokio::io::{AsyncRead, ReadBuf};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(skip_typescript)]
pub fn parse(input: &JsValue, options: &JsValue) -> Result<JsValue, JsValue> {
    let parser_options = RdfParserOptions::from_js(options)?;
    let data_factory = if let Some(options) = to_option_ref(options) {
        to_option(reflect_get(options, &DATA_FACTORY)?).map(Into::into)
    } else {
        None
    };
    let parser = parser_options.into_parser(
        "The format option should be provided as a second argument of Store.load like parse(my_content, {format: 'nt'})",
    )?;
    let data_factory = data_factory.unwrap_or_else(default_data_factory);
    if let Some(buffer) = buffer_from_js_value(input) {
        Ok(parser
            .for_slice(&buffer)
            .map(|v| v.map(|q| from_quad(&data_factory, &q)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(JsError::from)?
            .into())
    } else if let Some(iterator) = try_iter(input)? {
        Ok(ParserIterator {
            parser: parser.for_reader(BytesInput::from(iterator)),
            data_factory,
        }
        .into())
    } else if let Some(iterator) = try_async_iter(input)? {
        Ok(AsyncParserIterator {
            parser: parser.for_tokio_async_reader(AsyncBytesInput::from(iterator)),
            data_factory,
        }
        .into())
    } else {
        Err(format_err!(
            "The input must be a string, Uint8Array or a sync or async iterator of string or Uint8Array"
        ))
    }
}

#[derive(Default)]
pub(crate) struct RdfParserOptions {
    format: Option<RdfFormat>,
    base_iri: Option<String>,
    to_graph_name: Option<GraphName>,
    lenient: bool,
}

impl RdfParserOptions {
    pub(crate) fn from_js(options: &JsValue) -> Result<Self, JsValue> {
        let Some(options) = to_option_ref(options) else {
            return Ok(Self::default());
        };
        Ok(Self {
            format: reflect_get(options, &FORMAT)?
                .as_string()
                .as_deref()
                .map(rdf_format)
                .transpose()?,
            base_iri: convert_base_iri(&reflect_get(options, &BASE_IRI)?)?,
            to_graph_name: to_option_ref(&reflect_get(options, &TO_GRAPH_NAME)?)
                .map(to_graph_name)
                .transpose()?,
            lenient: reflect_get(options, &LENIENT)?.is_truthy(),
        })
    }

    pub(crate) fn into_parser(self, missing_format_message: &str) -> Result<RdfParser, JsValue> {
        let format = self
            .format
            .ok_or_else(|| js_sys::Error::new(missing_format_message))?;
        let mut parser = RdfParser::from_format(format);
        if let Some(to_graph_name) = self.to_graph_name {
            parser = parser.with_default_graph(to_graph_name);
        }
        if let Some(base_iri) = self.base_iri {
            parser = parser.with_base_iri(&base_iri).map_err(JsError::from)?;
        }
        if self.lenient {
            parser = parser.lenient();
        }
        Ok(parser)
    }
}

pub fn rdf_format(format: &str) -> Result<RdfFormat, JsValue> {
    if format.contains('/') {
        RdfFormat::from_media_type(format)
            .ok_or_else(|| format_err!("Not supported RDF format media type: {}", format))
    } else {
        RdfFormat::from_extension(format)
            .ok_or_else(|| format_err!("Not supported RDF format extension: {}", format))
    }
}

pub fn convert_base_iri(value: &JsValue) -> Result<Option<String>, JsValue> {
    let Some(value) = to_option_ref(value) else {
        return Ok(None);
    };
    if let Some(value) = value.as_string() {
        Ok(Some(value))
    } else if let Ok(value) = to_named_node(value) {
        Ok(Some(value.into_string().into()))
    } else {
        Err(format_err!(
            "If provided, the base IRI must be a NamedNode or a string"
        ))
    }
}

pub struct BytesInput {
    current: Cursor<Vec<u8>>,
    iterator: IntoIter,
}

impl From<IntoIter> for BytesInput {
    fn from(iterator: IntoIter) -> Self {
        Self {
            current: Cursor::new(Vec::new()),
            iterator,
        }
    }
}

impl Read for BytesInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.current.read(buf)?;
            if count > 0 {
                return Ok(count);
            }
            let Some(value) = self.iterator.next() else {
                return Ok(0);
            };
            self.current = input_chunk(value)?;
        }
    }
}

pub struct AsyncBytesInput {
    current: Cursor<Vec<u8>>,
    iterator: IntoAsyncIter,
}

impl From<IntoAsyncIter> for AsyncBytesInput {
    fn from(iterator: IntoAsyncIter) -> Self {
        Self {
            current: Cursor::new(Vec::new()),
            iterator,
        }
    }
}

impl AsyncRead for AsyncBytesInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if let Err(e) = ready!(pin!(&mut self.current).poll_read(cx, buf)) {
                return Poll::Ready(Err(e));
            }
            if !buf.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
            let Some(value) = ready!(self.iterator.poll_next(cx)) else {
                return Poll::Ready(Ok(()));
            };
            self.current = input_chunk(value)?;
        }
    }
}

fn input_chunk(value: Result<JsValue, JsValue>) -> io::Result<Cursor<Vec<u8>>> {
    let value = value.map_err(|error| io::Error::other(WrappedJsValue(error)))?;
    buffer_from_js_value(&value)
        .map(Cursor::new)
        .ok_or_else(|| {
            io::Error::other(WrappedJsValue(format_err!(
                "The input iterator must yield a string or a Uint8Array"
            )))
        })
}

pub fn buffer_from_js_value(value: &JsValue) -> Option<Vec<u8>> {
    if let Some(value) = value.as_string() {
        Some(value.into_bytes())
    } else if value.has_type::<Uint8Array>() {
        Some(Uint8Array::from(value.clone()).to_vec()) // TODO: we can likely this copy if we read from this type
    } else {
        None
    }
}

#[wasm_bindgen(skip_typescript, private)]
pub struct ParserIterator {
    parser: ReaderQuadParser<BytesInput>,
    data_factory: DataFactory,
}

#[wasm_bindgen]
impl ParserIterator {
    pub fn next(&mut self) -> Result<ParserIteratorResult, JsValue> {
        Ok(ParserIteratorResult(
            self.parser
                .next()
                .transpose()
                .map_err(convert_rdf_parse_error)?
                .map(|q| from_quad(&self.data_factory, &q)),
        ))
    }

    #[wasm_bindgen(js_name = "[Symbol.iterator]")]
    pub fn iterator(self) -> Self {
        self
    }
}

#[wasm_bindgen(skip_typescript, private)]
pub struct AsyncParserIterator {
    parser: TokioAsyncReaderQuadParser<AsyncBytesInput>,
    data_factory: DataFactory,
}

#[wasm_bindgen]
impl AsyncParserIterator {
    pub async fn next(&mut self) -> Result<ParserIteratorResult, JsValue> {
        Ok(ParserIteratorResult(
            self.parser
                .next()
                .await
                .transpose()
                .map_err(convert_rdf_parse_error)?
                .map(|q| from_quad(&self.data_factory, &q)),
        ))
    }

    #[wasm_bindgen(js_name = "[Symbol.asyncIterator]")]
    pub fn iterator(self) -> Self {
        self
    }
}

#[wasm_bindgen(skip_typescript, private)]
pub struct ParserIteratorResult(Option<JsValue>);

#[wasm_bindgen]
impl ParserIteratorResult {
    #[wasm_bindgen(getter)]
    pub fn done(&self) -> bool {
        self.0.is_none()
    }

    #[wasm_bindgen(getter)]
    pub fn value(&self) -> Option<JsValue> {
        self.0.clone()
    }
}

// Wrap a JsValue in something implementing Error
#[derive(Debug)]
struct WrappedJsValue(JsValue);

impl fmt::Display for WrappedJsValue {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for WrappedJsValue {}

// SAFETY: this is bad, but we are only doing single thread execution
#[expect(unsafe_code)]
unsafe impl Send for WrappedJsValue {}
// SAFETY: this is bad, but we are only doing single thread execution
#[expect(unsafe_code)]
unsafe impl Sync for WrappedJsValue {}

fn convert_rdf_parse_error(error: RdfParseError) -> JsValue {
    match error {
        RdfParseError::Io(error) => convert_io_error(error),
        RdfParseError::Syntax(error) => JsError::from(error).into(),
    }
}

fn convert_io_error(error: io::Error) -> JsValue {
    match error.downcast() {
        Ok(WrappedJsValue(error)) => error,
        Err(error) => JsError::from(error).into(),
    }
}
