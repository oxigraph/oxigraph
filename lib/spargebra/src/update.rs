//! Data structures around SPARQL updates. The main type is [`Update`].
use crate::SparqlParser;
use crate::algebra::*;
use crate::error::SparqlSyntaxError;
use crate::term::*;
use oxiri::Iri;
use oxstr::OxString;
use std::fmt;
use std::str::FromStr;

/// A parsed [SPARQL update](https://www.w3.org/TR/sparql11-update/).
///
/// ```
/// use spargebra::SparqlParser;
///
/// let update_str = "CLEAR ALL ;";
/// let update = SparqlParser::new().parse_update(update_str)?;
/// assert_eq!(update.to_string().trim(), update_str);
/// assert_eq!(update.to_sse(), "(update (clear all))");
/// # Ok::<_, spargebra::SparqlSyntaxError>(())
/// ```
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct Update {
    /// The [update operations](https://www.w3.org/TR/sparql11-update/#formalModelGraphUpdate).
    pub operations: Vec<UpdateOperation>,
}

impl Update {
    /// Converts the update to graph operations in execution order.
    ///
    /// Expands `ADD`, `COPY`, and `MOVE` into `DELETE`/`INSERT` and `DROP` operations.
    /// These rewrites can differ from direct graph transfer execution for missing sources and empty named graphs.
    ///
    /// ```
    /// use spargebra::Update;
    /// use spargebra::update::GraphUpdateOperation;
    ///
    /// let update: Update = "COPY <http://example.com/g> TO <http://example.com/g>;
    ///     COPY <http://example.com/g> TO DEFAULT"
    ///     .parse()?;
    /// assert!(matches!(
    ///     update.to_graph_operations().as_slice(),
    ///     [
    ///         GraphUpdateOperation::Drop(_),
    ///         GraphUpdateOperation::DeleteInsert(_)
    ///     ]
    /// ));
    /// # Ok::<_, spargebra::SparqlSyntaxError>(())
    /// ```
    #[expect(
        clippy::wrong_self_convention,
        reason = "This conversion takes ownership of the operation payloads"
    )]
    pub fn to_graph_operations(self) -> Vec<GraphUpdateOperation> {
        let mut operations = Vec::with_capacity(self.operations.len());
        for operation in self.operations {
            match operation {
                UpdateOperation::InsertData(op) => operations.push(op.into()),
                UpdateOperation::DeleteData(op) => operations.push(op.into()),
                UpdateOperation::DeleteInsert(op) => operations.push(op.into()),
                UpdateOperation::Load(op) => operations.push(op.into()),
                UpdateOperation::Clear(op) => operations.push(op.into()),
                UpdateOperation::Create(op) => operations.push(op.into()),
                UpdateOperation::Drop(op) => operations.push(op.into()),
                UpdateOperation::Add(op) => {
                    operations.push(copy_graph(op.source, op.destination).into());
                }
                UpdateOperation::Copy(op) => {
                    if op.source != op.destination {
                        operations.extend([
                            DropOperation {
                                silent: true,
                                graph: op.destination.clone().into(),
                            }
                            .into(),
                            copy_graph(op.source, op.destination).into(),
                        ]);
                    }
                }
                UpdateOperation::Move(op) => {
                    if op.source != op.destination {
                        operations.extend([
                            DropOperation {
                                silent: true,
                                graph: op.destination.clone().into(),
                            }
                            .into(),
                            copy_graph(op.source.clone(), op.destination).into(),
                            DropOperation {
                                silent: op.silent,
                                graph: op.source.into(),
                            }
                            .into(),
                        ]);
                    }
                }
            }
        }
        operations
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    pub fn to_sse(&self) -> String {
        let mut buffer = String::new();
        self.fmt_sse(&mut buffer).unwrap();
        buffer
    }

    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(update")?;
        for op in &self.operations {
            f.write_str(" ")?;
            op.fmt_sse(f)?;
        }
        f.write_str(")")?;
        Ok(())
    }
}

impl fmt::Display for Update {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for update in &self.operations {
            writeln!(f, "{update} ;")?;
        }
        Ok(())
    }
}

impl FromStr for Update {
    type Err = SparqlSyntaxError;

    fn from_str(update: &str) -> Result<Self, Self::Err> {
        SparqlParser::new().parse_update(update)
    }
}

impl TryFrom<&str> for Update {
    type Error = SparqlSyntaxError;

    fn try_from(update: &str) -> Result<Self, Self::Error> {
        Self::from_str(update)
    }
}

impl TryFrom<&String> for Update {
    type Error = SparqlSyntaxError;

    fn try_from(update: &String) -> Result<Self, Self::Error> {
        Self::from_str(update)
    }
}

/// The [graph update operations](https://www.w3.org/TR/sparql11-update/#formalModelGraphUpdate).
///
/// This is a subset of [`UpdateOperation`] that is formally defined by the specification .
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub enum GraphUpdateOperation {
    /// [insert data](https://www.w3.org/TR/sparql11-update/#defn_insertDataOperation).
    InsertData(InsertDataOperation),
    /// [delete data](https://www.w3.org/TR/sparql11-update/#defn_deleteDataOperation).
    DeleteData(DeleteDataOperation),
    /// [delete insert](https://www.w3.org/TR/sparql11-update/#defn_deleteInsertOperation).
    DeleteInsert(DeleteInsertOperation),
    /// [load](https://www.w3.org/TR/sparql11-update/#defn_loadOperation).
    Load(LoadOperation),
    /// [clear](https://www.w3.org/TR/sparql11-update/#defn_clearOperation).
    Clear(ClearOperation),
    /// [create](https://www.w3.org/TR/sparql11-update/#defn_createOperation).
    Create(CreateOperation),
    /// [drop](https://www.w3.org/TR/sparql11-update/#defn_dropOperation).
    Drop(DropOperation),
}

impl fmt::Display for GraphUpdateOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsertData(op) => op.fmt(f),
            Self::DeleteData(op) => op.fmt(f),
            Self::DeleteInsert(op) => op.fmt(f),
            Self::Load(op) => op.fmt(f),
            Self::Clear(op) => op.fmt(f),
            Self::Create(op) => op.fmt(f),
            Self::Drop(op) => op.fmt(f),
        }
    }
}

/// A SPARQL update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub enum UpdateOperation {
    /// [insert data](https://www.w3.org/TR/sparql11-update/#defn_insertDataOperation).
    InsertData(InsertDataOperation),
    /// [delete data](https://www.w3.org/TR/sparql11-update/#defn_deleteDataOperation).
    DeleteData(DeleteDataOperation),
    /// [delete insert](https://www.w3.org/TR/sparql11-update/#defn_deleteInsertOperation).
    DeleteInsert(DeleteInsertOperation),
    /// [load](https://www.w3.org/TR/sparql11-update/#defn_loadOperation).
    Load(LoadOperation),
    /// [clear](https://www.w3.org/TR/sparql11-update/#defn_clearOperation).
    Clear(ClearOperation),
    /// [create](https://www.w3.org/TR/sparql11-update/#defn_createOperation).
    Create(CreateOperation),
    /// [drop](https://www.w3.org/TR/sparql11-update/#defn_dropOperation).
    Drop(DropOperation),
    /// [ADD](https://www.w3.org/TR/sparql12-update/#add).
    Add(AddOperation),
    /// [COPY](https://www.w3.org/TR/sparql12-update/#copy).
    Copy(CopyOperation),
    /// [MOVE](https://www.w3.org/TR/sparql12-update/#move).
    Move(MoveOperation),
}

impl UpdateOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        match self {
            Self::InsertData(op) => op.fmt_sse(f),
            Self::DeleteData(op) => op.fmt_sse(f),
            Self::DeleteInsert(op) => op.fmt_sse(f),
            Self::Load(op) => op.fmt_sse(f),
            Self::Clear(op) => op.fmt_sse(f),
            Self::Create(op) => op.fmt_sse(f),
            Self::Drop(op) => op.fmt_sse(f),
            Self::Add(op) => op.fmt_sse(f),
            Self::Copy(op) => op.fmt_sse(f),
            Self::Move(op) => op.fmt_sse(f),
        }
    }
}

impl fmt::Display for UpdateOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsertData(op) => op.fmt(f),
            Self::DeleteData(op) => op.fmt(f),
            Self::DeleteInsert(op) => op.fmt(f),
            Self::Load(op) => op.fmt(f),
            Self::Clear(op) => op.fmt(f),
            Self::Create(op) => op.fmt(f),
            Self::Drop(op) => op.fmt(f),
            Self::Add(op) => op.fmt(f),
            Self::Copy(op) => op.fmt(f),
            Self::Move(op) => op.fmt(f),
        }
    }
}

/// The [insert data](https://www.w3.org/TR/sparql11-update/#defn_insertDataOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct InsertDataOperation {
    pub data: Vec<Quad>,
}

impl InsertDataOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(insertData (")?;
        for (i, t) in self.data.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            t.fmt_sse(f)?;
        }
        f.write_str("))")
    }
}

impl fmt::Display for InsertDataOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "INSERT DATA {{")?;
        serialize_quads(&self.data, f)?;
        f.write_str("}")
    }
}

impl From<InsertDataOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: InsertDataOperation) -> Self {
        Self::InsertData(op)
    }
}

impl From<InsertDataOperation> for UpdateOperation {
    #[inline]
    fn from(op: InsertDataOperation) -> Self {
        Self::InsertData(op)
    }
}

/// The [delete data](https://www.w3.org/TR/sparql11-update/#defn_deleteDataOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct DeleteDataOperation {
    pub data: Vec<GroundQuad>,
}

impl DeleteDataOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(deleteData (")?;
        for (i, t) in self.data.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            t.fmt_sse(f)?;
        }
        f.write_str("))")
    }
}

impl fmt::Display for DeleteDataOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "DELETE DATA {{")?;
        write_ground_quads(&self.data, f)?;
        f.write_str("}")
    }
}

impl From<DeleteDataOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: DeleteDataOperation) -> Self {
        Self::DeleteData(op)
    }
}

impl From<DeleteDataOperation> for UpdateOperation {
    #[inline]
    fn from(op: DeleteDataOperation) -> Self {
        Self::DeleteData(op)
    }
}

/// The [delete insert](https://www.w3.org/TR/sparql11-update/#defn_deleteInsertOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct DeleteInsertOperation {
    /// The operation base IRI.
    pub base_iri: Option<Iri<OxString>>,
    pub delete: Vec<QuadPattern>,
    pub insert: Vec<QuadTemplate>,
    pub using: Option<QueryDatasetSpecification>,
    pub pattern: Box<QueryExpression>,
}

impl DeleteInsertOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            write!(f, "(base <{base_iri}> ")?;
        }
        f.write_str("(modify ")?;
        if let Some(using) = &self.using {
            f.write_str(" (using ")?;
            using.fmt_sse(f)?;
            f.write_str(" ")?;
            self.pattern.fmt_sse(f)?;
            f.write_str(")")?;
        } else {
            self.pattern.fmt_sse(f)?;
        }
        if !self.delete.is_empty() {
            f.write_str(" (delete (")?;
            for (i, t) in self.delete.iter().enumerate() {
                if i > 0 {
                    f.write_str(" ")?;
                }
                t.fmt_sse(f)?;
            }
            f.write_str("))")?;
        }
        if !self.insert.is_empty() {
            f.write_str(" (insert (")?;
            for (i, t) in self.insert.iter().enumerate() {
                if i > 0 {
                    f.write_str(" ")?;
                }
                t.fmt_sse(f)?;
            }
            f.write_str("))")?;
        }
        f.write_str(")")?;
        if self.base_iri.is_some() {
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Display for DeleteInsertOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base_iri) = &self.base_iri {
            writeln!(f, "BASE <{base_iri}>")?;
        }
        let mut using = self.using.as_ref();
        if let Some([graph]) = using
            .filter(|dataset| dataset.named.is_none())
            .map(|dataset| dataset.default.as_slice())
        {
            // A bare WITH leaves named graphs unrestricted
            writeln!(f, "WITH {graph}")?;
            using = None;
        }
        if !self.delete.is_empty() {
            writeln!(f, "DELETE {{")?;
            for quad in &self.delete {
                writeln!(f, "\t{quad} .")?;
            }
            writeln!(f, "}}")?;
        }
        if !self.insert.is_empty() || self.delete.is_empty() {
            writeln!(f, "INSERT {{")?;
            for quad in &self.insert {
                writeln!(f, "\t{quad} .")?;
            }
            writeln!(f, "}}")?;
        }
        if let Some(using) = using {
            for g in &using.default {
                writeln!(f, "USING {g}")?;
            }
            if let Some(named) = &using.named {
                for g in named {
                    writeln!(f, "USING NAMED {g}")?;
                }
            }
        }
        let mut pattern = &*self.pattern;
        // We ignore the root projection, it's useless
        if let QueryExpression::Project { inner, .. } = pattern {
            pattern = inner;
        }
        write!(f, " WHERE {{ {pattern} }}")
    }
}

impl From<DeleteInsertOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: DeleteInsertOperation) -> Self {
        Self::DeleteInsert(op)
    }
}

impl From<DeleteInsertOperation> for UpdateOperation {
    #[inline]
    fn from(op: DeleteInsertOperation) -> Self {
        Self::DeleteInsert(op)
    }
}

/// The [load](https://www.w3.org/TR/sparql11-update/#defn_loadOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct LoadOperation {
    pub silent: bool,
    pub source: NamedNode,
    pub destination: Option<NamedNode>,
}

impl LoadOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(load ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        write!(f, "{}", self.source)?;
        if let Some(destination) = &self.destination {
            write!(f, " {destination}")?;
        }
        f.write_str(")")
    }
}

impl fmt::Display for LoadOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LOAD ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{}", self.source)?;
        if let Some(destination) = &self.destination {
            write!(f, " INTO GRAPH {destination}")?;
        }
        Ok(())
    }
}

impl From<LoadOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: LoadOperation) -> Self {
        Self::Load(op)
    }
}

impl From<LoadOperation> for UpdateOperation {
    #[inline]
    fn from(op: LoadOperation) -> Self {
        Self::Load(op)
    }
}

/// The [clear](https://www.w3.org/TR/sparql11-update/#defn_clearOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct ClearOperation {
    pub silent: bool,
    pub graph: GraphTarget,
}

impl ClearOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(clear ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        self.graph.fmt_sse(f)?;
        f.write_str(")")
    }
}

impl fmt::Display for ClearOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CLEAR ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{}", self.graph)
    }
}

impl From<ClearOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: ClearOperation) -> Self {
        Self::Clear(op)
    }
}

impl From<ClearOperation> for UpdateOperation {
    #[inline]
    fn from(op: ClearOperation) -> Self {
        Self::Clear(op)
    }
}

/// The [create](https://www.w3.org/TR/sparql11-update/#defn_createOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct CreateOperation {
    pub silent: bool,
    pub graph: NamedNode,
}

impl CreateOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(create ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        write!(f, "{})", self.graph)
    }
}

impl fmt::Display for CreateOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CREATE ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "GRAPH {}", self.graph)
    }
}

impl From<CreateOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: CreateOperation) -> Self {
        Self::Create(op)
    }
}

impl From<CreateOperation> for UpdateOperation {
    #[inline]
    fn from(op: CreateOperation) -> Self {
        Self::Create(op)
    }
}

/// The [drop](https://www.w3.org/TR/sparql11-update/#defn_dropOperation) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct DropOperation {
    pub silent: bool,
    pub graph: GraphTarget,
}

impl DropOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(drop ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        self.graph.fmt_sse(f)?;
        f.write_str(")")
    }
}

impl fmt::Display for DropOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DROP ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{}", self.graph)
    }
}

impl From<DropOperation> for GraphUpdateOperation {
    #[inline]
    fn from(op: DropOperation) -> Self {
        Self::Drop(op)
    }
}

impl From<DropOperation> for UpdateOperation {
    #[inline]
    fn from(op: DropOperation) -> Self {
        Self::Drop(op)
    }
}

/// The [ADD](https://www.w3.org/TR/sparql12-update/#add) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct AddOperation {
    pub silent: bool,
    pub source: GraphName,
    pub destination: GraphName,
}

impl AddOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(add ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        self.source.fmt_sse(f)?;
        f.write_char(' ')?;
        self.destination.fmt_sse(f)?;
        f.write_str(")")
    }
}

impl fmt::Display for AddOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ADD ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{} TO {}", self.source, self.destination)
    }
}

impl From<AddOperation> for UpdateOperation {
    #[inline]
    fn from(op: AddOperation) -> Self {
        Self::Add(op)
    }
}

/// The [COPY](https://www.w3.org/TR/sparql12-update/#copy) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct CopyOperation {
    pub silent: bool,
    pub source: GraphName,
    pub destination: GraphName,
}

impl CopyOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(copy ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        self.source.fmt_sse(f)?;
        f.write_char(' ')?;
        self.destination.fmt_sse(f)?;
        f.write_str(")")
    }
}

impl fmt::Display for CopyOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("COPY ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{} TO {}", self.source, self.destination)
    }
}

impl From<CopyOperation> for UpdateOperation {
    #[inline]
    fn from(op: CopyOperation) -> Self {
        Self::Copy(op)
    }
}

/// The [MOVE](https://www.w3.org/TR/sparql12-update/#move) update operation.
#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub struct MoveOperation {
    pub silent: bool,
    pub source: GraphName,
    pub destination: GraphName,
}

impl MoveOperation {
    /// Formats using the [SPARQL S-Expression syntax](https://jena.apache.org/documentation/notes/sse.html).
    fn fmt_sse(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("(move ")?;
        if self.silent {
            f.write_str("silent ")?;
        }
        self.source.fmt_sse(f)?;
        f.write_char(' ')?;
        self.destination.fmt_sse(f)?;
        f.write_str(")")
    }
}

impl fmt::Display for MoveOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MOVE ")?;
        if self.silent {
            f.write_str("SILENT ")?;
        }
        write!(f, "{} TO {}", self.source, self.destination)
    }
}

impl From<MoveOperation> for UpdateOperation {
    #[inline]
    fn from(op: MoveOperation) -> Self {
        Self::Move(op)
    }
}

fn copy_graph(source: GraphName, destination: GraphName) -> DeleteInsertOperation {
    let subject = Variable::new_unchecked("s");
    let predicate = Variable::new_unchecked("p");
    let object = Variable::new_unchecked("o");
    let bgp = QueryExpression::Bgp {
        patterns: vec![TriplePattern::new(
            subject.clone(),
            predicate.clone(),
            object.clone(),
        )],
    };
    DeleteInsertOperation {
        base_iri: None,
        delete: Vec::new(),
        insert: vec![QuadTemplate {
            subject: subject.into(),
            predicate: predicate.into(),
            object: object.into(),
            graph_name: destination.into(),
        }],
        using: None,
        pattern: Box::new(match source {
            GraphName::NamedNode(source) => QueryExpression::Graph {
                name: source.into(),
                inner: Box::new(bgp),
            },
            GraphName::DefaultGraph => bgp,
        }),
    }
}

fn serialize_quads(quads: &[Quad], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for quad in quads {
        if quad.graph_name == GraphName::DefaultGraph {
            writeln!(f, "\t{} {} {} .", quad.subject, quad.predicate, quad.object)?;
        } else {
            writeln!(
                f,
                "\tGRAPH {} {{ {} {} {} }}",
                quad.graph_name, quad.subject, quad.predicate, quad.object
            )?;
        }
    }
    Ok(())
}

fn write_ground_quads(quads: &[GroundQuad], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for quad in quads {
        if quad.graph_name == GraphName::DefaultGraph {
            writeln!(f, "\t{} {} {} .", quad.subject, quad.predicate, quad.object)?;
        } else {
            writeln!(
                f,
                "\tGRAPH {} {{ {} {} {} }}",
                quad.graph_name, quad.subject, quad.predicate, quad.object
            )?;
        }
    }
    Ok(())
}
