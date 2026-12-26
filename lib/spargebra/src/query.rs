//! Data structures around SPARQL queries. The main type is [`Query`].

use crate::SparqlParser;
use crate::algebra::*;
use crate::error::SparqlSyntaxError;
use crate::term::*;
use oxiri::Iri;
use oxstr::OxString;
use std::fmt;
use std::str::FromStr;

/// A parsed [SPARQL query](https://www.w3.org/TR/sparql11-query/).
///
/// ```
/// use spargebra::SparqlParser;
///
/// let query_str = "SELECT ?s ?p ?o WHERE { ?s ?p ?o . }";
/// let query = SparqlParser::new().parse_query(query_str)?;
/// assert_eq!(query.to_string(), query_str);
/// assert_eq!(
///     query.to_sse(),
///     "(project (?s ?p ?o) (bgp (triple ?s ?p ?o)))"
/// );
/// # Ok::<_, spargebra::SparqlSyntaxError>(())
/// ```
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub enum Query {
    /// [SELECT](https://www.w3.org/TR/sparql11-query/#select).
    Select(SelectQuery),
    /// [CONSTRUCT](https://www.w3.org/TR/sparql11-query/#construct).
    Construct(ConstructQuery),
    /// [DESCRIBE](https://www.w3.org/TR/sparql11-query/#describe).
    Describe(DescribeQuery),
    /// [ASK](https://www.w3.org/TR/sparql11-query/#ask).
    Ask(AskQuery),
}

impl Query {
    #[inline]
    pub fn dataset(&self) -> Option<&QueryDatasetSpecification> {
        match self {
            Self::Select(query) => query.dataset.as_ref(),
            Self::Construct(query) => query.dataset.as_ref(),
            Self::Describe(query) => query.dataset.as_ref(),
            Self::Ask(query) => query.dataset.as_ref(),
        }
    }

    #[inline]
    pub fn dataset_mut(&mut self) -> Option<&mut QueryDatasetSpecification> {
        match self {
            Self::Select(query) => query.dataset.as_mut(),
            Self::Construct(query) => query.dataset.as_mut(),
            Self::Describe(query) => query.dataset.as_mut(),
            Self::Ask(query) => query.dataset.as_mut(),
        }
    }

    #[inline]
    pub fn base_iri(&self) -> Option<&Iri<OxString>> {
        match self {
            Self::Select(query) => query.base_iri.as_ref(),
            Self::Construct(query) => query.base_iri.as_ref(),
            Self::Describe(query) => query.base_iri.as_ref(),
            Self::Ask(query) => query.base_iri.as_ref(),
        }
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        match self {
            Self::Select(query) => query.fmt_sse(f),
            Self::Construct(query) => query.fmt_sse(f),
            Self::Describe(query) => query.fmt_sse(f),
            Self::Ask(query) => query.fmt_sse(f),
        }
    }
}

impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Select(query) => query.fmt(f),
            Self::Construct(query) => query.fmt(f),
            Self::Describe(query) => query.fmt(f),
            Self::Ask(query) => query.fmt(f),
        }
    }
}

impl FromStr for Query {
    type Err = SparqlSyntaxError;

    fn from_str(query: &str) -> Result<Self, Self::Err> {
        SparqlParser::new().parse_query(query)
    }
}

impl TryFrom<&str> for Query {
    type Error = SparqlSyntaxError;

    fn try_from(query: &str) -> Result<Self, Self::Error> {
        Self::from_str(query)
    }
}

impl TryFrom<&String> for Query {
    type Error = SparqlSyntaxError;

    fn try_from(query: &String) -> Result<Self, Self::Error> {
        Self::from_str(query)
    }
}

/// A parsed  [SELECT SPARQL query](https://www.w3.org/TR/sparql11-query/#select).
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct SelectQuery {
    /// The [query dataset specification](https://www.w3.org/TR/sparql11-query/#specifyingDataset).
    pub dataset: Option<QueryDatasetSpecification>,
    /// The query selection expression.
    pub expression: QueryExpression,
    /// The query base IRI.
    pub base_iri: Option<Iri<OxString>>,
}

impl SelectQuery {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            write!(f, "(base <{base_iri}> ")?;
        }
        if let Some(dataset) = &self.dataset {
            f.write_str("(dataset ")?;
            dataset.fmt_sse(f)?;
            f.write_str(" ")?;
        }
        self.expression.fmt_sse(f)?;
        if self.dataset.is_some() {
            f.write_str(")")?;
        }
        if self.base_iri.is_some() {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Display for SelectQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            writeln!(f, "BASE <{base_iri}>")?;
        }
        SparqlRootQueryExpression::new(&self.expression, self.dataset.as_ref())?.fmt(f)
    }
}

impl From<SelectQuery> for Query {
    #[inline]
    fn from(query: SelectQuery) -> Self {
        Self::Select(query)
    }
}

/// A parsed [CONSTRUCT SPARQL query](https://www.w3.org/TR/sparql11-query/#construct).
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct ConstructQuery {
    /// The query construction template.
    pub template: Vec<TripleTemplate>,
    /// The [query dataset specification](https://www.w3.org/TR/sparql11-query/#specifyingDataset).
    pub dataset: Option<QueryDatasetSpecification>,
    /// The query selection expression.
    pub expression: QueryExpression,
    /// The query base IRI.
    pub base_iri: Option<Iri<OxString>>,
}

impl ConstructQuery {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            write!(f, "(base <{base_iri}> ")?;
        }
        f.write_str("(construct (")?;
        for (i, t) in self.template.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            t.fmt_sse(f)?;
        }
        f.write_str(") ")?;
        if let Some(dataset) = &self.dataset {
            f.write_str("(dataset ")?;
            dataset.fmt_sse(f)?;
            f.write_str(" ")?;
        }
        self.expression.fmt_sse(f)?;
        if self.dataset.is_some() {
            f.write_str(")")?;
        }
        f.write_str(")")?;
        if self.base_iri.is_some() {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Display for ConstructQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            writeln!(f, "BASE <{base_iri}>")?;
        }
        f.write_str("CONSTRUCT { ")?;
        for triple in &self.template {
            write!(f, "{triple} . ")?;
        }
        f.write_str("}")?;
        if let Some(dataset) = &self.dataset {
            write!(f, " {dataset}")?;
        }
        fmt_where_with_modifiers(&self.expression, f)
    }
}

impl From<ConstructQuery> for Query {
    #[inline]
    fn from(query: ConstructQuery) -> Self {
        Self::Construct(query)
    }
}

/// A parsed [DESCRIBE SPARQL query](https://www.w3.org/TR/sparql11-query/#describe).
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct DescribeQuery {
    /// The [query dataset specification](https://www.w3.org/TR/sparql11-query/#specifyingDataset).
    pub dataset: Option<QueryDatasetSpecification>,
    /// The query selection expression.
    pub pattern: QueryExpression,
    /// The query base IRI.
    pub base_iri: Option<Iri<OxString>>,
}

impl DescribeQuery {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            write!(f, "(base <{base_iri}> ")?;
        }
        f.write_str("(describe ")?;
        if let Some(dataset) = &self.dataset {
            f.write_str("(dataset ")?;
            dataset.fmt_sse(f)?;
            f.write_str(" ")?;
        }
        self.pattern.fmt_sse(f)?;
        if self.dataset.is_some() {
            f.write_str(")")?;
        }
        f.write_str(")")?;
        if self.base_iri.is_some() {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Display for DescribeQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            writeln!(f, "BASE <{}>", base_iri.as_str())?;
        }

        // We find the DESCRIBE IRIs
        let mut pattern = &self.pattern;
        let mut iris = Vec::new();
        while let QueryExpression::Extend {
            inner,
            expression: Expression::NamedNode(iri),
            ..
        } = pattern
        {
            iris.push(iri);
            pattern = inner;
        }

        // The target projection can sit inside the outer LIMIT or OFFSET.
        let target_pattern = if let QueryExpression::Slice { inner, .. } = pattern {
            inner.as_ref()
        } else {
            pattern
        };
        f.write_str("DESCRIBE ")?;
        let mut inferred_variables = Vec::new();
        let projected_variables =
            if let QueryExpression::Project { inner, variables } = target_pattern {
                if variables.is_empty() && iris.is_empty() {
                    // DESCRIBE * would pick up the variables excluded by the projection.
                    let mut with_in_scope = false;
                    inner.on_in_scope_variable(|_| with_in_scope = true);
                    if with_in_scope {
                        return Err(fmt::Error);
                    }
                }
                variables.as_slice()
            } else {
                target_pattern.on_in_scope_variable(|v| {
                    if !inferred_variables.contains(&v) {
                        inferred_variables.push(v);
                    }
                });
                &[]
            };
        if projected_variables.is_empty() && inferred_variables.is_empty() && iris.is_empty() {
            f.write_str(" *")?;
        }
        for variable in projected_variables.iter().chain(inferred_variables) {
            write!(f, " {variable}")?;
        }
        for iri in iris.iter().rev() {
            // reverse to keep the same order as the parsing
            write!(f, " {iri}")?;
        }
        if let Some(dataset) = &self.dataset {
            dataset.fmt(f)?;
        }
        fmt_where_with_modifiers(pattern, f)
    }
}

impl From<DescribeQuery> for Query {
    #[inline]
    fn from(query: DescribeQuery) -> Self {
        Self::Describe(query)
    }
}

/// A parsed [ASK SPARQL query](https://www.w3.org/TR/sparql11-query/#ask).
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct AskQuery {
    /// The [query dataset specification](https://www.w3.org/TR/sparql11-query/#specifyingDataset).
    pub dataset: Option<QueryDatasetSpecification>,
    /// The query selection expression.
    pub expression: QueryExpression,
    /// The query base IRI.
    pub base_iri: Option<Iri<OxString>>,
}

impl AskQuery {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            write!(f, "(base <{base_iri}> ")?;
        }
        f.write_str("(ask ")?;
        if let Some(dataset) = &self.dataset {
            f.write_str("(dataset ")?;
            dataset.fmt_sse(f)?;
            f.write_str(" ")?;
        }
        self.expression.fmt_sse(f)?;
        if self.dataset.is_some() {
            f.write_str(")")?;
        }
        f.write_str(")")?;
        if self.base_iri.is_some() {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Display for AskQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            writeln!(f, "BASE <{base_iri}>")?;
        }
        f.write_str("ASK")?;
        if let Some(dataset) = &self.dataset {
            write!(f, " {dataset}")?;
        }
        fmt_where_with_modifiers(&self.expression, f)
    }
}

fn fmt_where_with_modifiers(pattern: &QueryExpression, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let (projection, offset, limit) = if let QueryExpression::Slice {
        inner,
        offset,
        limit,
    } = pattern
    {
        (inner.as_ref(), *offset, *limit)
    } else {
        (pattern, 0, None)
    };

    // The outer projection separates query modifiers from the WHERE pattern.
    let QueryExpression::Project { inner, .. } = projection else {
        return write!(f, " WHERE {{ {pattern} }}");
    };
    let (pattern, order) = if let QueryExpression::OrderBy { inner, expression } = inner.as_ref() {
        (inner.as_ref(), expression.as_slice())
    } else {
        (inner.as_ref(), [].as_slice())
    };
    write!(f, " WHERE {{ {pattern} }}")?;
    fmt_order_and_slice(f, order, offset, limit)
}

impl From<AskQuery> for Query {
    #[inline]
    fn from(query: AskQuery) -> Self {
        Self::Ask(query)
    }
}
