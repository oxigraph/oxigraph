use crate::model::{GraphName, NamedNode, Term};
#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
use crate::storage::RocksDbStorageReader;
use crate::storage::numeric_encoder::{
    Decoder, EncodedQuad, EncodedTerm, EncodedTriple, StrHash, StrHashHasher, StrLookup,
    insert_term,
};
use crate::storage::{CorruptionError, MemoryStorageReader, Statistic, StorageError};
use oxsdatatypes::Boolean;
use oxstr::OxString;
use rustc_hash::FxHashMap;
#[cfg(feature = "rdf-12")]
use spareval::ExpressionTriple;
use spareval::{ExpressionTerm, InternalQuad, InternalTriple, Precision, QueryableDataset};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::BuildHasherDefault;
#[cfg(feature = "rdf-12")]
use std::sync::Arc;

pub(super) struct DatasetView<R> {
    reader: R,
    extra: RefCell<HashMap<StrHash, OxString, BuildHasherDefault<StrHashHasher>>>,
    statistics: RefCell<FxHashMap<Statistic, Precision<u64>>>,
}

impl<R> DatasetView<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader,
            extra: RefCell::new(HashMap::default()),
            statistics: RefCell::default(),
        }
    }

    fn encode_term(&self, term: Term, contains_str: impl Fn(&StrHash) -> bool) -> EncodedTerm {
        let encoded = (&term).into();
        insert_term(term, &encoded, &mut |key, value| {
            if let Entry::Vacant(e) = self.extra.borrow_mut().entry(*key)
                && !contains_str(key)
            {
                e.insert(value);
            }
        });
        encoded
    }

    fn cached_statistic(
        &self,
        statistic: Statistic,
        estimate: impl FnOnce(&Statistic) -> Precision<u64>,
    ) -> Precision<u64> {
        *self
            .statistics
            .borrow_mut()
            .entry(statistic)
            .or_insert_with_key(estimate)
    }
}

impl<R: StrLookup> StrLookup for DatasetView<R> {
    fn get_str(&self, key: &StrHash) -> Result<Option<OxString>, StorageError> {
        Ok(if let Some(value) = self.extra.borrow().get(key) {
            Some(value.clone())
        } else {
            self.reader.get_str(key)?
        })
    }
}

impl DatasetView<MemoryStorageReader<'_>> {
    fn query_statistic(&self, statistic: Statistic) -> Precision<u64> {
        self.cached_statistic(statistic, |s| self.reader.statistic(s))
    }
}

impl<'a> QueryableDataset<'a> for DatasetView<MemoryStorageReader<'a>> {
    type InternalTerm = EncodedTerm;
    type Error = StorageError;

    fn internal_quads_for_pattern(
        &self,
        subject: Option<&EncodedTerm>,
        predicate: Option<&EncodedTerm>,
        object: Option<&EncodedTerm>,
        graph_name: Option<Option<&EncodedTerm>>,
    ) -> impl Iterator<Item = Result<InternalQuad<EncodedTerm>, StorageError>> + use<'a> {
        self.reader
            .quads_for_pattern(
                subject,
                predicate,
                object,
                graph_name.map(|graph_name| graph_name.unwrap_or(&EncodedTerm::DefaultGraph)),
            )
            .map(|q| Ok(q.into()))
    }

    fn internal_named_graphs(
        &self,
    ) -> impl Iterator<Item = Result<EncodedTerm, StorageError>> + use<'a> {
        self.reader.named_graphs().map(Ok)
    }

    fn contains_internal_graph_name(&self, graph_name: &EncodedTerm) -> Result<bool, StorageError> {
        Ok(self.reader.contains_named_graph(graph_name))
    }

    fn internalize_term(&self, term: Term) -> Result<EncodedTerm, StorageError> {
        Ok(self.encode_term(term, |key| self.reader.contains_str(key)))
    }

    fn externalize_term(&self, term: EncodedTerm) -> Result<Term, StorageError> {
        self.decode_term(&term)
    }

    fn externalize_expression_term(
        &self,
        term: EncodedTerm,
    ) -> Result<ExpressionTerm, StorageError> {
        externalize_expression_term(self, term)
    }

    fn internalize_expression_term(
        &self,
        term: ExpressionTerm,
    ) -> Result<EncodedTerm, StorageError> {
        internalize_expression_term(self, term)
    }

    fn internal_term_effective_boolean_value(
        &self,
        term: EncodedTerm,
    ) -> Result<Option<bool>, StorageError> {
        Ok(effective_boolean_value(&term))
    }

    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.query_statistic(Statistic::Quads(
            subject.cloned(),
            predicate.cloned(),
            object.cloned(),
            graph_name.cloned(),
        ))
    }

    fn named_graph_count(&self) -> Precision<u64> {
        self.query_statistic(Statistic::NamedGraphs)
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
impl DatasetView<RocksDbStorageReader<'_>> {
    fn query_statistic(&self, statistic: impl FnOnce() -> Statistic) -> Precision<u64> {
        let Some(summary) = self.reader.statistics() else {
            return Precision::Absent;
        };
        self.cached_statistic(statistic(), |s| summary.estimate(s, &self.reader))
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
impl<'a> QueryableDataset<'a> for DatasetView<RocksDbStorageReader<'a>> {
    type InternalTerm = EncodedTerm;
    type Error = StorageError;

    fn internal_quads_for_pattern(
        &self,
        subject: Option<&EncodedTerm>,
        predicate: Option<&EncodedTerm>,
        object: Option<&EncodedTerm>,
        graph_name: Option<Option<&EncodedTerm>>,
    ) -> impl Iterator<Item = Result<InternalQuad<EncodedTerm>, StorageError>> + use<'a> {
        self.reader
            .quads_for_pattern(
                subject,
                predicate,
                object,
                graph_name.map(|graph_name| graph_name.unwrap_or(&EncodedTerm::DefaultGraph)),
            )
            .map(|q| Ok(q?.into()))
    }

    fn internal_triples_for_pattern(
        &self,
        subject: Option<&EncodedTerm>,
        predicate: Option<&EncodedTerm>,
        object: Option<&EncodedTerm>,
        graph_names: Option<&[Option<EncodedTerm>]>,
    ) -> impl Iterator<Item = Result<InternalTriple<EncodedTerm>, StorageError>> + use<'a> {
        self.reader
            .triples_for_pattern(subject, predicate, object, graph_names)
            .map(|q| Ok(q?.into()))
    }

    fn internal_named_graphs(
        &self,
    ) -> impl Iterator<Item = Result<EncodedTerm, StorageError>> + use<'a> {
        self.reader.named_graphs()
    }

    fn contains_internal_graph_name(&self, graph_name: &EncodedTerm) -> Result<bool, StorageError> {
        self.reader.contains_named_graph(graph_name)
    }

    fn internalize_term(&self, term: Term) -> Result<EncodedTerm, StorageError> {
        Ok(self.encode_term(term, |key| {
            matches!(self.reader.contains_str(key), Ok(true))
        }))
    }

    fn externalize_term(&self, term: EncodedTerm) -> Result<Term, StorageError> {
        self.decode_term(&term)
    }

    fn externalize_expression_term(
        &self,
        term: EncodedTerm,
    ) -> Result<ExpressionTerm, StorageError> {
        externalize_expression_term(self, term)
    }

    fn internalize_expression_term(
        &self,
        term: ExpressionTerm,
    ) -> Result<EncodedTerm, StorageError> {
        internalize_expression_term(self, term)
    }

    fn internal_term_effective_boolean_value(
        &self,
        term: EncodedTerm,
    ) -> Result<Option<bool>, StorageError> {
        Ok(effective_boolean_value(&term))
    }

    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.query_statistic(|| {
            Statistic::Quads(
                subject.cloned(),
                predicate.cloned(),
                object.cloned(),
                graph_name.cloned(),
            )
        })
    }

    fn distinct_subject_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.query_statistic(|| {
            Statistic::DistinctSubjects(predicate.cloned(), graph_name.cloned())
        })
    }

    fn distinct_object_count(
        &self,
        predicate: Option<&NamedNode>,
        graph_name: Option<&GraphName>,
    ) -> Precision<u64> {
        self.query_statistic(|| Statistic::DistinctObjects(predicate.cloned(), graph_name.cloned()))
    }

    fn distinct_predicate_count(&self, graph_name: Option<&GraphName>) -> Precision<u64> {
        self.query_statistic(|| Statistic::DistinctPredicates(graph_name.cloned()))
    }

    fn named_graph_count(&self) -> Precision<u64> {
        self.query_statistic(|| Statistic::NamedGraphs)
    }
}

fn externalize_expression_term<'a>(
    dataset: &impl QueryableDataset<'a, InternalTerm = EncodedTerm, Error = StorageError>,
    term: EncodedTerm,
) -> Result<ExpressionTerm, StorageError> {
    Ok(match term {
        EncodedTerm::DefaultGraph => {
            return Err(CorruptionError::new("Unexpected default graph").into());
        }
        EncodedTerm::BooleanLiteral(value) => ExpressionTerm::BooleanLiteral(value),
        EncodedTerm::FloatLiteral(value) => ExpressionTerm::FloatLiteral(value),
        EncodedTerm::DoubleLiteral(value) => ExpressionTerm::DoubleLiteral(value),
        EncodedTerm::IntegerLiteral(value) => ExpressionTerm::IntegerLiteral(value),
        EncodedTerm::DecimalLiteral(value) => ExpressionTerm::DecimalLiteral(value),
        EncodedTerm::DateTimeLiteral(value) => ExpressionTerm::DateTimeLiteral(value),
        EncodedTerm::TimeLiteral(value) => ExpressionTerm::TimeLiteral(value),
        EncodedTerm::DateLiteral(value) => ExpressionTerm::DateLiteral(value),
        EncodedTerm::GYearMonthLiteral(value) => ExpressionTerm::GYearMonthLiteral(value),
        EncodedTerm::GYearLiteral(value) => ExpressionTerm::GYearLiteral(value),
        EncodedTerm::GMonthDayLiteral(value) => ExpressionTerm::GMonthDayLiteral(value),
        EncodedTerm::GDayLiteral(value) => ExpressionTerm::GDayLiteral(value),
        EncodedTerm::GMonthLiteral(value) => ExpressionTerm::GMonthLiteral(value),
        EncodedTerm::DurationLiteral(value) => ExpressionTerm::DurationLiteral(value),
        EncodedTerm::YearMonthDurationLiteral(value) => {
            ExpressionTerm::YearMonthDurationLiteral(value)
        }
        EncodedTerm::DayTimeDurationLiteral(value) => ExpressionTerm::DayTimeDurationLiteral(value),
        #[cfg(feature = "rdf-12")]
        EncodedTerm::Triple(t) => ExpressionTriple::new(
            dataset.externalize_expression_term(t.subject.clone())?,
            dataset.externalize_expression_term(t.predicate.clone())?,
            dataset.externalize_expression_term(t.object.clone())?,
        )
        .ok_or_else(|| CorruptionError::msg("Invalid triple term in the storage"))?
        .into(),
        _ => dataset.externalize_term(term)?.into(), // No escape
    })
}

fn internalize_expression_term<'a>(
    dataset: &impl QueryableDataset<'a, InternalTerm = EncodedTerm, Error = StorageError>,
    term: ExpressionTerm,
) -> Result<EncodedTerm, StorageError> {
    Ok(match term {
        ExpressionTerm::BooleanLiteral(value) => EncodedTerm::BooleanLiteral(value),
        ExpressionTerm::FloatLiteral(value) => EncodedTerm::FloatLiteral(value),
        ExpressionTerm::DoubleLiteral(value) => EncodedTerm::DoubleLiteral(value),
        ExpressionTerm::IntegerLiteral(value) => EncodedTerm::IntegerLiteral(value),
        ExpressionTerm::DecimalLiteral(value) => EncodedTerm::DecimalLiteral(value),
        ExpressionTerm::DateTimeLiteral(value) => EncodedTerm::DateTimeLiteral(value),
        ExpressionTerm::TimeLiteral(value) => EncodedTerm::TimeLiteral(value),
        ExpressionTerm::DateLiteral(value) => EncodedTerm::DateLiteral(value),
        ExpressionTerm::GYearMonthLiteral(value) => EncodedTerm::GYearMonthLiteral(value),
        ExpressionTerm::GYearLiteral(value) => EncodedTerm::GYearLiteral(value),
        ExpressionTerm::GMonthDayLiteral(value) => EncodedTerm::GMonthDayLiteral(value),
        ExpressionTerm::GDayLiteral(value) => EncodedTerm::GDayLiteral(value),
        ExpressionTerm::GMonthLiteral(value) => EncodedTerm::GMonthLiteral(value),
        ExpressionTerm::DurationLiteral(value) => EncodedTerm::DurationLiteral(value),
        ExpressionTerm::YearMonthDurationLiteral(value) => {
            EncodedTerm::YearMonthDurationLiteral(value)
        }
        ExpressionTerm::DayTimeDurationLiteral(value) => EncodedTerm::DayTimeDurationLiteral(value),
        #[cfg(feature = "rdf-12")]
        ExpressionTerm::Triple(t) => EncodedTerm::Triple(Arc::new(EncodedTriple {
            subject: dataset.internalize_expression_term(t.subject.into())?,
            predicate: dataset.internalize_expression_term(t.predicate.into())?,
            object: dataset.internalize_expression_term(t.object)?,
        })),
        _ => dataset.internalize_term(term.into())?, // No fast path
    })
}

fn effective_boolean_value(term: &EncodedTerm) -> Option<bool> {
    match *term {
        EncodedTerm::BooleanLiteral(value) => Some(value.into()),
        EncodedTerm::SmallStringLiteral(value) => Some(!value.is_empty()),
        EncodedTerm::BigStringLiteral { .. } => {
            Some(true) // A big literal can't be empty
        }
        EncodedTerm::FloatLiteral(value) => Some(Boolean::from(value).into()),
        EncodedTerm::DoubleLiteral(value) => Some(Boolean::from(value).into()),
        EncodedTerm::IntegerLiteral(value) => Some(Boolean::from(value).into()),
        EncodedTerm::DecimalLiteral(value) => Some(Boolean::from(value).into()),
        _ => None,
    }
}

impl From<EncodedQuad> for InternalQuad<EncodedTerm> {
    fn from(quad: EncodedQuad) -> Self {
        Self {
            subject: quad.subject,
            predicate: quad.predicate,
            object: quad.object,
            graph_name: if quad.graph_name.is_default_graph() {
                None
            } else {
                Some(quad.graph_name)
            },
        }
    }
}

impl From<EncodedTriple> for InternalTriple<EncodedTerm> {
    fn from(triple: EncodedTriple) -> Self {
        Self {
            subject: triple.subject,
            predicate: triple.predicate,
            object: triple.object,
        }
    }
}

#[cfg(test)]
#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
mod tests {
    use super::*;
    use crate::model::vocab::rdf;
    use crate::model::{Literal, Quad};
    use crate::storage::RocksDbStorage;
    use spareval::Precision::{Absent, Exact, Inexact};

    #[test]
    #[expect(clippy::panic_in_result_fn)]
    fn explicit_refresh_sees_deletions_in_a_separate_table() -> Result<(), StorageError> {
        let dir = tempfile::tempdir()?;
        let s = NamedNode::new_unchecked("urn:s");
        let p = NamedNode::new_unchecked("urn:p");
        let quad = |value: &'static str| {
            Quad::new(
                s.clone(),
                p.clone(),
                Literal::from(value),
                GraphName::DefaultGraph,
            )
        };
        {
            let storage = RocksDbStorage::open(dir.path())?;
            let mut tx = storage.start_transaction()?;
            tx.insert(quad("a"));
            tx.insert(quad("b"));
            tx.commit()?;
            storage.flush()?;
            let mut tx = storage.start_transaction()?;
            tx.remove(&quad("a"));
            tx.commit()?;
            storage.update_statistics()?;
            let dataset = DatasetView::new(storage.snapshot());
            assert_eq!(
                dataset.distinct_object_count(Some(&p), Some(&GraphName::DefaultGraph)),
                Inexact(1)
            );
        }
        let storage = RocksDbStorage::open_read_only(dir.path())?;
        let dataset = DatasetView::new(storage.snapshot());
        assert_eq!(
            dataset.quad_count(None, Some(&p), None, Some(&GraphName::DefaultGraph)),
            Inexact(1)
        );
        Ok(())
    }

    #[test]
    #[expect(clippy::panic_in_result_fn)]
    fn statistics_follow_flush_ingestion_and_compaction() -> Result<(), StorageError> {
        let dir = tempfile::tempdir()?;
        let s = NamedNode::new_unchecked("urn:s");
        let p = NamedNode::new_unchecked("urn:p");
        let g = NamedNode::new_unchecked("urn:g");
        let class = NamedNode::new_unchecked("urn:class");
        let default = Some(&GraphName::DefaultGraph);
        let first = Quad::new(
            s.clone(),
            p.clone(),
            Literal::from("first"),
            GraphName::DefaultGraph,
        );
        {
            let storage = RocksDbStorage::open(dir.path())?;
            let initial = DatasetView::new(storage.snapshot());
            assert_eq!(initial.named_graph_count(), Absent);
            let mut tx = storage.start_transaction()?;
            tx.insert(first.clone());
            tx.insert_named_graph(NamedNode::new_unchecked("urn:empty").into());
            tx.commit()?;
            storage.flush()?;
            let flushed = DatasetView::new(storage.snapshot());
            assert_eq!(
                flushed.quad_count(None, Some(&p), None, default),
                Inexact(1)
            );
            assert_eq!(flushed.named_graph_count(), Inexact(1));

            // Both loads share a subject, class and graph, but contain disjoint quads.
            for (i, name) in ["second", "third"].into_iter().enumerate() {
                let mut loader = storage.bulk_loader();
                loader.load_batch(
                    vec![
                        Quad::new(
                            s.clone(),
                            p.clone(),
                            Literal::from(name),
                            GraphName::DefaultGraph,
                        ),
                        Quad::new(
                            NamedNode::new_unchecked(format!("urn:{name}")),
                            rdf::TYPE,
                            class.clone(),
                            g.clone(),
                        ),
                    ],
                    1,
                )?;
                loader.commit()?;
                let loaded = DatasetView::new(storage.snapshot());
                assert_eq!(loaded.named_graph_count(), Inexact(2));
                assert_eq!(
                    loaded.quad_count(None, Some(&p), None, default),
                    Inexact(2 + i as u64)
                );
                assert_eq!(loaded.distinct_subject_count(Some(&p), default), Inexact(1));
                assert_eq!(
                    loaded.distinct_object_count(Some(&p), default),
                    Inexact(2 + i as u64)
                );
                assert_eq!(
                    loaded.quad_count(None, Some(&rdf::TYPE), Some(&class.clone().into()), None),
                    Inexact(1 + i as u64)
                );
            }
            // Existing readers retain their estimates even for a new statistic.
            assert_eq!(flushed.distinct_object_count(Some(&p), default), Inexact(1));
        }
        {
            let storage = RocksDbStorage::open_read_only(dir.path())?;
            let dataset = DatasetView::new(storage.snapshot());
            assert_eq!(dataset.quad_count(None, None, None, default), Inexact(3));
            assert_eq!(dataset.quad_count(None, None, None, None), Inexact(2));
            assert_eq!(
                dataset.distinct_object_count(Some(&rdf::TYPE), None),
                Inexact(1)
            );
        }
        let storage = RocksDbStorage::open(dir.path())?;
        let mut tx = storage.start_transaction()?;
        // Give the deletion an overlapping key range. With a single key
        // RocksDB can move the files without actually merging their contents.
        tx.remove(&first);
        for value in ["a", "z"] {
            tx.insert(Quad::new(
                s.clone(),
                p.clone(),
                Literal::from(value),
                GraphName::DefaultGraph,
            ));
        }
        tx.commit()?;
        storage.flush()?;
        // A tombstone must not be counted as an additional quad.
        let deleted = DatasetView::new(storage.snapshot());
        assert!(matches!(
            deleted.quad_count(None, None, None, default),
            Inexact(4 | 5)
        ));
        drop(deleted);
        storage.compact()?;
        let compacted = DatasetView::new(storage.snapshot());
        assert_eq!(compacted.quad_count(None, None, None, default), Inexact(4));
        assert_eq!(
            compacted.distinct_object_count(Some(&p), default),
            Inexact(4)
        );
        Ok(())
    }

    #[test]
    #[expect(clippy::panic_in_result_fn)]
    fn rocksdb_statistics() -> Result<(), StorageError> {
        let dir = tempfile::tempdir()?;
        let s = NamedNode::new_unchecked("urn:s");
        let p = NamedNode::new_unchecked("urn:p");
        let class = NamedNode::new_unchecked("urn:class");
        let g1 = NamedNode::new_unchecked("urn:g1");
        let g2 = NamedNode::new_unchecked("urn:g2");
        let default = Some(&GraphName::DefaultGraph);
        {
            let storage = RocksDbStorage::open(dir.path())?;
            let mut writer = storage.start_transaction()?;
            for graph in [
                GraphName::DefaultGraph,
                g1.clone().into(),
                g2.clone().into(),
            ] {
                writer.insert(Quad::new(s.clone(), rdf::TYPE, class.clone(), graph));
            }
            writer.insert(Quad::new(s.clone(), p.clone(), class.clone(), g1.clone()));
            writer.insert_named_graph(NamedNode::new_unchecked("urn:empty").into());
            writer.commit()?;

            let before = DatasetView::new(storage.snapshot());
            assert_eq!(before.named_graph_count(), Absent);
            storage.update_statistics()?;
            let mut writer = storage.start_transaction()?;
            writer.insert(Quad::new(
                s.clone(),
                p.clone(),
                s.clone(),
                GraphName::DefaultGraph,
            ));
            writer.commit()?;
        }
        let storage = RocksDbStorage::open_read_only(dir.path())?;
        let dataset = DatasetView::new(storage.snapshot());
        assert_eq!(dataset.named_graph_count(), Inexact(3));
        assert_eq!(dataset.quad_count(None, None, None, default), Inexact(1));
        assert_eq!(dataset.quad_count(None, None, None, None), Inexact(3));
        assert_eq!(
            dataset.quad_count(None, None, None, Some(&g1.into())),
            Absent
        );
        assert_eq!(dataset.distinct_predicate_count(None), Inexact(2));
        assert_eq!(dataset.distinct_subject_count(None, None), Inexact(1));
        assert_eq!(
            dataset.distinct_subject_count(Some(&rdf::TYPE), None),
            Inexact(1)
        );
        assert_eq!(
            dataset.distinct_object_count(Some(&rdf::TYPE), None),
            Inexact(1)
        );
        assert_eq!(
            dataset.quad_count(None, Some(&rdf::TYPE), Some(&class.into()), None),
            Inexact(2)
        );
        let missing = NamedNode::new_unchecked("urn:missing").into();
        assert_eq!(
            dataset.quad_count(Some(&missing), Some(&p), None, default),
            Exact(0)
        );

        storage.update_statistics()?;
        let updated = DatasetView::new(storage.snapshot());
        assert_eq!(updated.quad_count(None, None, None, default), Inexact(2));
        assert_eq!(dataset.quad_count(None, None, None, default), Inexact(1));
        Ok(())
    }
}
