use oxjsonld::{JsonLdParseError, JsonLdPrefixError, JsonLdSyntaxError};
use oxrdf::IriParseError;
use oxrdfxml::{RdfXmlParseError, RdfXmlPrefixError, RdfXmlSyntaxError};
use oxttl::{TurtleParseError, TurtlePrefixError, TurtleSyntaxError};
use std::io;
use std::range::Range;

/// Error returned during RDF format parsing.
#[derive(Debug, thiserror::Error)]
pub enum RdfParseError {
    /// I/O error during parsing (file not found...).
    #[error(transparent)]
    Io(#[from] io::Error),
    /// An error in the file syntax.
    #[error(transparent)]
    Syntax(#[from] RdfSyntaxError),
}

impl From<JsonLdParseError> for RdfParseError {
    #[inline]
    fn from(error: JsonLdParseError) -> Self {
        match error {
            JsonLdParseError::Syntax(e) => Self::Syntax(e.into()),
            JsonLdParseError::Io(e) => Self::Io(e),
        }
    }
}

impl From<TurtleParseError> for RdfParseError {
    #[inline]
    fn from(error: TurtleParseError) -> Self {
        match error {
            TurtleParseError::Syntax(e) => Self::Syntax(e.into()),
            TurtleParseError::Io(e) => Self::Io(e),
        }
    }
}

impl From<RdfXmlParseError> for RdfParseError {
    #[inline]
    fn from(error: RdfXmlParseError) -> Self {
        match error {
            RdfXmlParseError::Syntax(e) => Self::Syntax(e.into()),
            RdfXmlParseError::Io(e) => Self::Io(e),
        }
    }
}

impl From<RdfParseError> for io::Error {
    #[inline]
    fn from(error: RdfParseError) -> Self {
        match error {
            RdfParseError::Io(error) => error,
            RdfParseError::Syntax(error) => error.into(),
        }
    }
}

/// An error in the syntax of the parsed file.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct RdfSyntaxError(#[from] SyntaxErrorKind);

/// An error in the syntax of the parsed file.
#[derive(Debug, thiserror::Error)]
enum SyntaxErrorKind {
    #[error(transparent)]
    JsonLd(#[from] JsonLdSyntaxError),
    #[error(transparent)]
    Turtle(#[from] TurtleSyntaxError),
    #[error(transparent)]
    RdfXml(#[from] RdfXmlSyntaxError),
    #[error("{0}")]
    Msg(&'static str),
}

impl RdfSyntaxError {
    /// The location of the error inside of the file.
    #[inline]
    pub fn location(&self) -> Option<Range<TextPosition>> {
        match &self.0 {
            SyntaxErrorKind::JsonLd(e) => {
                let location = e.location()?;
                Some(Range {
                    start: TextPosition {
                        line: location.start.line,
                        column: location.start.column,
                        offset: location.start.offset,
                    },
                    end: TextPosition {
                        line: location.end.line,
                        column: location.end.column,
                        offset: location.end.offset,
                    },
                })
            }
            SyntaxErrorKind::Turtle(e) => {
                let location = e.location();
                Some(Range {
                    start: TextPosition {
                        line: location.start.line,
                        column: location.start.column,
                        offset: location.start.offset,
                    },
                    end: TextPosition {
                        line: location.end.line,
                        column: location.end.column,
                        offset: location.end.offset,
                    },
                })
            }
            SyntaxErrorKind::RdfXml(_) | SyntaxErrorKind::Msg(_) => None,
        }
    }

    pub(crate) fn msg(msg: &'static str) -> Self {
        Self(SyntaxErrorKind::Msg(msg))
    }
}

impl From<JsonLdSyntaxError> for RdfSyntaxError {
    #[inline]
    fn from(error: JsonLdSyntaxError) -> Self {
        Self(SyntaxErrorKind::JsonLd(error))
    }
}

impl From<TurtleSyntaxError> for RdfSyntaxError {
    #[inline]
    fn from(error: TurtleSyntaxError) -> Self {
        Self(SyntaxErrorKind::Turtle(error))
    }
}

impl From<RdfXmlSyntaxError> for RdfSyntaxError {
    #[inline]
    fn from(error: RdfXmlSyntaxError) -> Self {
        Self(SyntaxErrorKind::RdfXml(error))
    }
}

impl From<RdfSyntaxError> for io::Error {
    #[inline]
    fn from(error: RdfSyntaxError) -> Self {
        match error.0 {
            SyntaxErrorKind::JsonLd(error) => error.into(),
            SyntaxErrorKind::Turtle(error) => error.into(),
            SyntaxErrorKind::RdfXml(error) => error.into(),
            SyntaxErrorKind::Msg(msg) => Self::new(io::ErrorKind::InvalidData, msg),
        }
    }
}

/// A zero-based position in the input.
#[derive(Eq, PartialEq, Debug, Clone, Copy)]
pub struct TextPosition {
    /// The line number.
    pub line: u64,
    /// The byte offset from the start of the line, measured in UTF-8 bytes.
    pub column: u64,
    /// The byte offset from the start of the input.
    pub offset: u64,
}

/// An error encountered when configuring an RDF serializer prefix.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RdfPrefixError {
    /// The name cannot be used as a JSON-LD prefix.
    #[error("Invalid prefix name {0:?}")]
    InvalidName(String),
    /// The prefix mapping is not a valid absolute IRI.
    #[error("Invalid prefix IRI: {0}")]
    InvalidIri(#[from] IriParseError),
}

impl From<TurtlePrefixError> for RdfPrefixError {
    #[inline]
    fn from(error: TurtlePrefixError) -> Self {
        match error {
            TurtlePrefixError::InvalidName(name) => Self::InvalidName(name),
            TurtlePrefixError::InvalidIri(error) => Self::InvalidIri(error),
        }
    }
}

impl From<JsonLdPrefixError> for RdfPrefixError {
    #[inline]
    fn from(error: JsonLdPrefixError) -> Self {
        match error {
            JsonLdPrefixError::InvalidName(name) => Self::InvalidName(name),
            JsonLdPrefixError::InvalidIri(error) => Self::InvalidIri(error),
        }
    }
}

impl From<RdfXmlPrefixError> for RdfPrefixError {
    #[inline]
    fn from(error: RdfXmlPrefixError) -> Self {
        match error {
            RdfXmlPrefixError::InvalidName(name)
            | RdfXmlPrefixError::InvalidNamespaceBinding { prefix: name, .. } => {
                Self::InvalidName(name)
            }
            RdfXmlPrefixError::InvalidIri(error) => Self::InvalidIri(error),
        }
    }
}
