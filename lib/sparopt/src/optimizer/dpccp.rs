//! DPccp ([Moerkotte and Neumann, VLDB 2006, §3](https://www.vldb.org/conf/2006/p930-moerkotte.pdf)).

use super::{
    BoundJoinEstimates, Estimate, JoinOrderSearch, JoinPlan, JoinStep, estimate,
    has_common_variables,
};
use crate::algebra::QueryExpression;
use crate::statistics::Statistics;
use crate::type_inference::VariableTypes;
use oxrdf::Variable;
use spargebra::term::{NamedNodePattern, TermPattern};
use std::cell::OnceCell;
use std::collections::HashMap;

pub(super) const MAX_DP_OPERANDS: usize = 10;

// Each bit is an operand's position in the component. Each key is the set
// of operands guaranteed to bind one shared variable.
fn neighbors(keys: &[usize], subset: usize) -> usize {
    keys.iter()
        .filter(|&&key| key & subset != 0)
        .fold(0, |all, key| all | key)
        & !subset
}

// Grow a connected set by a nonempty subset of its frontier. Exclude the
// whole frontier thereafter so every set is reached by exactly one path.
fn grow(
    keys: &[usize],
    subset: usize,
    excluded: usize,
    visit: &mut impl FnMut(usize, usize) -> Option<()>,
) -> Option<()> {
    let adjacent = neighbors(keys, subset);
    visit(subset, adjacent)?;
    let frontier = adjacent & !excluded;
    let mut addition = 0_usize;
    while addition != frontier {
        // Increasing submask order visits proper subsets before supersets.
        addition = addition.wrapping_sub(frontier) & frontier;
        grow(keys, subset | addition, excluded | frontier, visit)?;
    }
    Some(())
}

fn enumerate_pairs(
    keys: &[usize],
    size: usize,
    mut visit: impl FnMut(usize, usize) -> Option<()>,
) -> Option<()> {
    // The smallest vertex in the union belongs to the first set. Descending
    // roots ensure that the second set has already been fully costed.
    for i in (0..size).rev() {
        let root = 1 << i;
        let earlier = root - 1;
        grow(keys, root, earlier, &mut |left, adjacent| {
            let mut excluded = earlier | left;
            let mut seeds = adjacent & !excluded;
            while seeds != 0 {
                let seed = seeds.isolate_lowest_one();
                // A complement can touch the left side at several vertices.
                // Only its first adjacent vertex may start it.
                grow(keys, seed, excluded, &mut |right, _| visit(left, right))?;
                excluded |= seed;
                seeds ^= seed;
            }
            Some(())
        })?;
    }
    Some(())
}

fn distinct_count(
    operand: &QueryExpression,
    variable: &Variable,
    statistics: &(impl Statistics + ?Sized),
) -> Option<u64> {
    let QueryExpression::QuadPattern {
        subject,
        predicate,
        object,
        graph_name,
    } = operand
    else {
        return None;
    };
    let (property, graph) = super::quad_statistics_scope(predicate, graph_name.as_ref());
    if matches!(subject, TermPattern::Variable(v) if v == variable) {
        statistics
            .distinct_subject_count(property, graph.as_ref())
            .value()
    } else if matches!(object, TermPattern::Variable(v) if v == variable) {
        statistics
            .distinct_object_count(property, graph.as_ref())
            .value()
    } else if matches!(predicate, NamedNodePattern::Variable(v) if v == variable) {
        statistics.distinct_predicate_count(graph.as_ref()).value()
    } else if matches!(graph_name, Some(NamedNodePattern::Variable(v)) if v == variable) {
        statistics.named_graph_count().value()
    } else {
        None
    }
}

// Distinct values of one shared variable, indexed by operand subset.
struct DistinctCounts(Vec<Option<u64>>);

impl DistinctCounts {
    fn join_rows(&self, left: usize, right: usize, left_rows: u64, right_rows: u64) -> Option<u64> {
        let divisor = self.0[left]?.max(self.0[right]?).max(1);
        let rows = (u128::from(left_rows) * u128::from(right_rows)).div_ceil(u128::from(divisor));
        Some(rows.try_into().unwrap_or(u64::MAX))
    }

    fn propagate(&mut self, left: usize, right: usize, rows: u64) {
        self.0[left | right] = self.0[left]
            .into_iter()
            .chain(self.0[right])
            .min()
            .map(|n| n.min(rows));
    }
}

#[derive(Clone, Copy)]
struct SubsetPlan {
    estimate: Estimate,
    // Preserve written order on cost ties, independently of enumeration order.
    order: [u8; MAX_DP_OPERANDS],
    right: usize,
    use_for_loop: bool,
}

impl SubsetPlan {
    // Keep only the split and algorithm until the winning tree is known.
    fn record(
        best: &mut [Option<Self>],
        distinct: &mut [DistinctCounts],
        left: usize,
        right: usize,
        mut estimate: Estimate,
        use_for_loop: bool,
        logical_rows: Option<u64>,
    ) {
        if let Some(rows) = logical_rows {
            estimate.rows = rows;
        }
        let subset = left | right;
        // Lookup costs already include their matches. Build and probe only
        // count inputs, so charge for the intermediate rows a hash join
        // produces. The final result is common to all join orders.
        if !use_for_loop && subset != best.len() - 1 {
            estimate.cost = estimate.cost.saturating_add(estimate.rows);
        }
        let old = best[subset];
        if old.is_some_and(|plan| plan.estimate.cost < estimate.cost) {
            return;
        }
        let mut order = best[left].unwrap().order;
        let len = left.count_ones() as usize;
        let right_len = right.count_ones() as usize;
        order[len..len + right_len].copy_from_slice(&best[right].unwrap().order[..right_len]);
        // For the same cost and leaf order prefer extending the left plan.
        if old.is_none_or(|plan| {
            (estimate.cost, order, right.count_ones())
                < (plan.estimate.cost, plan.order, plan.right.count_ones())
        }) {
            for counts in distinct {
                counts.propagate(left, right, estimate.rows);
            }
            best[subset] = Some(Self {
                estimate,
                order,
                right,
                use_for_loop,
            });
        }
    }

    fn materialize(subset: usize, best: &[Option<Self>], component: &[usize]) -> JoinPlan {
        if subset.is_power_of_two() {
            return JoinPlan::new(component[subset.trailing_zeros() as usize]);
        }
        let plan = best[subset].unwrap();
        let mut left = Self::materialize(subset ^ plan.right, best, component);
        if plan.right.is_power_of_two() {
            left.add_operand(
                component[plan.right.trailing_zeros() as usize],
                plan.use_for_loop,
            );
        } else {
            left.steps.push(JoinStep::Hash(Self::materialize(
                plan.right, best, component,
            )));
        }
        left
    }
}

enum SubsetLookup<'a> {
    Quad {
        keys: Vec<usize>,
        estimates: Vec<Option<Estimate>>,
    },
    Other(BoundJoinEstimates<'a>),
}

impl<'p> SubsetLookup<'p> {
    fn new(operand: &'p QueryExpression, keys: &[usize], bit: usize) -> Self {
        // For a quad, only the set of bound keys matters. Nested triple
        // terms can have more than four keys, so bound the cache size.
        if matches!(operand, QueryExpression::QuadPattern { .. }) {
            let keys = keys
                .iter()
                .copied()
                .filter(|key| key & bit != 0)
                .collect::<Vec<_>>();
            if keys.len() <= 4 {
                return Self::Quad {
                    estimates: vec![None; 1 << keys.len()],
                    keys,
                };
            }
        }
        Self::Other(BoundJoinEstimates::new(operand))
    }

    fn estimate<'a>(
        &mut self,
        search: &JoinOrderSearch<'_, '_, impl Statistics + ?Sized>,
        id: usize,
        left: usize,
        left_types: impl FnOnce() -> &'a VariableTypes,
    ) -> Option<Estimate> {
        match self {
            Self::Quad { keys, estimates } => {
                let mut mask = 0;
                for (i, key) in keys.iter().enumerate() {
                    if key & left != 0 {
                        mask |= 1 << i;
                    }
                }
                Some(*estimates[mask].get_or_insert_with(|| {
                    estimate(
                        &search.operands[id],
                        left_types(),
                        search.reorderer.statistics,
                    )
                }))
            }
            Self::Other(cache) => search.bound_estimate(id, left_types(), cache),
        }
    }
}

// Quad scans and lookups estimate at least one row. A plan of n quads
// therefore costs at least 1 + 2(n - 1), with one seek and one row per
// lookup. If written order reaches that bound it also wins all ties.
fn single_row_lookups(
    search: &JoinOrderSearch<'_, '_, impl Statistics + ?Sized>,
    component: &[usize],
) -> Option<JoinPlan> {
    let (&first, rest) = component.split_first()?;
    if search.estimates[first].rows != 1
        || !component
            .iter()
            .all(|&id| matches!(search.operands[id], QueryExpression::QuadPattern { .. }))
    {
        return None;
    }
    let mut types = search.types[first].clone();
    for &id in rest {
        if !has_common_variables(&types, &search.types[id], search.input_types) {
            return None;
        }
        let bound = estimate(&search.operands[id], &types, search.reorderer.statistics);
        if !bound.is_data_based || bound.rows != 1 {
            return None;
        }
        types.intersect_with(search.types[id].clone());
    }
    Some(JoinPlan {
        first,
        steps: rest.iter().copied().map(JoinStep::ForLoop).collect(),
    })
}

pub(super) fn search(
    search: &JoinOrderSearch<'_, '_, impl Statistics + ?Sized>,
    component: &[usize],
) -> Option<JoinPlan> {
    if cfg!(feature = "sep-0006")
        && let Some(plan) = single_row_lookups(search, component)
    {
        return Some(plan);
    }
    let mut providers = HashMap::new();
    for (i, &id) in component.iter().enumerate() {
        for (v, t) in search.types[id].iter() {
            if !t.undef && search.input_types.get(v).undef {
                *providers.entry(v).or_insert(0_usize) |= 1 << i;
            }
        }
    }
    let mut best = vec![None; 1 << component.len()];
    let mut keys = Vec::new();
    let mut distinct = Vec::new();
    for (variable, mask) in providers {
        if mask.is_power_of_two() {
            continue;
        }
        keys.push(mask);
        let mut counts = vec![None; best.len()];
        for (i, &id) in component.iter().enumerate() {
            if mask & (1 << i) != 0 {
                counts[1 << i] =
                    distinct_count(&search.operands[id], variable, search.reorderer.statistics)
                        .map(|n| n.min(search.estimates[id].rows));
            }
        }
        distinct.push(DistinctCounts(counts));
    }
    let mut lookups = Vec::with_capacity(component.len());
    for (i, &id) in component.iter().enumerate() {
        let mut order = [0; MAX_DP_OPERANDS];
        order[0] = u8::try_from(i).unwrap();
        best[1 << i] = Some(SubsetPlan {
            estimate: search.estimates[id],
            order,
            right: 0,
            use_for_loop: false,
        });
        lookups.push(SubsetLookup::new(&search.operands[id], &keys, 1 << i));
    }

    // Reconstruct the type map only on a cache miss or for a complex operand.
    let types = vec![OnceCell::new(); best.len()];
    let mut lookup = |left: usize, outer: SubsetPlan, right: usize| {
        let i = right.trailing_zeros() as usize;
        lookups[i].estimate(search, component[i], left, || {
            let first = &search.types[component[usize::from(outer.order[0])]];
            if left.is_power_of_two() {
                return first;
            }
            types[left].get_or_init(|| {
                let mut types = first.clone();
                for &i in &outer.order[1..left.count_ones() as usize] {
                    types.intersect_with(search.types[component[usize::from(i)]].clone());
                }
                types
            })
        })
    };
    enumerate_pairs(&keys, component.len(), |a, b| {
        let first = best[a]?;
        let second = best[b]?;
        if !first.estimate.is_data_based || !second.estimate.is_data_based {
            return None;
        }
        let bushy = !a.is_power_of_two() && !b.is_power_of_two();
        if bushy {
            // Build and probe give a lower bound before counting output rows.
            let cost = first
                .estimate
                .cost
                .saturating_add(second.estimate.hash_cost(first.estimate.rows));
            if best[a | b].is_some_and(|old| old.estimate.cost < cost) {
                return Some(());
            }
        }
        // Each variable contributes one key even if several operands
        // on either side bind it.
        let mut shared = keys
            .iter()
            .enumerate()
            .filter(|&(_, key)| key & a != 0 && key & b != 0);
        let (key, _) = shared.next()?;
        let key_count = 1 + shared.count();
        let logical_rows = if key_count == 1 {
            distinct[key].join_rows(a, b, first.estimate.rows, second.estimate.rows)
        } else {
            None
        };
        if bushy {
            let (left, right) = if first.order < second.order {
                (a, b)
            } else {
                (b, a)
            };
            let estimate = first.estimate.hash_join(second.estimate, key_count);
            SubsetPlan::record(
                &mut best,
                &mut distinct,
                left,
                right,
                estimate,
                false,
                logical_rows,
            );
            return Some(());
        }
        // A single operand can also be an indexed lookup. Try both
        // directions when both inputs are singletons.
        for (left, right, outer, inner) in [(a, b, first, second), (b, a, second, first)] {
            if right.is_power_of_two() {
                let left_is_values = left.is_power_of_two()
                    && matches!(
                        search.operands[component[left.trailing_zeros() as usize]],
                        QueryExpression::Values { .. }
                    );
                let bound = if cfg!(feature = "sep-0006") {
                    lookup(left, outer, right)
                } else {
                    None
                };
                let (estimate, use_for_loop) =
                    outer
                        .estimate
                        .join(inner.estimate, key_count, bound, left_is_values)?;
                SubsetPlan::record(
                    &mut best,
                    &mut distinct,
                    left,
                    right,
                    estimate,
                    use_for_loop,
                    logical_rows,
                );
            }
        }
        Some(())
    })?;
    Some(SubsetPlan::materialize(best.len() - 1, &best, component))
}

#[cfg(test)]
mod tests {
    use super::{DistinctCounts, enumerate_pairs};
    use std::collections::BTreeSet;

    #[test]
    fn intermediate_distinct_counts() {
        let mut x = DistinctCounts(vec![None, Some(8), Some(2), None, Some(1)]);
        let mut y = DistinctCounts(vec![None, Some(10), None, None, Some(3)]);
        assert_eq!(y.join_rows(1, 2, 10, 4), None);
        let rows = x.join_rows(1, 2, 10, 4).unwrap();
        assert_eq!(rows, 5);
        x.propagate(1, 2, rows);
        y.propagate(1, 2, rows);
        assert_eq!(x.join_rows(3, 4, rows, 3), Some(8));
        assert_eq!(y.join_rows(3, 4, rows, 3), Some(3));
    }

    #[test]
    fn distinct_join_rows_avoid_overflow() {
        let counts = DistinctCounts(vec![None, Some(u64::MAX), Some(1)]);
        assert_eq!(counts.join_rows(1, 2, u64::MAX, 2), Some(2));
        assert_eq!(counts.join_rows(2, 1, 2, u64::MAX), Some(2));
    }

    #[test]
    fn connected_pairs_are_unique_and_bottom_up() {
        // Compare with all disjoint splits on every graph of five vertices,
        // including cycles, cliques and graphs with multiple components.
        let edges = (0..5)
            .flat_map(|i| (0..i).map(move |j| (1 << i) | (1 << j)))
            .collect::<Vec<usize>>();
        for graph in 0..1_usize << edges.len() {
            let keys = edges
                .iter()
                .enumerate()
                .filter_map(|(i, &edge)| (graph & (1 << i) != 0).then_some(edge))
                .collect::<Vec<_>>();
            let mut connected = [false; 32];
            let mut pending = BTreeSet::new();
            for left in 1_usize..32 {
                if left.is_power_of_two() {
                    connected[left] = true;
                }
                for right in 1..left {
                    if connected[left]
                        && connected[right]
                        && left & right == 0
                        && keys.iter().any(|key| key & left != 0 && key & right != 0)
                    {
                        connected[left | right] = true;
                        pending.insert((left, right));
                    }
                }
            }
            enumerate_pairs(&keys, 5, |a, b| {
                assert!(!pending.iter().any(|&(x, y)| (x | y) == a || (x | y) == b));
                assert!(pending.remove(&(a.max(b), a.min(b))));
                Some(())
            })
            .unwrap();
            assert!(pending.is_empty());
        }
    }
}
