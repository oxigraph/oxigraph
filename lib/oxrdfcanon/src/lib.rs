#![cfg_attr(doc, doc = include_str!("../README.md"))]
#![doc(test(attr(deny(warnings))))]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]

use oxrdf::{BlankNode, GraphName, NamedOrBlankNode, Quad, Term, Triple};
use oxstr::{OxString, oxformat};
#[cfg(feature = "rdfc-10")]
use sha2::{Digest, Sha256, Sha384};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::iter;

/// Canonicalize an RDF dataset or an RDF graph following the provided [`CanonicalizationAlgorithm`].
///
/// The canonicalization process changes blank node identifiers such that two datasets/graphs with
/// the same content but blank node identifiers end up equal.
///
/// Note that adding new blank nodes can change the canonical identifiers everywhere in the dataset.
///
/// The work budget is unlimited by default. Use [`with_complexity_limit`](Self::with_complexity_limit)
/// to bound the number of Hash N-Degree Quads calls and permutations.
///
/// ```
/// use oxrdf::{Graph, Triple};
/// use oxrdfcanon::{CanonicalizationAlgorithm, RdfCanonicalizer};
///
/// let left: Graph = ["_:left <http://example.com/p> _:left".parse::<Triple>()?]
///     .into_iter()
///     .collect();
/// let right: Graph = ["_:right <http://example.com/p> _:right".parse::<Triple>()?]
///     .into_iter()
///     .collect();
/// assert_ne!(left, right);
///
/// let canonicalizer = RdfCanonicalizer::new(CanonicalizationAlgorithm::Unstable);
/// let left = canonicalizer.canonicalize_graph(left)?.collect::<Graph>();
/// let right = canonicalizer.canonicalize_graph(right)?.collect::<Graph>();
/// assert_eq!(left, right);
/// # Ok::<_, Box<dyn std::error::Error>>(())
/// ```
#[derive(Default)]
pub struct RdfCanonicalizer {
    algorithm: CanonicalizationAlgorithm,
    complexity_limit: Option<usize>,
}

impl RdfCanonicalizer {
    #[inline]
    pub fn new(algorithm: CanonicalizationAlgorithm) -> Self {
        Self {
            algorithm,
            complexity_limit: None,
        }
    }

    /// Sets the work budget per blank node whose first-degree hash is shared.
    ///
    /// The limit is multiplied by the number of such blank nodes.
    /// Each run allows up to that many [Hash N-Degree Quads](https://www.w3.org/TR/rdf-canon/#hash-nd-quads)
    /// calls and, separately, up to that many permutations. A limit of zero allows
    /// only inputs that can be resolved by first-degree hashing.
    ///
    /// Exceeding either budget returns [`CanonicalizationError::TooComplex`].
    #[inline]
    #[must_use]
    pub fn with_complexity_limit(mut self, limit: usize) -> Self {
        self.complexity_limit = Some(limit);
        self
    }

    /// Returns a canonicalized dataset by renaming its blank nodes.
    ///
    /// The canonicalization process changes blank node identifiers such that two datasets/graphs with
    /// the same content but blank node identifiers end up equal.
    ///
    /// Note that adding new blank nodes can change the canonical identifiers everywhere in the dataset.
    /// Repeated quads are returned in input order and count once when assigning canonical identifiers.
    ///
    /// See [`canonicalize_dataset_blank_nodes`](Self::canonicalize_dataset_blank_nodes) to get
    /// a mapping between the input dataset blank node ids and the canonical blank node ids.
    ///
    /// Returns [`CanonicalizationError::TooComplex`] if a configured
    /// [work budget](Self::with_complexity_limit) is exceeded.
    ///
    /// ```
    /// use oxrdf::{Dataset, Quad};
    /// use oxrdfcanon::{CanonicalizationAlgorithm, RdfCanonicalizer};
    ///
    /// let left: Dataset = ["_:left <http://example.com/p> _:left".parse::<Quad>()?]
    ///     .into_iter()
    ///     .collect();
    /// let right: Dataset = ["_:right <http://example.com/p> _:right".parse::<Quad>()?]
    ///     .into_iter()
    ///     .collect();
    /// assert_ne!(left, right);
    ///
    /// let canonicalizer = RdfCanonicalizer::new(CanonicalizationAlgorithm::Unstable);
    /// let left = canonicalizer
    ///     .canonicalize_dataset(left)?
    ///     .collect::<Dataset>();
    /// let right = canonicalizer
    ///     .canonicalize_dataset(right)?
    ///     .collect::<Dataset>();
    /// assert_eq!(left, right);
    /// # Ok::<_, Box<dyn std::error::Error>>(())
    /// ```
    pub fn canonicalize_dataset(
        &self,
        quads: impl IntoIterator<Item = Quad>,
    ) -> Result<impl Iterator<Item = Quad>, CanonicalizationError> {
        let mut quads = quads.into_iter().collect::<Vec<_>>();
        let mapping = blank_node_mapping(&quads, self.algorithm, self.complexity_limit)?;
        for quad in &mut quads {
            rename_quad_blank_nodes(quad, &|node| mapping[node].clone());
        }
        Ok(quads.into_iter())
    }

    /// Returns a canonicalized graph by renaming its blank nodes.
    ///
    /// ```
    /// use oxrdf::{Graph, Triple};
    /// use oxrdfcanon::{CanonicalizationAlgorithm, RdfCanonicalizer};
    ///
    /// let left: Graph = ["_:left <http://example.com/p> _:left".parse::<Triple>()?]
    ///     .into_iter()
    ///     .collect();
    /// let right: Graph = ["_:right <http://example.com/p> _:right".parse::<Triple>()?]
    ///     .into_iter()
    ///     .collect();
    /// assert_ne!(left, right);
    ///
    /// let canonicalizer = RdfCanonicalizer::new(CanonicalizationAlgorithm::Unstable);
    /// let left = canonicalizer.canonicalize_graph(left)?.collect::<Graph>();
    /// let right = canonicalizer.canonicalize_graph(right)?.collect::<Graph>();
    /// assert_eq!(left, right);
    /// # Ok::<_, Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// See [`canonicalize_dataset`](Self::canonicalize_dataset) for details.
    pub fn canonicalize_graph(
        &self,
        triples: impl IntoIterator<Item = Triple>,
    ) -> Result<impl Iterator<Item = Triple>, CanonicalizationError> {
        Ok(self
            .canonicalize_dataset(
                triples
                    .into_iter()
                    .map(|triple| triple.in_graph(GraphName::DefaultGraph)),
            )?
            .map(Triple::from))
    }

    /// Maps each blank node in a dataset to its canonical blank node.
    ///
    /// See [`canonicalize_dataset`](Self::canonicalize_dataset) to return the dataset with canonical blank nodes.
    pub fn canonicalize_dataset_blank_nodes<'a>(
        &self,
        quads: impl Iterator<Item = &'a Quad>,
    ) -> Result<HashMap<BlankNode, BlankNode>, CanonicalizationError> {
        blank_node_mapping(quads, self.algorithm, self.complexity_limit)
    }
}

/// An algorithm used to canonicalize graphs and datasets.
///
/// See [`RdfCanonicalizer`].
#[derive(Default, Debug, Clone, Copy, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum CanonicalizationAlgorithm {
    /// The algorithm preferred by OxRDF.
    ///
    /// <div class="warning">The canonicalization algorithm is not stable and canonical blank node ids might change between versions.</div>
    #[default]
    Unstable,
    /// The algorithm preferred by OxRDF but outputting ids based on hashes.
    ///
    /// This enables to use the blank node ids for diffing, additions or deletions of triples affect less blank node ids.
    ///
    /// <div class="warning">The canonicalization algorithm is not stable and canonical blank node ids might change between versions.</div>
    UnstableHashedIds,
    /// The [RDF Canonicalization algorithm version 1.0](https://www.w3.org/TR/rdf-canon/#dfn-rdfc-1-0) parametrized with its used [hash algorithm](CanonicalizationHashAlgorithm).
    ///
    /// Triple terms are unsupported.
    #[cfg(feature = "rdfc-10")]
    Rdfc1_0 {
        hash_algorithm: CanonicalizationHashAlgorithm,
    },
}

/// The hash function to use to canonicalize graphs and datasets.
///
/// See [`RdfCanonicalizer`].
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum CanonicalizationHashAlgorithm {
    #[cfg(feature = "rdfc-10")]
    Sha256,
    #[cfg(feature = "rdfc-10")]
    Sha384,
}

/// Error returned by the [`RdfCanonicalizer`]
#[derive(Debug, thiserror::Error, Clone)]
#[non_exhaustive]
pub enum CanonicalizationError {
    /// Returned when the input is too complex according to the constant set in [`RdfCanonicalizer::with_complexity_limit`]
    #[error(
        "the input is too complex and the canonicalization algorithm reached the defined limit"
    )]
    TooComplex,
    /// Returned when the selected algorithm does not support triple terms
    #[error("the canonicalization algorithm does not support triple terms in this configuration")]
    UnsupportedTripleTerm,
}

type QuadsPerBlankNode<'a> = HashMap<&'a BlankNode, Vec<&'a Quad>>;

/// A RDFC [canonicalization state](https://www.w3.org/TR/rdf-canon/#canon-state)
struct CanonicalizationState<'a, 'hash> {
    blank_node_to_quads_map: QuadsPerBlankNode<'a>,
    first_degree_hashes: HashMap<&'a BlankNode, &'hash str>,
    canonical_issuer: IdentifierIssuer<'a>,
}

/// A RDFC [identifier issuer](https://www.w3.org/TR/rdf-canon/#dfn-identifier-issuer)
#[derive(Clone)]
struct IdentifierIssuer<'a> {
    identifier_prefix: &'static str,
    identifier_counter: u32,
    issued_identifier_map: HashMap<&'a BlankNode, BlankNode>,
    issued_identifier_order: Vec<&'a BlankNode>,
    already_issued_identifiers: HashSet<BlankNode>,
}

impl<'a> IdentifierIssuer<'a> {
    fn new(identifier_prefix: &'static str) -> Self {
        Self {
            identifier_prefix,
            identifier_counter: 0,
            issued_identifier_map: HashMap::new(),
            issued_identifier_order: Vec::new(),
            already_issued_identifiers: HashSet::new(),
        }
    }

    /// RDFC [Issue Identifier Algorithm](https://www.w3.org/TR/rdf-canon/#issue-identifier)
    fn issue(
        &mut self,
        blank_node: &'a BlankNode,
        algorithm: CanonicalizationAlgorithm,
        hash: &str,
    ) -> &BlankNode {
        self.issued_identifier_map
            .entry(blank_node)
            .or_insert_with(|| {
                let issued_identifier = if algorithm == CanonicalizationAlgorithm::UnstableHashedIds
                {
                    let mut issued_identifier = BlankNode::new_unchecked(OxString::new_owned(hash));
                    let mut i = 0;
                    while !self
                        .already_issued_identifiers
                        .insert(issued_identifier.clone())
                    {
                        i += 1;
                        issued_identifier = BlankNode::new_unchecked(oxformat!("{hash}{i}"));
                    }
                    issued_identifier
                } else {
                    let issued_identifier = BlankNode::new_unchecked(oxformat!(
                        "{}{}",
                        self.identifier_prefix,
                        self.identifier_counter
                    ));
                    self.identifier_counter += 1;
                    issued_identifier
                };
                self.issued_identifier_order.push(blank_node);
                issued_identifier
            })
    }
}

struct CanonicalizationBudget {
    calls: usize,
    permutations: usize,
}

fn generate_permutations(mut items: Vec<&BlankNode>) -> impl Iterator<Item = Vec<&BlankNode>> {
    // Starting from sorted items, lexicographic order visits each distinct permutation once.
    items.sort_unstable_by_key(|node| node.as_str());
    iter::successors(Some(items), |items| {
        let pivot = items
            .array_windows()
            .rposition(|[left, right]| left.as_str() < right.as_str())?;
        // The suffix is descending, so its last item greater than the pivot is its successor.
        let successor = pivot
            + items[pivot + 1..].partition_point(|node| node.as_str() > items[pivot].as_str());
        let mut next = items.clone();
        next.swap(pivot, successor);
        next[pivot + 1..].reverse();
        Some(next)
    })
}

fn blank_node_mapping<'a>(
    quads: impl IntoIterator<Item = &'a Quad>,
    algorithm: CanonicalizationAlgorithm,
    complexity_limit: Option<usize>,
) -> Result<HashMap<BlankNode, BlankNode>, CanonicalizationError> {
    let hash_algorithm = match algorithm {
        CanonicalizationAlgorithm::Unstable | CanonicalizationAlgorithm::UnstableHashedIds => None,
        #[cfg(feature = "rdfc-10")]
        CanonicalizationAlgorithm::Rdfc1_0 { hash_algorithm } => Some(hash_algorithm),
    };
    let supports_triple_terms = cfg!(feature = "rdf-12") && hash_algorithm.is_none();
    // https://www.w3.org/TR/rdf-canon/#canon-algo-algo
    // 1)
    let mut blank_node_to_quads_map = QuadsPerBlankNode::new();
    let mut canonical_issuer = IdentifierIssuer::new("c14n");
    // 2)
    let mut seen_quads = HashSet::new();
    for quad in quads {
        if !supports_triple_terms
            && !matches!(
                quad.object,
                Term::NamedNode(_) | Term::BlankNode(_) | Term::Literal(_)
            )
        {
            return Err(CanonicalizationError::UnsupportedTripleTerm);
        }
        if !seen_quads.insert(quad) {
            continue;
        }
        index_triple_blank_nodes(quad.as_triple(), quad, &mut blank_node_to_quads_map);
        if let GraphName::BlankNode(bnode) = &quad.graph_name {
            index_blank_node(bnode, quad, &mut blank_node_to_quads_map);
        }
    }
    drop(seen_quads);
    // 3)
    let mut hash_to_blank_nodes = BTreeMap::<_, Vec<_>>::new();
    for (&node, quads) in &blank_node_to_quads_map {
        // 3.1)
        let hash = hash_first_degree_quads(quads, node, hash_algorithm);
        // 3.2)
        hash_to_blank_nodes.entry(hash).or_default().push(node);
    }
    // 4)
    hash_to_blank_nodes.retain(|hash, identifier_list| {
        if let [node] = identifier_list.as_slice() {
            canonical_issuer.issue(node, algorithm, hash);
            return false;
        }
        true
    });
    // Singleton groups already have canonical identifiers. Cache the remaining hashes
    // by blank node, borrowing each hash from its group.
    let ambiguous_blank_nodes = hash_to_blank_nodes.values().map(Vec::len).sum::<usize>();
    let mut first_degree_hashes = HashMap::with_capacity(ambiguous_blank_nodes);
    for (hash, nodes) in &hash_to_blank_nodes {
        first_degree_hashes.extend(nodes.iter().map(|&node| (node, hash.as_str())));
    }
    let mut canonicalization_state = CanonicalizationState {
        blank_node_to_quads_map,
        first_degree_hashes,
        canonical_issuer,
    };
    // https://www.w3.org/TR/rdf-canon/#h-note-9
    let mut budget = complexity_limit.map(|limit| {
        let limit = limit.saturating_mul(ambiguous_blank_nodes);
        CanonicalizationBudget {
            calls: limit,
            permutations: limit,
        }
    });
    // 5)
    for (hash, identifier_list) in &hash_to_blank_nodes {
        // 5.1)
        let mut hash_path_list = Vec::new();
        // 5.2)
        for &n in identifier_list {
            // 5.2.1)
            if canonicalization_state
                .canonical_issuer
                .issued_identifier_map
                .contains_key(&n)
            {
                continue;
            }
            // 5.2.2)
            let mut temporary_issuer = IdentifierIssuer::new("b");
            // 5.2.3)
            temporary_issuer.issue(n, algorithm, hash);
            // 5.2.4)
            hash_path_list.push(hash_n_degree_quads(
                &canonicalization_state,
                n,
                temporary_issuer,
                algorithm,
                hash_algorithm,
                &mut budget,
            )?);
        }
        // 5.3)
        hash_path_list.sort_unstable_by(|(_, hl), (_, hr)| hl.cmp(hr));
        for (result_identifier_issuer, _) in hash_path_list {
            // 5.3.1)
            for existing_identifier in result_identifier_issuer.issued_identifier_order {
                canonicalization_state
                    .canonical_issuer
                    .issue(existing_identifier, algorithm, hash);
            }
        }
    }
    // 6)
    Ok(canonicalization_state
        .canonical_issuer
        .issued_identifier_map
        .into_iter()
        .map(|(from, to)| (from.clone(), to))
        .collect())
}

fn index_triple_blank_nodes<'a>(
    triple: &'a Triple,
    quad: &'a Quad,
    blank_node_to_quads_map: &mut QuadsPerBlankNode<'a>,
) {
    if let NamedOrBlankNode::BlankNode(bnode) = &triple.subject {
        index_blank_node(bnode, quad, blank_node_to_quads_map);
    }
    if let Term::BlankNode(bnode) = &triple.object {
        index_blank_node(bnode, quad, blank_node_to_quads_map);
    }
    #[cfg(feature = "rdf-12")]
    if let Term::Triple(triple) = &triple.object {
        index_triple_blank_nodes(triple, quad, blank_node_to_quads_map);
    }
}

fn index_blank_node<'a>(
    bnode: &'a BlankNode,
    quad: &'a Quad,
    blank_node_to_quads_map: &mut QuadsPerBlankNode<'a>,
) {
    let entry = blank_node_to_quads_map.entry(bnode).or_default();
    // The same quad can contain this blank node in multiple positions.
    if entry.last().is_none_or(|&last| !std::ptr::eq(last, quad)) {
        entry.push(quad);
    }
}

/// RDFC [Hash First Degree Quads](https://www.w3.org/TR/rdf-canon/#hash-1d-quads)
fn hash_first_degree_quads(
    quads: &[&Quad],
    reference_blank_node_identifier: &BlankNode,
    hash_algorithm: Option<CanonicalizationHashAlgorithm>,
) -> String {
    // 1)
    let mut nquads = Vec::with_capacity(quads.len());
    // 3)
    for &quad in quads {
        // 3.1)
        let mut quad = quad.clone();
        rename_quad_blank_nodes(&mut quad, &|node| {
            BlankNode::new_unchecked(if node == reference_blank_node_identifier {
                "a"
            } else {
                "z"
            })
        });
        nquads.push(format!("{quad} .\n"));
    }
    // 3)
    nquads.sort_unstable();
    // 4)
    hash_function(&nquads.join(""), hash_algorithm)
}

/// RDFC [Hash Related Blank Node](https://www.w3.org/TR/rdf-canon/#hash-related-blank-node)
fn hash_related_blank_node<'a>(
    canonicalization_state: &CanonicalizationState<'a, '_>,
    related: &'a BlankNode,
    quad: &'a Quad,
    issuer: &IdentifierIssuer<'a>,
    position: &str,
    hash_algorithm: Option<CanonicalizationHashAlgorithm>,
) -> String {
    // 1)
    let mut input = position.to_owned();
    // 2)
    if position != "g" {
        input.push('<');
        input.push_str(quad.predicate.as_str());
        input.push('>');
    }
    // 3)
    if let Some(id) = canonicalization_state
        .canonical_issuer
        .issued_identifier_map
        .get(&related)
        .or_else(|| issuer.issued_identifier_map.get(&related))
    {
        input.push_str("_:");
        input.push_str(id.as_str());
    } else {
        // 4)
        input.push_str(canonicalization_state.first_degree_hashes[&related]);
    }
    // 5)
    hash_function(&input, hash_algorithm)
}

/// RDFC [Hash N Degree Quads](https://www.w3.org/TR/rdf-canon/#hash-nd-quads)
fn hash_n_degree_quads<'a>(
    canonicalization_state: &CanonicalizationState<'a, '_>,
    identifier: &'a BlankNode,
    mut issuer: IdentifierIssuer<'a>,
    algorithm: CanonicalizationAlgorithm,
    hash_algorithm: Option<CanonicalizationHashAlgorithm>,
    budget: &mut Option<CanonicalizationBudget>,
) -> Result<(IdentifierIssuer<'a>, String), CanonicalizationError> {
    if let Some(budget) = budget {
        budget.calls = budget
            .calls
            .checked_sub(1)
            .ok_or(CanonicalizationError::TooComplex)?;
    }
    // 1)
    let mut h_n = BTreeMap::<_, Vec<_>>::new();
    // 2)
    let quads = &canonicalization_state.blank_node_to_quads_map[&identifier];
    // 3)
    for quad in quads {
        // 3.1)
        let mut record_related = |component: &'a BlankNode, position| {
            if component != identifier {
                let hash = hash_related_blank_node(
                    canonicalization_state,
                    component,
                    quad,
                    &issuer,
                    position,
                    hash_algorithm,
                );
                h_n.entry(hash).or_default().push(component);
            }
        };
        if let NamedOrBlankNode::BlankNode(component) = &quad.subject {
            record_related(component, "s");
        }
        if let Term::BlankNode(component) = &quad.object {
            record_related(component, "o");
        }
        #[cfg(feature = "rdf-12")]
        if let Term::Triple(triple) = &quad.object {
            if let NamedOrBlankNode::BlankNode(component) = &triple.subject {
                record_related(component, "os");
            }
            if let Term::BlankNode(component) = &triple.object {
                record_related(component, "oo");
            }
        }
        if let GraphName::BlankNode(component) = &quad.graph_name {
            record_related(component, "g");
        }
    }
    // 4)
    let mut data_to_hash = String::new();
    // 5)
    for (related_hash, blank_node_list) in h_n {
        // 5.1)
        data_to_hash.push_str(&related_hash);
        // 5.2)
        let mut chosen_path = String::new();
        // 5.3)
        let mut chosen_issuer = IdentifierIssuer::new("");
        // 5.4)
        'perm: for p in generate_permutations(blank_node_list) {
            if let Some(budget) = budget {
                budget.permutations = budget
                    .permutations
                    .checked_sub(1)
                    .ok_or(CanonicalizationError::TooComplex)?;
            }
            // 5.4.1)
            let mut issuer_copy = issuer.clone();
            // 5.4.2)
            let mut path = String::new();
            // 5.4.3)
            let mut recursion_list = Vec::new();
            // 5.4.4)
            for related in p {
                // 5.4.4.1)
                let id = if let Some(id) = canonicalization_state
                    .canonical_issuer
                    .issued_identifier_map
                    .get(&related)
                {
                    id
                } else {
                    // 5.4.4.2)
                    // 5.4.4.2.1)
                    if !issuer_copy.issued_identifier_map.contains_key(&related) {
                        recursion_list.push(related);
                    }
                    // 5.4.4.2.2)
                    issuer_copy.issue(related, algorithm, &related_hash)
                };
                path.push_str("_:");
                path.push_str(id.as_str());
                // 5.4.4.3)
                if !chosen_path.is_empty() && path.len() >= chosen_path.len() && path > chosen_path
                {
                    continue 'perm;
                }
            }
            // 5.4.5)
            for related in recursion_list {
                // 5.4.5.1)
                let (result_identifier_issuer, result_hash) = hash_n_degree_quads(
                    canonicalization_state,
                    related,
                    issuer_copy,
                    algorithm,
                    hash_algorithm,
                    budget,
                )?;
                // 5.4.5.2)
                path.push_str("_:");
                path.push_str(result_identifier_issuer.issued_identifier_map[&related].as_str());
                // 5.4.5.3)
                path.push('<');
                path.push_str(&result_hash);
                path.push('>');
                // 5.4.5.4)
                issuer_copy = result_identifier_issuer;
                // 5.4.5.5)
                if !chosen_path.is_empty() && path.len() >= chosen_path.len() && path > chosen_path
                {
                    continue 'perm;
                }
            }
            // 5.4.6)
            if chosen_path.is_empty() || path < chosen_path {
                chosen_path = path;
                chosen_issuer = issuer_copy;
            }
        }
        // 5.5)
        data_to_hash.push_str(&chosen_path);
        // 5.6)
        issuer = chosen_issuer;
    }
    // 6)
    Ok((issuer, hash_function(&data_to_hash, hash_algorithm)))
}

fn hash_function(input: &str, hash_algorithm: Option<CanonicalizationHashAlgorithm>) -> String {
    match hash_algorithm {
        #[cfg(feature = "rdfc-10")]
        Some(CanonicalizationHashAlgorithm::Sha256) => hex::encode(Sha256::digest(input)),
        #[cfg(feature = "rdfc-10")]
        Some(CanonicalizationHashAlgorithm::Sha384) => hex::encode(Sha384::digest(input)),
        None => {
            let mut hasher = DefaultHasher::new();
            input.hash(&mut hasher);
            hasher.finish().to_string()
        }
    }
}

fn rename_quad_blank_nodes(quad: &mut Quad, rename: &impl Fn(&BlankNode) -> BlankNode) {
    rename_triple_blank_nodes(&mut quad.subject, &mut quad.object, rename);
    if let GraphName::BlankNode(node) = &mut quad.graph_name {
        *node = rename(node);
    }
}

fn rename_triple_blank_nodes(
    subject: &mut NamedOrBlankNode,
    object: &mut Term,
    rename: &impl Fn(&BlankNode) -> BlankNode,
) {
    if let NamedOrBlankNode::BlankNode(node) = subject {
        *node = rename(node);
    }
    if let Term::BlankNode(node) = object {
        *node = rename(node);
    }
    #[cfg(feature = "rdf-12")]
    if let Term::Triple(triple) = object {
        rename_triple_blank_nodes(&mut triple.subject, &mut triple.object, rename);
    }
}
