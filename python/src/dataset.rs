use crate::model::{PyBlankNode, PyGraphName, PyNamedNode, PyNamedOrBlankNode, PyQuad, PyTerm};
use oxigraph::model::{Dataset, Quad};
use oxrdfcanon::{
    CanonicalizationAlgorithm, CanonicalizationHashAlgorithm, CanonicalizationProcessor,
};
use pyo3::exceptions::{PyKeyError, PyRuntimeError};
use pyo3::prelude::*;
use std::collections::HashMap;
use std::fmt;

/// An in-memory `RDF dataset <https://www.w3.org/TR/rdf11-concepts/#dfn-rdf-dataset>`_.
///
/// It can accommodate a fairly large number of quads (in the few millions).
///
/// Use :py:class:`Store` if you need on-disk persistence or SPARQL.
///
/// :param quads: some quads to initialize the dataset with.
/// :type quads: collections.abc.Iterable[Quad] or None, optional
///
/// The :py:class:`str` function provides an N-Quads serialization:
///
/// >>> str(Dataset([Quad(NamedNode('http://example.com/s'), NamedNode('http://example.com/p'), NamedNode('http://example.com/o'), NamedNode('http://example.com/g'))]))
/// '<http://example.com/s> <http://example.com/p> <http://example.com/o> <http://example.com/g> .\n'
#[pyclass(name = "Dataset", module = "pyoxigraph", eq, str)]
#[derive(Eq, PartialEq, Debug)]
pub struct PyDataset {
    inner: Dataset,
}

#[pymethods]
impl PyDataset {
    #[new]
    #[pyo3(signature = (quads = None))]
    fn new(quads: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        let mut inner = Dataset::new();
        if let Some(quads) = quads {
            for quad in quads.try_iter()? {
                inner.insert(quad?.extract::<PyQuad>()?);
            }
        }
        Ok(Self { inner })
    }

    /// Looks for the quads with the given subject.
    ///
    /// :param subject: the quad subject.
    /// :type subject: NamedNode or BlankNode or Triple
    /// :return: an iterator of the quads.
    /// :rtype: collections.abc.Iterator[Quad]
    ///
    /// >>> store = Dataset([Quad(NamedNode('http://example.com'), NamedNode('http://example.com/p'), Literal('1'), NamedNode('http://example.com/g'))])
    /// >>> list(store.quads_for_subject(NamedNode('http://example.com')))
    /// [<Quad subject=<NamedNode value=http://example.com> predicate=<NamedNode value=http://example.com/p> object=<Literal value=1 datatype=<NamedNode value=http://www.w3.org/2001/XMLSchema#string>> graph_name=<NamedNode value=http://example.com/g>>]
    fn quads_for_subject(&self, subject: PyNamedOrBlankNode) -> QuadIter {
        QuadIter {
            inner: self
                .inner
                .quads_for_subject(&subject.into())
                .collect::<Vec<_>>()
                .into_iter(),
        }
    }

    /// Looks for the quads with the given predicate.
    ///
    /// :param predicate: the quad predicate.
    /// :type predicate: NamedNode
    /// :return: an iterator of the quads.
    /// :rtype: collections.abc.Iterator[Quad]
    ///
    /// >>> store = Dataset([Quad(NamedNode('http://example.com'), NamedNode('http://example.com/p'), Literal('1'), NamedNode('http://example.com/g'))])
    /// >>> list(store.quads_for_predicate(NamedNode('http://example.com/p')))
    /// [<Quad subject=<NamedNode value=http://example.com> predicate=<NamedNode value=http://example.com/p> object=<Literal value=1 datatype=<NamedNode value=http://www.w3.org/2001/XMLSchema#string>> graph_name=<NamedNode value=http://example.com/g>>]
    fn quads_for_predicate(&self, predicate: PyNamedNode) -> QuadIter {
        QuadIter {
            inner: self
                .inner
                .quads_for_predicate(&predicate.into())
                .collect::<Vec<_>>()
                .into_iter(),
        }
    }

    /// Looks for the quads with the given object.
    ///
    /// :param object: the quad object.
    /// :type object: NamedNode or BlankNode or Literal or Triple
    /// :return: an iterator of the quads.
    /// :rtype: collections.abc.Iterator[Quad]
    ///
    /// >>> store = Dataset([Quad(NamedNode('http://example.com'), NamedNode('http://example.com/p'), Literal('1'), NamedNode('http://example.com/g'))])
    /// >>> list(store.quads_for_object(Literal('1')))
    /// [<Quad subject=<NamedNode value=http://example.com> predicate=<NamedNode value=http://example.com/p> object=<Literal value=1 datatype=<NamedNode value=http://www.w3.org/2001/XMLSchema#string>> graph_name=<NamedNode value=http://example.com/g>>]
    fn quads_for_object(&self, object: PyTerm) -> QuadIter {
        QuadIter {
            inner: self
                .inner
                .quads_for_object(&object.into())
                .collect::<Vec<_>>()
                .into_iter(),
        }
    }

    /// Looks for the quads with the given graph name.
    ///
    /// :param graph_name: the quad graph name.
    /// :type graph_name: NamedNode or BlankNode or DefaultGraph
    /// :return: an iterator of the quads.
    /// :rtype: collections.abc.Iterator[Quad]
    ///
    /// >>> store = Dataset([Quad(NamedNode('http://example.com'), NamedNode('http://example.com/p'), Literal('1'), NamedNode('http://example.com/g'))])
    /// >>> list(store.quads_for_graph_name(NamedNode('http://example.com/g')))
    /// [<Quad subject=<NamedNode value=http://example.com> predicate=<NamedNode value=http://example.com/p> object=<Literal value=1 datatype=<NamedNode value=http://www.w3.org/2001/XMLSchema#string>> graph_name=<NamedNode value=http://example.com/g>>]
    fn quads_for_graph_name(&self, graph_name: PyGraphName) -> QuadIter {
        QuadIter {
            inner: self
                .inner
                .quads_for_graph_name(&graph_name.into())
                .collect::<Vec<_>>()
                .into_iter(),
        }
    }

    /// Adds a quad to the dataset.
    ///
    /// :param quad: the quad to add.
    /// :type quad: Quad
    /// :rtype: None
    ///
    /// >>> quad = Quad(NamedNode('http://example.com/s'), NamedNode('http://example.com/p'), NamedNode('http://example.com/o'), NamedNode('http://example.com/g'))
    /// >>> dataset = Dataset()
    /// >>> dataset.add(quad)
    /// >>> quad in dataset
    /// True
    fn add(&mut self, quad: PyQuad) {
        self.inner.insert(quad);
    }

    /// Removes a quad from the dataset and raises an exception if it is not in the set.
    ///
    /// :param quad: the quad to remove.
    /// :type quad: Quad
    /// :rtype: None
    /// :raises KeyError: if the element was not in the set.
    ///
    /// >>> quad = Quad(NamedNode('http://example.com/s'), NamedNode('http://example.com/p'), NamedNode('http://example.com/o'), NamedNode('http://example.com/g'))
    /// >>> dataset = Dataset([quad])
    /// >>> dataset.remove(quad)
    /// >>> quad in dataset
    /// False
    fn remove(&mut self, quad: &PyQuad) -> PyResult<()> {
        if self.inner.remove(quad.as_ref()) {
            Ok(())
        } else {
            Err(PyKeyError::new_err(format!(
                "{} is not in the Dataset",
                quad.as_ref()
            )))
        }
    }

    /// Removes a quad from the dataset if it is present.
    ///
    /// :param quad: the quad to remove.
    /// :type quad: Quad
    /// :rtype: None
    ///
    /// >>> quad = Quad(NamedNode('http://example.com/s'), NamedNode('http://example.com/p'), NamedNode('http://example.com/o'), NamedNode('http://example.com/g'))
    /// >>> dataset = Dataset([quad])
    /// >>> dataset.discard(quad)
    /// >>> quad in dataset
    /// False
    fn discard(&mut self, quad: &PyQuad) {
        self.inner.remove(quad.as_ref());
    }

    /// Removes all quads from the dataset.
    ///
    /// :rtype: None
    ///
    /// >>> quad = Quad(NamedNode('http://example.com/s'), NamedNode('http://example.com/p'), NamedNode('http://example.com/o'), NamedNode('http://example.com/g'))
    /// >>> dataset = Dataset([quad])
    /// >>> dataset.clear()
    /// >>> len(dataset)
    /// 0
    fn clear(&mut self) {
        self.inner.clear()
    }

    /// Canonicalizes the dataset by renaming blank nodes.
    ///
    /// Warning: Blank node ids depend on the current shape of the graph. Adding a new quad might change the ids of a lot of blank nodes.
    /// Hence, this canonization might not be suitable for diffs.
    ///
    /// Warning: This implementation's worst-case complexity is exponential with respect to the number of blank nodes in the input dataset.
    ///
    /// :param algorithm: the canonicalization algorithm to use.
    /// :type algorithm: CanonicalizationAlgorithm
    /// :param complexity_limit: the work budget per blank node with a shared first-degree hash.
    ///     The total budget applies separately to N-degree hash calls and permutations.
    ///     Use a nonnegative integer or None for unlimited work (the default).
    /// :type complexity_limit: int or None, optional
    /// :rtype: None
    /// :raises RuntimeError: if the dataset is too complex to canonicalize.
    ///
    /// >>> d1 = Dataset([Quad(BlankNode(), NamedNode('http://example.com/p'), BlankNode())])
    /// >>> d2 = Dataset([Quad(BlankNode(), NamedNode('http://example.com/p'), BlankNode())])
    /// >>> d1 == d2
    /// False
    /// >>> d1.canonicalize(CanonicalizationAlgorithm.UNSTABLE)
    /// >>> d2.canonicalize(CanonicalizationAlgorithm.UNSTABLE)
    /// >>> d1 == d2
    /// True
    #[pyo3(signature = (algorithm, complexity_limit = None))]
    fn canonicalize(
        &mut self,
        algorithm: &PyCanonicalizationAlgorithm,
        complexity_limit: Option<usize>,
    ) -> PyResult<()> {
        let canonicalized = algorithm
            .processor(complexity_limit)
            .canonicalize_dataset(&self.inner)
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?
            .collect();
        self.inner = canonicalized;
        Ok(())
    }

    /// Returns a map between the current dataset blank node and the canonicalized blank node
    /// to create a canonical dataset.
    ///
    /// See :py:func:`canonicalize` for more details.
    ///
    /// :param algorithm: the canonicalization algorithm to use.
    /// :type algorithm: CanonicalizationAlgorithm
    /// :param complexity_limit: the work budget per blank node with a shared first-degree hash.
    ///     See :py:func:`canonicalize` for how the budget is applied. Defaults to None.
    /// :type complexity_limit: int or None, optional
    /// :rtype: dict[BlankNode, BlankNode]
    /// :raises RuntimeError: if the dataset is too complex to canonicalize.
    ///
    /// >>> d1 = Dataset([Quad(BlankNode('a'), NamedNode('http://example.com/p'), Literal('b'))])
    /// >>> d1.canonicalize_blank_nodes(CanonicalizationAlgorithm.RDFC_1_0)
    /// {<BlankNode value=a>: <BlankNode value=c14n0>}
    #[pyo3(signature = (algorithm, complexity_limit = None))]
    fn canonicalize_blank_nodes(
        &self,
        algorithm: &PyCanonicalizationAlgorithm,
        complexity_limit: Option<usize>,
    ) -> PyResult<HashMap<PyBlankNode, PyBlankNode>> {
        let quads: Vec<_> = self.inner.iter().collect();
        Ok(algorithm
            .processor(complexity_limit)
            .canonicalize_dataset_blank_nodes(quads.iter())
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect())
    }

    fn __bool__(&self) -> bool {
        self.inner.is_empty()
    }

    fn __len__(&self) -> usize {
        self.inner.len()
    }

    fn __contains__(&self, quad: &PyQuad) -> bool {
        self.inner.contains(quad.as_ref())
    }

    fn __iter__(&self) -> QuadIter {
        // TODO: very inefficient
        QuadIter {
            inner: self.inner.iter().collect::<Vec<_>>().into_iter(),
        }
    }
}

impl fmt::Display for PyDataset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

#[pyclass(unsendable, module = "pyoxigraph")]
pub struct QuadIter {
    inner: std::vec::IntoIter<Quad>,
}

#[pymethods]
impl QuadIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self) -> Option<PyQuad> {
        Some(self.inner.next()?.into())
    }
}

/// RDF canonicalization algorithms.
///
/// The following algorithms are supported:
///
/// * :py:attr:`CanonicalizationAlgorithm.UNSTABLE`: an unstable algorithm preferred by PyOxigraph.
/// * :py:attr:`CanonicalizationAlgorithm.RDFC_1_0`: the `RDF Canonicalization algorithm version 1.0 <https://www.w3.org/TR/rdf-canon/#dfn-rdfc-1-0>`_.
/// * :py:attr:`CanonicalizationAlgorithm.RDFC_1_0_SHA_384`: the same algorithm with SHA-384 hash function.
#[pyclass(
    frozen,
    name = "CanonicalizationAlgorithm",
    module = "pyoxigraph",
    eq,
    hash
)]
#[derive(Eq, PartialEq, Hash)]
pub struct PyCanonicalizationAlgorithm {
    inner: CanonicalizationAlgorithm,
}

impl PyCanonicalizationAlgorithm {
    fn processor(&self, complexity_limit: Option<usize>) -> CanonicalizationProcessor {
        let mut processor = CanonicalizationProcessor::new(self.inner);
        if let Some(limit) = complexity_limit {
            processor = processor.with_complexity_limit(limit)
        }
        processor
    }
}

#[expect(clippy::multiple_inherent_impl)]
#[pymethods]
impl PyCanonicalizationAlgorithm {
    /// The algorithm preferred by PyOxigraph.
    ///
    /// Warning: Might change between Oxigraph versions. No stability guaranties.
    #[classattr]
    const UNSTABLE: Self = Self {
        inner: CanonicalizationAlgorithm::Unstable,
    };

    /// The algorithm preferred by PyOxigraph but outputting ids based on hashes.
    ///
    /// This enables to use the blank node ids for diffing, additions or deletions of triples affect less blank node ids.
    ///
    /// Warning: Might change between Oxigraph versions. No stability guaranties.
    #[classattr]
    const UNSTABLE_HASHED_IDS: Self = Self {
        inner: CanonicalizationAlgorithm::UnstableHashedIds,
    };

    /// The `RDF Canonicalization algorithm version 1.0 <https://www.w3.org/TR/rdf-canon/#dfn-rdfc-1-0>`_hash .
    #[classattr]
    const RDFC_1_0: Self = Self::RDFC_1_0_SHA_256;

    /// The `RDF Canonicalization algorithm version 1.0 <https://www.w3.org/TR/rdf-canon/#dfn-rdfc-1-0>`_ with the SHA-256 hash function (this is the default version of the algorithm).
    #[classattr]
    const RDFC_1_0_SHA_256: Self = Self {
        inner: CanonicalizationAlgorithm::Rdfc1_0 {
            hash_algorithm: CanonicalizationHashAlgorithm::Sha256,
        },
    };

    /// The `RDF Canonicalization algorithm version 1.0 <https://www.w3.org/TR/rdf-canon/#dfn-rdfc-1-0>`_ with the SHA-384 hash function.
    #[classattr]
    const RDFC_1_0_SHA_384: Self = Self {
        inner: CanonicalizationAlgorithm::Rdfc1_0 {
            hash_algorithm: CanonicalizationHashAlgorithm::Sha384,
        },
    };

    fn __repr__(&self) -> String {
        format!(
            "<CanonicalizationAlgorithm {}>",
            match self.inner {
                CanonicalizationAlgorithm::Unstable => "unstable",
                CanonicalizationAlgorithm::UnstableHashedIds => "unstable with ids based on hashes",
                CanonicalizationAlgorithm::Rdfc1_0 {
                    hash_algorithm: CanonicalizationHashAlgorithm::Sha256,
                } => "RDFC-1.0 (SHA-256)",
                CanonicalizationAlgorithm::Rdfc1_0 {
                    hash_algorithm: CanonicalizationHashAlgorithm::Sha384,
                } => "RDFC-1.0 (SHA-384)",
                CanonicalizationAlgorithm::Rdfc1_0 { .. } => "RDFC-1.0",
                _ => "unknown",
            }
        )
    }

    /// :rtype: CanonicalizationAlgorithm
    fn __copy__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    /// :type memo: typing.Any
    /// :rtype: CanonicalizationAlgorithm
    #[expect(unused_variables)]
    fn __deepcopy__<'a>(slf: PyRef<'a, Self>, memo: &'_ Bound<'_, PyAny>) -> PyRef<'a, Self> {
        slf
    }
}
