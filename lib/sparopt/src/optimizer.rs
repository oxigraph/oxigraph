use crate::algebra::{
    AggregateExpression, Expression, JoinAlgorithm, LeftJoinAlgorithm, MinusAlgorithm,
    QueryExpression,
};
use crate::statistics::{NoStatistics, Statistics};
use crate::type_inference::{
    VariableType, VariableTypes, infer_expression_type, infer_query_expression_types,
};
use oxrdf::vocab::rdf;
use oxrdf::{GraphName, NamedNode, Term, Variable};
use spargebra::algebra::PropertyPathExpression;
use spargebra::term::{NamedNodePattern, TermPattern};
use spargebra::vocab::sparql;
use std::borrow::Cow;
use std::cmp::min;
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod dpccp;

pub struct Optimizer;

impl Optimizer {
    pub fn optimize_query_expression(query_expression: QueryExpression) -> QueryExpression {
        Self::optimize(query_expression, &NoStatistics)
    }

    /// Optimizes the query expression, using the statistics of the queried dataset to estimate cardinalities.
    pub fn optimize_query_expression_with(
        query_expression: QueryExpression,
        statistics: &(impl Statistics + ?Sized),
    ) -> QueryExpression {
        Self::optimize(query_expression, statistics)
    }

    fn optimize(
        query_expression: QueryExpression,
        statistics: &(impl Statistics + ?Sized),
    ) -> QueryExpression {
        let input_types = VariableTypes::default();
        let query_expression = Self::normalize_pattern(query_expression, &input_types);
        let query_expression = Self::push_graph(query_expression, None, &input_types);
        let planner = JoinReorderer {
            statistics,
            use_cost_model: true,
        };
        let query_expression = planner.reorder_joins(query_expression, &input_types, true);
        let mut query_expression = Self::push_filters(query_expression, Vec::new(), &input_types);
        planner.rewrite_filtered_joins(&mut query_expression, &VariableTypes::default);
        query_expression
    }

    /// Normalize the pattern, discarding any join ordering information
    fn normalize_pattern(
        query_expression: QueryExpression,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        match query_expression {
            QueryExpression::QuadPattern {
                subject,
                predicate,
                object,
                graph_name,
            } => QueryExpression::QuadPattern {
                subject,
                predicate,
                object,
                graph_name,
            },
            QueryExpression::Path {
                subject,
                path,
                object,
            } => QueryExpression::Path {
                subject,
                path,
                object,
            },
            QueryExpression::Graph { graph_name, inner } => {
                QueryExpression::graph(Self::normalize_pattern(*inner, input_types), graph_name)
            }
            QueryExpression::Join {
                left,
                right,
                algorithm,
            } => Self::join_with_lifted_optionals(
                Self::normalize_pattern(*left, input_types),
                Self::normalize_pattern(*right, input_types),
                algorithm,
                input_types,
            ),
            QueryExpression::LeftJoin {
                left,
                right,
                expression,
                algorithm,
            } => {
                let left = Self::normalize_pattern(*left, input_types);
                let right = Self::normalize_pattern(*right, input_types);
                let mut inner_types = infer_query_expression_types(&left, input_types.clone());
                inner_types
                    .intersect_with(infer_query_expression_types(&right, input_types.clone()));
                QueryExpression::left_join(
                    left,
                    right,
                    Self::normalize_expression(expression, &inner_types),
                    algorithm,
                )
            }
            #[cfg(feature = "sep-0006")]
            QueryExpression::Lateral { left, right } => {
                let left = Self::normalize_pattern(*left, input_types);
                let left_types = infer_query_expression_types(&left, input_types.clone());
                let right = Self::normalize_pattern(*right, &left_types);
                QueryExpression::lateral(left, right)
            }
            QueryExpression::Filter { inner, expression } => {
                let inner = Self::normalize_pattern(*inner, input_types);
                let inner_types = infer_query_expression_types(&inner, input_types.clone());
                let expression = Self::normalize_expression(expression, &inner_types);
                if infer_expression_type(&expression, &inner_types) == VariableType::UNDEF {
                    QueryExpression::empty()
                } else {
                    Self::rewrite_term_filters(inner, expression, &inner_types, input_types)
                }
            }
            QueryExpression::Union { inner } => QueryExpression::union_all(
                inner
                    .into_iter()
                    .map(|e| Self::normalize_pattern(e, input_types)),
            ),
            QueryExpression::Extend {
                inner,
                variable,
                expression,
            } => {
                let inner = Self::normalize_pattern(*inner, input_types);
                let inner_types = infer_query_expression_types(&inner, input_types.clone());
                let expression = Self::normalize_expression(expression, &inner_types);
                let expression_type = infer_expression_type(&expression, &inner_types);
                if expression_type == VariableType::UNDEF {
                    // TODO: valid?
                    inner
                } else {
                    QueryExpression::extend(inner, variable, expression)
                }
            }
            QueryExpression::Minus {
                left,
                right,
                algorithm,
            } => QueryExpression::minus(
                Self::normalize_pattern(*left, input_types),
                Self::normalize_pattern(*right, input_types),
                algorithm,
            ),
            QueryExpression::Values {
                variables,
                bindings,
            } => QueryExpression::values(variables, bindings),
            QueryExpression::OrderBy { inner, expression } => {
                QueryExpression::order_by(Self::normalize_pattern(*inner, input_types), expression)
            }
            QueryExpression::Project { inner, variables } => {
                QueryExpression::project(Self::normalize_pattern(*inner, input_types), variables)
            }
            QueryExpression::Distinct { inner } => {
                QueryExpression::distinct(Self::normalize_pattern(*inner, input_types))
            }
            QueryExpression::Reduced { inner } => {
                QueryExpression::reduced(Self::normalize_pattern(*inner, input_types))
            }
            QueryExpression::Slice {
                inner,
                offset,
                limit,
            } => {
                QueryExpression::slice(Self::normalize_pattern(*inner, input_types), offset, limit)
            }
            QueryExpression::Group {
                inner,
                variables,
                aggregates,
            } => {
                // TODO: min, max and sample don't care about DISTINCT
                QueryExpression::group(
                    Self::normalize_pattern(*inner, input_types),
                    variables,
                    aggregates,
                )
            }
            QueryExpression::Service { .. } => {
                // We leave this problem to the remote SPARQL endpoint
                query_expression
            }
        }
    }

    /// Join(LeftJoin(A, B, f), C) = LeftJoin(Join(A, C), B, f) if joining C
    /// cannot change which solutions of B match A or satisfy f.
    fn join_with_lifted_optionals(
        left: QueryExpression,
        right: QueryExpression,
        algorithm: JoinAlgorithm,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        let mut lifted = Vec::new();
        let mut lift = |mut operand: QueryExpression, other: &QueryExpression| {
            if !matches!(operand, QueryExpression::LeftJoin { .. }) {
                return operand;
            }
            let other_types = infer_query_expression_types(other, input_types.clone());
            while let QueryExpression::LeftJoin {
                left,
                right,
                expression,
                algorithm,
            } = operand
            {
                let left_types = infer_query_expression_types(&left, input_types.clone());
                if !has_common_variables(&left_types, &other_types, input_types)
                    || !can_lift_optional_pattern(&right, &left_types, &other_types)
                    || !can_lift_expression(&expression, &left_types, &other_types)
                {
                    return QueryExpression::LeftJoin {
                        left,
                        right,
                        expression,
                        algorithm,
                    };
                }
                lifted.push((right, expression, algorithm));
                operand = *left;
            }
            operand
        };
        // Lift the outermost OPTIONAL clauses first so we can restore them in order.
        let right = lift(right, &left);
        let left = lift(left, &right);
        let mut result = QueryExpression::join(left, right, algorithm);
        for (right, expression, algorithm) in lifted.into_iter().rev() {
            result = QueryExpression::left_join(result, *right, expression, algorithm);
        }
        result
    }

    /// Turn term identity into join keys before looking for connected joins.
    fn rewrite_term_filters(
        mut inner: QueryExpression,
        mut expression: Expression,
        inner_types: &VariableTypes,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        fn same_term_variables(filter: &Expression) -> Option<(&Variable, &Variable)> {
            let Expression::FunctionCall(name, args) = filter else {
                return None;
            };
            let [Expression::Variable(a), Expression::Variable(b)] = args.as_slice() else {
                return None;
            };
            (*name == sparql::SAME_TERM).then_some((a, b))
        }

        let filters = if let Expression::And(filters) = &expression {
            filters.as_slice()
        } else {
            std::slice::from_ref(&expression)
        };
        let has_disjunction = filters.iter().any(|f| matches!(f, Expression::Or(_)));
        let merge_variables = filters.iter().any(|f| same_term_variables(f).is_some());
        if !merge_variables && !has_disjunction {
            return QueryExpression::filter(inner, expression);
        }

        let mut aliases = BTreeMap::new();
        let merge = |filter: &Expression| {
            let Some((a, b)) = same_term_variables(filter) else {
                return false;
            };
            if inner_types.get(a).undef
                || inner_types.get(b).undef
                || input_types.get(a) != VariableType::UNDEF
                || input_types.get(b) != VariableType::UNDEF
            {
                return false;
            }
            // Keep one representative for each chain of equal variables.
            let a = aliases.get(a).unwrap_or(a);
            let b = aliases.get(b).unwrap_or(b);
            if a != b {
                let (keep, replace) = if a < b {
                    (a.clone(), b.clone())
                } else {
                    (b.clone(), a.clone())
                };
                for target in aliases.values_mut() {
                    if *target == replace {
                        target.clone_from(&keep);
                    }
                }
                aliases.insert(replace, keep);
            }
            true
        };
        let mut variables = Vec::new();
        let mut projected = Vec::new();
        if merge_variables && collect_bgp_variables(&mut inner, &mut variables) {
            remove_conjuncts(&mut expression, merge);
            if !aliases.is_empty() {
                for variable in variables {
                    projected.push(variable.clone());
                    if let Some(target) = aliases.get(variable) {
                        variable.clone_from(target);
                    }
                }
            }
        }
        if has_disjunction {
            let mut values = Vec::new();
            remove_conjuncts(&mut expression, |filter| {
                let Some((variable, iris)) = iri_disjunction(filter) else {
                    return false;
                };
                let variable = aliases.get(variable).unwrap_or(variable);
                // A join would bind an unbound variable instead of rejecting the row.
                if inner_types.get(variable).undef
                    || input_types.get(variable) != VariableType::UNDEF
                    || !has_iri_lookup(&inner, variable)
                {
                    return false;
                }
                values.push(QueryExpression::values(
                    vec![variable.clone()],
                    iris.into_iter().map(|iri| vec![Some(iri.into())]).collect(),
                ));
                true
            });
            for table in values {
                inner = Self::join_with_lifted_optionals(
                    inner,
                    table,
                    JoinAlgorithm::default(),
                    input_types,
                );
            }
        }
        // Restore both names for projections, other filters and enclosing patterns.
        for (variable, target) in aliases {
            inner = QueryExpression::extend(inner, variable, Expression::Variable(target));
        }
        // Check the restored aliases against incoming bindings.
        if !projected.is_empty() {
            projected.sort_unstable();
            projected.dedup();
            inner = QueryExpression::project(inner, projected);
        }
        QueryExpression::filter(inner, expression)
    }

    fn normalize_expression(expression: Expression, types: &VariableTypes) -> Expression {
        match expression {
            Expression::NamedNode(node) => node.into(),
            Expression::Literal(literal) => literal.into(),
            Expression::Variable(variable) => variable.into(),
            Expression::Or(inner) => Expression::or_all(
                inner
                    .into_iter()
                    .map(|e| Self::normalize_expression(e, types)),
            ),
            Expression::And(inner) => Expression::and_all(
                inner
                    .into_iter()
                    .map(|e| Self::normalize_expression(e, types)),
            ),
            Expression::FunctionCall(name, args) if name == sparql::EQUALS && args.len() == 2 => {
                let [left, right] = args.try_into().unwrap(); // TODO: collapse in if after bumping MSRV (and same below)
                let left = Self::normalize_expression(left, types);
                let left_types = infer_expression_type(&left, types);
                let right = Self::normalize_expression(right, types);
                let right_types = infer_expression_type(&right, types);
                #[cfg_attr(not(feature = "sparql-12"), expect(unused_mut))]
                let mut must_use_equal =
                    left_types.may_be_literal() && right_types.may_be_literal();
                #[cfg(feature = "sparql-12")]
                {
                    must_use_equal = must_use_equal || left_types.triple && right_types.triple;
                }
                if must_use_equal {
                    Expression::equal(left, right)
                } else {
                    Expression::same_term(left, right)
                }
            }
            Expression::FunctionCall(name, args)
                if name == sparql::NOT_EQUALS && args.len() == 2 =>
            {
                let [left, right] = args.try_into().unwrap();
                let left = Self::normalize_expression(left, types);
                let left_types = infer_expression_type(&left, types);
                let right = Self::normalize_expression(right, types);
                let right_types = infer_expression_type(&right, types);
                #[cfg_attr(not(feature = "sparql-12"), expect(unused_mut))]
                let mut must_use_equal =
                    left_types.may_be_literal() && right_types.may_be_literal();
                #[cfg(feature = "sparql-12")]
                {
                    must_use_equal = must_use_equal || left_types.triple && right_types.triple;
                }
                if must_use_equal {
                    Expression::not_equal(left, right)
                } else {
                    !Expression::same_term(left, right)
                }
            }
            Expression::FunctionCall(name, args)
                if name == sparql::LOGICAL_NOT && args.len() == 1 =>
            {
                let [arg] = args.try_into().unwrap();
                !Self::normalize_expression(arg, types)
            }
            Expression::FunctionCall(name, args)
                if name == sparql::SAME_TERM && args.len() == 2 =>
            {
                let [left, right] = args.try_into().unwrap();
                Expression::same_term(
                    Self::normalize_expression(left, types),
                    Self::normalize_expression(right, types),
                )
            }
            Expression::Exists(inner) => {
                Self::optimize_exists(Self::normalize_pattern(*inner, types), types)
            }
            Expression::Bound(variable) => {
                let t = types.get(&variable);
                if !t.undef {
                    true.into()
                } else if t == VariableType::UNDEF {
                    false.into()
                } else {
                    Expression::Bound(variable)
                }
            }
            Expression::If(cond, then, els) => Expression::if_cond(
                Self::normalize_expression(*cond, types),
                Self::normalize_expression(*then, types),
                Self::normalize_expression(*els, types),
            ),
            Expression::Coalesce(inners) => Expression::coalesce(
                inners
                    .into_iter()
                    .map(|e| Self::normalize_expression(e, types))
                    .collect(),
            ),
            Expression::FunctionCall(name, args) => Expression::call(
                name,
                args.into_iter()
                    .map(|e| Self::normalize_expression(e, types))
                    .collect(),
            ),
        }
    }

    fn optimize_exists(expression: QueryExpression, input_types: &VariableTypes) -> Expression {
        // We rewrite `EXISTS { A UNION B } into `EXISTS { A } || EXISTS { B }`
        if let QueryExpression::Union { inner } = expression {
            Expression::or_all(
                inner
                    .into_iter()
                    .map(|e| Self::optimize_exists(e, input_types)),
            )
        } else if let QueryExpression::Join {
            left,
            right,
            algorithm,
        } = expression
        {
            // Check if the join is actually joining anything or is just a cartesian product
            // If it's a cartesian product we can rewrite it as the && of two EXISTS
            let mut has_shared_variable_not_set_by_parent = false;
            left.lookup_used_variables(&mut |left_variable| {
                right.lookup_used_variables(&mut |right_variable| {
                    if left_variable == right_variable && input_types.get(left_variable).undef {
                        has_shared_variable_not_set_by_parent = true;
                    }
                });
            });
            if !has_shared_variable_not_set_by_parent {
                return Expression::and_all([
                    Self::optimize_exists(*left, input_types),
                    Self::optimize_exists(*right, input_types),
                ]);
            }
            Expression::exists(QueryExpression::Join {
                left,
                right,
                algorithm,
            })
        } else {
            Expression::exists(expression)
        }
    }

    fn push_filters(
        query_expression: QueryExpression,
        mut filters: Vec<Expression>,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        match query_expression {
            QueryExpression::QuadPattern { .. }
            | QueryExpression::Path { .. }
            | QueryExpression::Values { .. } => {
                QueryExpression::filter(query_expression, Expression::and_all(filters))
            }
            QueryExpression::Join {
                left,
                right,
                algorithm,
            } => {
                let left_types = infer_query_expression_types(&left, input_types.clone());
                let right_types = infer_query_expression_types(&right, input_types.clone());
                let mut left_filters = Vec::new();
                let mut right_filters = Vec::new();
                let mut final_filters = Vec::new();
                for filter in filters {
                    let push_left = can_push_filter(&filter, &left, &left_types, &right);
                    let push_right = can_push_filter(&filter, &right, &right_types, &left);
                    if push_left {
                        if push_right {
                            left_filters.push(filter.clone());
                            right_filters.push(filter);
                        } else {
                            left_filters.push(filter);
                        }
                    } else if push_right {
                        right_filters.push(filter);
                    } else {
                        final_filters.push(filter);
                    }
                }
                QueryExpression::filter(
                    QueryExpression::join(
                        Self::push_filters(*left, left_filters, input_types),
                        Self::push_filters(*right, right_filters, input_types),
                        algorithm,
                    ),
                    Expression::and_all(final_filters),
                )
            }
            #[cfg(feature = "sep-0006")]
            QueryExpression::Lateral { left, right } => {
                let left_types = infer_query_expression_types(&left, input_types.clone());
                let mut left_filters = Vec::new();
                let mut right_filters = Vec::new();
                for filter in filters {
                    let push_left = can_push_filter(&filter, &left, &left_types, &right);
                    if push_left {
                        left_filters.push(filter);
                    } else {
                        right_filters.push(filter);
                    }
                }
                let left = Self::push_filters(*left, left_filters, input_types);
                let right = Self::push_filters(*right, right_filters, &left_types);
                if let QueryExpression::Filter {
                    inner: inner_right,
                    expression,
                } = right
                {
                    // We prefer to have filter out of the lateral rather than inside the right part
                    QueryExpression::filter(
                        QueryExpression::lateral(left, *inner_right),
                        expression,
                    )
                } else {
                    QueryExpression::lateral(left, right)
                }
            }
            QueryExpression::LeftJoin {
                left,
                right,
                expression,
                algorithm,
            } => {
                let left_types = infer_query_expression_types(&left, input_types.clone());
                let right_types = infer_query_expression_types(&right, input_types.clone());
                let mut left_filters = Vec::new();
                let mut right_filters = Vec::new();
                let mut final_filters = Vec::new();
                for filter in filters {
                    let push_left = can_push_filter(&filter, &left, &left_types, &right);
                    if push_left {
                        left_filters.push(filter);
                    } else {
                        final_filters.push(filter);
                    }
                }
                let expression = if expression.effective_boolean_value().is_none()
                    && (are_all_expression_variables_bound(&expression, &right_types)
                        || are_no_expression_variables_bound(&expression, &left_types))
                {
                    right_filters.push(expression);
                    true.into()
                } else {
                    expression
                };
                QueryExpression::filter(
                    QueryExpression::left_join(
                        Self::push_filters(*left, left_filters, input_types),
                        Self::push_filters(*right, right_filters, input_types),
                        expression,
                        algorithm,
                    ),
                    Expression::and_all(final_filters),
                )
            }
            QueryExpression::Minus {
                left,
                right,
                algorithm,
            } => QueryExpression::minus(
                Self::push_filters(*left, filters, input_types),
                Self::push_filters(*right, Vec::new(), input_types),
                algorithm,
            ),
            QueryExpression::Graph { inner, graph_name } => {
                let mut filter_to_push = Vec::with_capacity(filters.len());
                let mut filters_to_write = Vec::with_capacity(filters.len());
                for filter in filters {
                    if !does_contain_exists(&filter)
                        && if let NamedNodePattern::Variable(v) = &graph_name {
                            !filter.used_variables().contains(v)
                        } else {
                            true
                        }
                    {
                        // The graph variable and EXISTS are not used, we can push the EXPRESSION further
                        filter_to_push.push(filter);
                    } else {
                        filters_to_write.push(filter);
                    }
                }
                let mut pattern = QueryExpression::graph(
                    Self::push_filters(*inner, filter_to_push, input_types),
                    graph_name,
                );
                if !filters_to_write.is_empty() {
                    pattern =
                        QueryExpression::filter(pattern, Expression::and_all(filters_to_write));
                }
                pattern
            }
            QueryExpression::Extend {
                mut inner,
                expression,
                variable,
            } => {
                let (final_filters, inner_filters): (Vec<_>, Vec<_>) = filters
                    .into_iter()
                    .partition(|filter| filter.used_variables().contains(&variable));
                if !final_filters.is_empty()
                    && let Some(target) = bind_input(
                        &mut inner,
                        &variable,
                        &expression,
                        &final_filters,
                        input_types,
                    )
                {
                    // Keep the filter with the BIND, even if evaluating the BIND can fail.
                    let pattern = std::mem::replace(target, QueryExpression::empty());
                    *target = QueryExpression::filter(
                        QueryExpression::extend(pattern, variable, expression),
                        Expression::and_all(final_filters),
                    );
                    return Self::push_filters(*inner, inner_filters, input_types);
                }
                QueryExpression::filter(
                    QueryExpression::extend(
                        Self::push_filters(*inner, inner_filters, input_types),
                        variable,
                        expression,
                    ),
                    Expression::and_all(final_filters),
                )
            }
            QueryExpression::Filter { inner, expression } => {
                if let Expression::And(expressions) = expression {
                    filters.extend(expressions)
                } else {
                    filters.push(expression)
                }
                Self::push_filters(*inner, filters, input_types)
            }
            QueryExpression::Union { inner } => QueryExpression::union_all(
                inner
                    .into_iter()
                    .map(|c| Self::push_filters(c, filters.clone(), input_types)),
            ),
            QueryExpression::Slice {
                inner,
                offset,
                limit,
            } => QueryExpression::filter(
                QueryExpression::slice(
                    Self::push_filters(*inner, Vec::new(), input_types),
                    offset,
                    limit,
                ),
                Expression::and_all(filters),
            ),
            QueryExpression::Distinct { inner } => {
                QueryExpression::distinct(Self::push_filters(*inner, filters, input_types))
            }
            QueryExpression::Reduced { inner } => {
                QueryExpression::reduced(Self::push_filters(*inner, filters, input_types))
            }
            QueryExpression::Project { inner, variables } => {
                let mut inner_filters = Vec::new();
                let mut final_filters = Vec::new();
                for filter in filters {
                    if filter
                        .used_variables()
                        .into_iter()
                        .all(|variable| variables.contains(variable))
                    {
                        inner_filters.push(filter);
                    } else {
                        // Variables not projected by a subquery are not in scope outside of it.
                        // Pushing such a filter would make the subquery's hidden bindings visible
                        // to the filter, in particular for correlated EXISTS expressions.
                        final_filters.push(filter);
                    }
                }
                let inner = Self::push_filters(
                    *inner,
                    inner_filters,
                    &input_types.restricted_to(&variables),
                );
                let inner = match inner {
                    // The outer projection supplies and checks every binding the inner one sees.
                    QueryExpression::Project {
                        inner: projected_inner,
                        variables: inner_variables,
                    } if variables.iter().all(|v| inner_variables.contains(v)) => *projected_inner,
                    _ => inner,
                };
                QueryExpression::filter(
                    QueryExpression::project(inner, variables),
                    Expression::and_all(final_filters),
                )
            }
            QueryExpression::OrderBy { inner, expression } => QueryExpression::order_by(
                Self::push_filters(*inner, filters, input_types),
                expression,
            ),
            QueryExpression::Service { .. } => {
                // TODO: we can be smart and push some filters
                // But we need to check the behavior of SILENT that can transform no results into a singleton
                QueryExpression::filter(query_expression, Expression::and_all(filters))
            }
            QueryExpression::Group {
                inner,
                variables,
                aggregates,
            } => {
                // A deterministic filter on the keys keeps or drops a whole group.
                // Without keys even an empty input produces one aggregate row.
                let (inner_filters, final_filters): (Vec<_>, Vec<_>) =
                    filters.into_iter().partition(|filter| {
                        !variables.is_empty()
                            && filter
                                .used_variables()
                                .iter()
                                .all(|v| variables.contains(v))
                            && can_lift_expression(filter, input_types, &VariableTypes::default())
                    });
                QueryExpression::filter(
                    QueryExpression::group(
                        Self::push_filters(*inner, inner_filters, input_types),
                        variables,
                        aggregates,
                    ),
                    Expression::and_all(final_filters),
                )
            }
        }
    }

    fn push_graph(
        query_expression: QueryExpression,
        current_graph: Option<NamedNodePattern>,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        match query_expression {
            QueryExpression::QuadPattern {
                subject,
                predicate,
                object,
                graph_name,
            } => {
                if graph_name.is_some() {
                    unreachable!("Already set quad pattern graph name")
                }
                QueryExpression::QuadPattern {
                    subject,
                    predicate,
                    object,
                    graph_name: current_graph,
                }
            }
            QueryExpression::Path { .. } | QueryExpression::Values { .. } => {
                wrap_in_possible_graph(query_expression, current_graph)
            }
            QueryExpression::Graph { graph_name, inner } => {
                if let Some(current_graph) = current_graph {
                    if current_graph == graph_name {
                        // Same graph name, no need to keep the outer one
                        Self::push_graph(*inner, Some(graph_name), input_types)
                    } else {
                        QueryExpression::graph(
                            Self::push_graph(*inner, Some(graph_name), input_types),
                            current_graph,
                        )
                    }
                } else {
                    Self::push_graph(*inner, Some(graph_name), input_types)
                }
            }
            QueryExpression::Join {
                left,
                right,
                algorithm,
            } => {
                if matches!(*left, QueryExpression::Values { .. }) {
                    QueryExpression::join(
                        *left,
                        Self::push_graph(*right, current_graph, input_types),
                        algorithm,
                    )
                } else if matches!(*right, QueryExpression::Values { .. }) {
                    QueryExpression::join(
                        Self::push_graph(*left, current_graph, input_types),
                        *right,
                        algorithm,
                    )
                } else {
                    QueryExpression::join(
                        Self::push_graph(*left, current_graph.clone(), input_types),
                        Self::push_graph(*right, current_graph, input_types),
                        algorithm,
                    )
                }
            }
            QueryExpression::Filter { inner, expression } => {
                if !does_contain_exists(&expression)
                    && current_graph.as_ref().is_none_or(|pattern| {
                        if let NamedNodePattern::Variable(v) = pattern {
                            !expression.used_variables().contains(v)
                        } else {
                            true
                        }
                    })
                {
                    // The graph variable is not used, we can push the GRAPH operator further
                    QueryExpression::filter(
                        Self::push_graph(*inner, current_graph, input_types),
                        expression,
                    )
                } else {
                    wrap_in_possible_graph(
                        QueryExpression::filter(
                            Self::push_graph(*inner, None, input_types),
                            expression,
                        ),
                        current_graph,
                    )
                }
            }
            QueryExpression::Union { inner } => QueryExpression::union_all(
                inner
                    .into_iter()
                    .map(|c| Self::push_graph(c, current_graph.clone(), input_types)),
            ),
            QueryExpression::LeftJoin {
                left,
                right,
                expression,
                algorithm,
            } => {
                if !does_contain_exists(&expression)
                    && current_graph.as_ref().is_none_or(|pattern| {
                        if let NamedNodePattern::Variable(v) = pattern {
                            !expression.used_variables().contains(v)
                                && infer_query_expression_types(&right, input_types.clone()).get(v)
                                    == VariableType::UNDEF
                        } else {
                            true
                        }
                    })
                {
                    // Expression is safe and the graph variable is not used in right
                    QueryExpression::left_join(
                        Self::push_graph(*left, current_graph.clone(), input_types),
                        Self::push_graph(*right, current_graph, input_types),
                        expression,
                        algorithm,
                    )
                } else {
                    wrap_in_possible_graph(
                        QueryExpression::left_join(
                            Self::push_graph(*left, None, input_types),
                            Self::push_graph(*right, None, input_types),
                            expression,
                            algorithm,
                        ),
                        current_graph,
                    )
                }
            }
            #[cfg(feature = "sep-0006")]
            QueryExpression::Lateral { left, right } => wrap_in_possible_graph(
                QueryExpression::lateral(
                    Self::push_graph(*left, None, input_types),
                    Self::push_graph(*right, None, input_types),
                ),
                current_graph,
            ),
            QueryExpression::Extend {
                inner,
                variable,
                expression,
            } => {
                if !does_contain_exists(&expression)
                    && current_graph.as_ref().is_none_or(|pattern| {
                        if let NamedNodePattern::Variable(v) = pattern {
                            variable != *v && !expression.used_variables().contains(v)
                        } else {
                            true
                        }
                    })
                {
                    // The graph variable is not used, we can push the GRAPH operator further
                    QueryExpression::extend(
                        Self::push_graph(*inner, current_graph, input_types),
                        variable,
                        expression,
                    )
                } else {
                    wrap_in_possible_graph(
                        QueryExpression::extend(
                            Self::push_graph(*inner, None, input_types),
                            variable,
                            expression,
                        ),
                        current_graph,
                    )
                }
            }
            QueryExpression::Minus {
                left,
                right,
                algorithm,
            } => {
                let left_variables = infer_query_expression_types(&left, input_types.clone());
                let right_variables = infer_query_expression_types(&right, input_types.clone());
                if left_variables
                    .iter()
                    .any(|(v, t)| !t.undef && !right_variables.get(v).undef)
                    && current_graph.as_ref().is_none_or(|pattern| {
                        if let NamedNodePattern::Variable(v) = pattern {
                            // In the right side, the graph variable is not bound to the graph name
                            right_variables.get(v) == VariableType::UNDEF
                        } else {
                            true
                        }
                    })
                {
                    // We know we are not in the disjoint case, we can propagate
                    QueryExpression::minus(
                        Self::push_graph(*left, current_graph.clone(), input_types),
                        Self::push_graph(*right, current_graph, input_types),
                        algorithm,
                    )
                } else {
                    wrap_in_possible_graph(
                        QueryExpression::minus(
                            Self::push_graph(*left, None, input_types),
                            Self::push_graph(*right, None, input_types),
                            algorithm,
                        ),
                        current_graph,
                    )
                }
            }
            QueryExpression::OrderBy { inner, expression } => wrap_in_possible_graph(
                QueryExpression::order_by(Self::push_graph(*inner, None, input_types), expression),
                current_graph,
            ),
            QueryExpression::Project { inner, variables } => wrap_in_possible_graph(
                QueryExpression::project(Self::push_graph(*inner, None, input_types), variables),
                current_graph,
            ),
            QueryExpression::Distinct { inner } => {
                QueryExpression::distinct(Self::push_graph(*inner, current_graph, input_types))
            }
            QueryExpression::Reduced { inner } => {
                QueryExpression::distinct(Self::push_graph(*inner, current_graph, input_types))
            }
            QueryExpression::Slice {
                inner,
                offset,
                limit,
            } => wrap_in_possible_graph(
                QueryExpression::slice(Self::push_graph(*inner, None, input_types), offset, limit),
                current_graph,
            ),
            QueryExpression::Group {
                inner,
                variables,
                aggregates,
            } => wrap_in_possible_graph(
                QueryExpression::group(
                    Self::push_graph(*inner, None, input_types),
                    variables,
                    aggregates,
                ),
                current_graph,
            ),
            QueryExpression::Service {
                name,
                inner,
                silent,
            } => wrap_in_possible_graph(
                QueryExpression::service(Self::push_graph(*inner, None, input_types), name, silent),
                current_graph,
            ),
        }
    }
}

struct JoinReorderer<'a, S: ?Sized> {
    statistics: &'a S,
    use_cost_model: bool,
}

impl<S: Statistics + ?Sized> JoinReorderer<'_, S> {
    fn reorder_joins(
        &self,
        query_expression: QueryExpression,
        input_types: &VariableTypes,
        replan_for_loop_join_right: bool,
    ) -> QueryExpression {
        match query_expression {
            QueryExpression::QuadPattern { .. }
            | QueryExpression::Path { .. }
            | QueryExpression::Values { .. } => query_expression,
            QueryExpression::Join { left, right, .. } => {
                // We flatten the join operation
                let mut to_reorder = Vec::new();
                let mut not_reordered = Vec::new();
                let mut lifted = Vec::new();
                let mut todo = vec![*right, *left];
                while let Some(mut e) = todo.pop() {
                    if can_lift_join_expressions(&e, to_reorder.iter().chain(&todo), input_types) {
                        // Keep the order of dependent BINDs and filters when rebuilding the plan.
                        loop {
                            if let QueryExpression::Filter { inner, expression } = e {
                                lifted.push((None, expression));
                                e = *inner;
                            } else if let QueryExpression::Extend {
                                inner,
                                variable,
                                expression,
                            } = e
                            {
                                lifted.push((Some(variable), expression));
                                e = *inner;
                            } else {
                                break;
                            }
                        }
                    }
                    if let QueryExpression::Join { left, right, .. } = e {
                        todo.push(*right);
                        todo.push(*left);
                    } else {
                        not_reordered.push(
                            (replan_for_loop_join_right
                                && cfg!(feature = "sep-0006")
                                && (is_for_loop_join_candidate(&e)
                                    || has_for_loop_join_candidate(&e)))
                            .then(|| e.clone()),
                        );
                        to_reorder.push(self.reorder_joins(e, input_types, false));
                    }
                }

                // We do first type inference
                let to_reorder_types = to_reorder
                    .iter()
                    .map(|p| infer_query_expression_types(p, input_types.clone()))
                    .collect::<Vec<_>>();

                let estimates = to_reorder
                    .iter()
                    .map(|p| estimate(p, input_types, self.statistics))
                    .collect::<Vec<_>>();
                let all_data_based =
                    self.use_cost_model && estimates.iter().all(|e| e.is_data_based);

                // We do greedy join reordering
                let mut output_cartesian_product_joins = Vec::new();
                let mut not_yet_reordered_ids = vec![true; to_reorder.len()];
                // We look for the next connected component to reorder and pick the smallest element
                while let Some(next_entry_id) = not_yet_reordered_ids
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| **v)
                    .map(|(i, _)| i)
                    .min_by_key(|i| estimates[*i].rows)
                {
                    // Search a whole connected component when its costs are comparable.
                    // Keep the existing greedy heuristic if any estimate is missing.
                    if self.use_cost_model
                        && to_reorder.len() > 2
                        && estimates[next_entry_id].is_data_based
                    {
                        let mut component = vec![next_entry_id];
                        let mut unseen = not_yet_reordered_ids.clone();
                        unseen[next_entry_id] = false;
                        let mut current = 0;
                        while current < component.len() && component.len() < to_reorder.len() {
                            let types = &to_reorder_types[component[current]];
                            for (i, remaining) in unseen.iter_mut().enumerate() {
                                if *remaining
                                    && has_common_variables(
                                        types,
                                        &to_reorder_types[i],
                                        input_types,
                                    )
                                {
                                    *remaining = false;
                                    component.push(i);
                                }
                            }
                            current += 1;
                        }
                        component.sort_unstable();
                        // Two-input joins keep the algorithm choice from the
                        // existing greedy path. Search the ordering of larger groups.
                        if component.len() > 2
                            && component.iter().all(|id| estimates[*id].is_data_based)
                            && let Some(plan) = (JoinOrderSearch {
                                reorderer: self,
                                operands: &to_reorder,
                                originals: &not_reordered,
                                types: &to_reorder_types,
                                estimates: &estimates,
                                input_types,
                            })
                            .search(&component)
                        {
                            not_yet_reordered_ids = unseen;
                            output_cartesian_product_joins.push(self.build_join_order(
                                plan,
                                &to_reorder,
                                &mut not_reordered,
                                input_types,
                            ));
                            continue;
                        }
                    }
                    not_yet_reordered_ids[next_entry_id] = false; // It's now done
                    let mut output = self.plan_join_operand(
                        to_reorder[next_entry_id].clone(),
                        not_reordered[next_entry_id].take(),
                        input_types,
                    );
                    let mut output_types = to_reorder_types[next_entry_id].clone();
                    loop {
                        let mut candidates = not_yet_reordered_ids
                            .iter()
                            .enumerate()
                            .filter(|(_, v)| **v)
                            .map(|(i, _)| i)
                            .filter(|i| {
                                has_common_variables(
                                    &output_types,
                                    &to_reorder_types[*i],
                                    input_types,
                                )
                            })
                            .peekable();
                        // A finished component needs no further size estimate.
                        if candidates.peek().is_none() {
                            break;
                        }
                        let left_estimate = estimate(&output, input_types, self.statistics);
                        let left_rows = left_estimate.rows;
                        let candidates = candidates
                            .map(|i| {
                                let bound = self
                                    .for_loop_plan(
                                        &to_reorder[i],
                                        // A bushy hash plan may become an indexed lookup with
                                        // a single outer row, even if its source lacks statistics.
                                        not_reordered[i].as_ref().filter(|_| {
                                            all_data_based
                                                || (self.use_cost_model
                                                    && left_rows <= 1
                                                    && estimates[i].is_data_based)
                                        }),
                                        input_types,
                                        ForLoopInput::new(&output_types, Some(&output)),
                                    )
                                    .map(|plan| {
                                        let estimate =
                                            estimate(&plan, &output_types, self.statistics);
                                        (plan, estimate)
                                    });
                                (i, bound)
                            })
                            .collect::<Vec<_>>();
                        // Under FILTER the greedy plan may reach a whole star through
                        // a single high fan-out lookup. Let the next iteration start
                        // that star independently and join the two branches by hash.
                        if !self.use_cost_model
                            && left_estimate.is_data_based
                            && let [(id, Some((_, lookup)))] = candidates.as_slice()
                            && lookup.is_data_based
                            && lookup.rows > 1
                            && let QueryExpression::QuadPattern {
                                subject: TermPattern::Variable(subject),
                                ..
                            } = &to_reorder[*id]
                            && output_types.get(subject) == VariableType::UNDEF
                            && (JoinOrderSearch {
                                reorderer: self,
                                operands: &to_reorder,
                                originals: &not_reordered,
                                types: &to_reorder_types,
                                estimates: &estimates,
                                input_types,
                            })
                            .prefer_star_scan(
                                subject,
                                *id,
                                &not_yet_reordered_ids,
                                left_rows,
                                *lookup,
                            )
                        {
                            break;
                        }
                        // Compare candidates in the same units. Missing estimates for either
                        // an unbound scan or a bound lookup require the legacy heuristic.
                        let use_cost_model = self.use_cost_model
                            && left_estimate.is_data_based
                            && candidates.iter().all(|(i, bound)| {
                                estimates[*i].is_data_based
                                    && bound
                                        .as_ref()
                                        .is_none_or(|(_, estimate)| estimate.is_data_based)
                            });
                        let (next_id, _, bound_plan) = candidates
                            .into_iter()
                            .map(|(i, bound)| {
                                let hash = estimates[i];
                                if let Some((bound, bound_estimate)) = bound {
                                    let lookup_cost = || {
                                        hash.cheaper_for_loop(
                                            left_rows,
                                            matches!(output, QueryExpression::Values { .. }),
                                            bound_estimate,
                                        )
                                    };
                                    if use_cost_model {
                                        if let Some(cost) = lookup_cost() {
                                            return (i, cost, Some(bound));
                                        }
                                    } else if !needs_lookup_cost_check(
                                        &output,
                                        left_estimate,
                                        &bound,
                                    ) || lookup_cost().is_some()
                                    {
                                        // Even without a group count we can rule out costly
                                        // repeated scans. Still rank all candidates by rows.
                                        return (
                                            i,
                                            left_rows.saturating_mul(bound_estimate.rows),
                                            Some(bound),
                                        );
                                    }
                                }
                                let cost = if use_cost_model {
                                    hash.hash_cost(left_rows)
                                } else {
                                    hash_join_rows(
                                        left_rows,
                                        hash.rows,
                                        join_key_variables(
                                            &output_types,
                                            &to_reorder_types[i],
                                            input_types,
                                        )
                                        .len(),
                                    )
                                };
                                (i, cost, None)
                            })
                            .min_by_key(|(_, cost, _)| *cost)
                            .unwrap();
                        not_yet_reordered_ids[next_id] = false;
                        let original = not_reordered[next_id].take();
                        output = match bound_plan {
                            #[cfg(feature = "sep-0006")]
                            Some(bound) => {
                                let right = self.plan_for_loop_join_right(
                                    bound.into_owned(),
                                    original,
                                    input_types,
                                    ForLoopInput::new(&output_types, Some(&output)),
                                );
                                QueryExpression::lateral(output, right)
                            }
                            _ => {
                                let next = self.plan_join_operand(
                                    to_reorder[next_id].clone(),
                                    original,
                                    input_types,
                                );
                                let next_rows = estimate(&next, input_types, self.statistics).rows;
                                hash_join(
                                    output,
                                    left_rows,
                                    next,
                                    next_rows,
                                    join_key_variables(
                                        &output_types,
                                        &to_reorder_types[next_id],
                                        input_types,
                                    ),
                                )
                            }
                        };
                        output_types.intersect_with(to_reorder_types[next_id].clone());
                    }
                    output_cartesian_product_joins.push(output);
                }
                let mut output = output_cartesian_product_joins
                    .into_iter()
                    .reduce(|left, right| {
                        let keys = join_key_variables(
                            &infer_query_expression_types(&left, input_types.clone()),
                            &infer_query_expression_types(&right, input_types.clone()),
                            input_types,
                        );
                        let left_rows = estimate(&left, input_types, self.statistics).rows;
                        let right_rows = estimate(&right, input_types, self.statistics).rows;
                        hash_join(left, left_rows, right, right_rows, keys)
                    })
                    .unwrap();
                for (variable, expression) in lifted.into_iter().rev() {
                    output = if let Some(variable) = variable {
                        QueryExpression::extend(output, variable, expression)
                    } else {
                        // push_filters will put this back as soon as its inputs are available.
                        QueryExpression::filter(output, expression)
                    };
                }
                output
            }
            #[cfg(feature = "sep-0006")]
            QueryExpression::Lateral { left, right } => {
                let left_types = infer_query_expression_types(&left, input_types.clone());
                QueryExpression::lateral(
                    self.reorder_joins(*left, input_types, replan_for_loop_join_right),
                    self.reorder_joins(*right, &left_types, replan_for_loop_join_right),
                )
            }
            QueryExpression::LeftJoin {
                left,
                right,
                expression,
                ..
            } => {
                let left = self.reorder_joins(*left, input_types, replan_for_loop_join_right);
                let left_types = infer_query_expression_types(&left, input_types.clone());
                #[cfg(feature = "sep-0006")]
                {
                    let initial_right_types =
                        infer_query_expression_types(&right, input_types.clone());
                    if has_common_variables(&left_types, &initial_right_types, input_types) {
                        let left_estimate = estimate(&left, input_types, self.statistics);
                        let right_estimate = estimate(&right, input_types, self.statistics);
                        // Only the selected alternative recursively finalizes nested joins.
                        let (hash, bound) = if self.use_cost_model
                            && left_estimate.is_data_based
                            && right_estimate.is_data_based
                            && replan_for_loop_join_right
                        {
                            let hash = self.reorder_joins((*right).clone(), input_types, false);
                            let bound = self.reorder_joins((*right).clone(), &left_types, false);
                            (
                                estimate(&hash, input_types, self.statistics),
                                estimate(&bound, &left_types, self.statistics),
                            )
                        } else {
                            (
                                right_estimate,
                                estimate(&right, &left_types, self.statistics),
                            )
                        };
                        let use_for_loop = if self.use_cost_model
                            && ((left_estimate.is_data_based
                                && hash.is_data_based
                                && bound.is_data_based)
                                || needs_lookup_cost_check(&left, left_estimate, &right))
                        {
                            hash.cheaper_for_loop(
                                left_estimate.rows,
                                matches!(left, QueryExpression::Values { .. }),
                                bound,
                            )
                            .is_some()
                        } else {
                            // Pattern-shape estimates alone do not distinguish a rare predicate
                            // from a common one. Keep the existing preference for indexed lookups.
                            let keys =
                                join_key_variables(&left_types, &initial_right_types, input_types);
                            left_estimate.rows.saturating_mul(bound.rows)
                                <= hash_join_rows(left_estimate.rows, hash.rows, keys.len())
                                    .saturating_mul(100)
                        };
                        let entry = ForLoopInput::new(&left_types, Some(&left));
                        let mut lookup = if use_for_loop {
                            let plan = self.reorder_joins(
                                (*right).clone(),
                                &left_types,
                                replan_for_loop_join_right,
                            );
                            is_fit_for_for_loop_join(&plan, input_types, entry).then_some(plan)
                        } else {
                            None
                        };
                        if lookup.is_none() && !self.use_cost_model && replan_for_loop_join_right {
                            lookup = self.filtered_optional_lookup(
                                &right,
                                input_types,
                                entry,
                                left_estimate,
                                right_estimate,
                            );
                        }
                        if let Some(lookup) = lookup {
                            return QueryExpression::lateral(
                                left,
                                QueryExpression::left_join(
                                    QueryExpression::empty_singleton(),
                                    lookup,
                                    expression,
                                    LeftJoinAlgorithm::HashBuildRightProbeLeft { keys: Vec::new() },
                                ),
                            );
                        }
                    }
                }
                let right = self.reorder_joins(*right, input_types, replan_for_loop_join_right);
                let right_types = infer_query_expression_types(&right, input_types.clone());
                QueryExpression::left_join(
                    left,
                    right,
                    expression,
                    LeftJoinAlgorithm::HashBuildRightProbeLeft {
                        keys: join_key_variables(&left_types, &right_types, input_types),
                    },
                )
            }
            QueryExpression::Minus { left, right, .. } => {
                let left = self.reorder_joins(*left, input_types, replan_for_loop_join_right);
                let left_types = infer_query_expression_types(&left, input_types.clone());
                let right = self.reorder_joins(*right, input_types, replan_for_loop_join_right);
                let right_types = infer_query_expression_types(&right, input_types.clone());
                QueryExpression::minus(
                    left,
                    right,
                    MinusAlgorithm::HashBuildRightProbeLeft {
                        keys: join_key_variables(&left_types, &right_types, input_types),
                    },
                )
            }
            QueryExpression::Graph { graph_name, inner } => QueryExpression::graph(
                self.reorder_joins(*inner, input_types, replan_for_loop_join_right),
                graph_name,
            ),
            QueryExpression::Extend {
                inner,
                expression,
                variable,
            } => QueryExpression::extend(
                self.reorder_joins(*inner, input_types, replan_for_loop_join_right),
                variable,
                expression,
            ),
            QueryExpression::Filter { inner, expression } => QueryExpression::filter(
                // Filters are pushed into the chosen join tree later. Their
                // output selectivity does not yet describe the intermediate
                // inputs of joins inside this scope.
                Self {
                    statistics: self.statistics,
                    use_cost_model: false,
                }
                .reorder_joins(*inner, input_types, replan_for_loop_join_right),
                expression,
            ),
            QueryExpression::Union { inner } => QueryExpression::union_all(
                inner
                    .into_iter()
                    .map(|c| self.reorder_joins(c, input_types, replan_for_loop_join_right)),
            ),
            QueryExpression::Slice {
                inner,
                offset,
                limit,
            } => QueryExpression::slice(
                self.reorder_joins(*inner, input_types, replan_for_loop_join_right),
                offset,
                limit,
            ),
            QueryExpression::Distinct { inner } => QueryExpression::distinct(self.reorder_joins(
                *inner,
                input_types,
                replan_for_loop_join_right,
            )),
            QueryExpression::Reduced { inner } => QueryExpression::reduced(self.reorder_joins(
                *inner,
                input_types,
                replan_for_loop_join_right,
            )),
            QueryExpression::Project { inner, variables } => QueryExpression::project(
                self.reorder_joins(
                    *inner,
                    &input_types.restricted_to(&variables),
                    replan_for_loop_join_right,
                ),
                variables,
            ),
            QueryExpression::OrderBy { inner, expression } => QueryExpression::order_by(
                self.reorder_joins(*inner, input_types, replan_for_loop_join_right),
                expression,
            ),
            QueryExpression::Service { .. } => {
                // We don't do join reordering inside of SERVICE calls, we don't know about cardinalities
                query_expression
            }
            QueryExpression::Group {
                inner,
                variables,
                aggregates,
            } => QueryExpression::group(
                self.reorder_joins(*inner, input_types, replan_for_loop_join_right),
                variables,
                aggregates,
            ),
        }
    }

    /// Filters are pushed down later and may reduce the number of outer rows.
    /// Keep existing lookups and replace a hash join only if a lookup is cheaper
    /// even with the unfiltered left input.
    #[cfg(feature = "sep-0006")]
    fn filtered_optional_lookup(
        &self,
        right: &QueryExpression,
        input_types: &VariableTypes,
        entry: ForLoopInput<'_>,
        left: Estimate,
        right_estimate: Estimate,
    ) -> Option<QueryExpression> {
        // Compare preliminary plans. Only the selected plan finalizes nested joins.
        let cost = |pattern: &QueryExpression, types: &VariableTypes| {
            let plan = self.reorder_joins(pattern.clone(), types, false);
            estimate(&plan, types, self.statistics)
        };
        if let QueryExpression::Project { inner, variables } = right
            && let QueryExpression::Group { inner: pattern, .. } = inner.as_ref()
            && matches!(pattern.as_ref(), QueryExpression::Join { .. })
        {
            // We do not know the number of groups. Compare the work on the
            // input alone, without charging for grouping or building a hash table.
            let input_types = input_types.restricted_to(variables);
            let left_types = entry.types.restricted_to(variables);
            let hash = cost(pattern, &input_types);
            let bound = cost(pattern, &left_types);
            if !hash.is_data_based
                || !bound.is_data_based
                || bound.rows >= hash.rows
                || bound.for_loop_cost(left.rows) > hash.cost
            {
                return None;
            }
            let plan = self.reorder_joins((**inner).clone(), &left_types, true);
            return is_subquery_fit_for_for_loop_join(
                &plan,
                &input_types,
                ForLoopInput {
                    types: &left_types,
                    ..entry
                },
                true,
            )
            .then(|| QueryExpression::project(plan, variables.clone()));
        }
        if !left.is_data_based || !right_estimate.is_data_based {
            return None;
        }
        let hash = cost(right, input_types);
        let bound = cost(right, entry.types);
        if !hash.is_data_based || !bound.is_data_based {
            return None;
        }
        hash.cheaper_for_loop(
            left.rows,
            matches!(entry.left, Some(QueryExpression::Values { .. })),
            bound,
        )?;
        let plan = self.reorder_joins(right.clone(), entry.types, true);
        is_fit_for_for_loop_join(&plan, input_types, entry).then_some(plan)
    }

    /// Look for Cartesian products once filters have reached their final inputs.
    /// Infer bindings from enclosing LATERAL joins only when we find a candidate.
    fn rewrite_filtered_joins(
        &self,
        pattern: &mut QueryExpression,
        input_types: &dyn Fn() -> VariableTypes,
    ) {
        match pattern {
            QueryExpression::QuadPattern { .. }
            | QueryExpression::Path { .. }
            | QueryExpression::Values { .. }
            | QueryExpression::Service { .. } => {}
            QueryExpression::Join { left, right, .. }
            | QueryExpression::LeftJoin { left, right, .. }
            | QueryExpression::Minus { left, right, .. } => {
                self.rewrite_filtered_joins(left, input_types);
                self.rewrite_filtered_joins(right, input_types);
            }
            #[cfg(feature = "sep-0006")]
            QueryExpression::Lateral { left, right } => {
                self.rewrite_filtered_joins(left, input_types);
                self.rewrite_filtered_joins(right, &|| {
                    infer_query_expression_types(left, input_types())
                });
            }
            QueryExpression::Project { inner, variables } => {
                self.rewrite_filtered_joins(inner, &|| input_types().restricted_to(variables));
            }
            QueryExpression::Union { inner } => {
                for child in inner {
                    self.rewrite_filtered_joins(child, input_types);
                }
            }
            QueryExpression::Filter { inner, expression } => {
                self.rewrite_filtered_joins(inner, input_types);
                if does_contain_exists(expression)
                    && self.rewrite_pair_exclusions(inner, expression, &input_types())
                {
                    // Simplify the filter if some or all of its conjuncts were removed.
                    *pattern = QueryExpression::filter(
                        std::mem::replace(inner.as_mut(), QueryExpression::empty()),
                        std::mem::replace(expression, true.into()),
                    );
                }
            }
            QueryExpression::Extend {
                inner,
                variable,
                expression,
            } => {
                self.rewrite_filtered_joins(inner, input_types);
                if let Some(target) =
                    self.product_bind_input(inner, variable, expression, input_types)
                {
                    *target = QueryExpression::extend(
                        std::mem::replace(target, QueryExpression::empty()),
                        variable.clone(),
                        std::mem::replace(expression, true.into()),
                    );
                    *pattern = std::mem::replace(inner.as_mut(), QueryExpression::empty());
                }
            }
            QueryExpression::Graph { inner, .. }
            | QueryExpression::OrderBy { inner, .. }
            | QueryExpression::Distinct { inner }
            | QueryExpression::Reduced { inner }
            | QueryExpression::Slice { inner, .. }
            | QueryExpression::Group { inner, .. } => {
                self.rewrite_filtered_joins(inner, input_types)
            }
        }
    }

    /// Compute a BIND once per input row if we expect to reuse it across pairs.
    fn product_bind_input<'a>(
        &self,
        mut inner: &'a mut QueryExpression,
        variable: &Variable,
        expression: &Expression,
        input_types: &dyn Fn() -> VariableTypes,
    ) -> Option<&'a mut QueryExpression> {
        if !matches!(expression, Expression::FunctionCall(_, _)) {
            return None;
        }
        // Do not expose the new binding to a correlated EXISTS or change
        // a filter, another BIND or the compatibility check of a MINUS.
        let can_cross = |expr: &Expression| {
            let mut used = false;
            expr.lookup_used_variables(&mut |v| used |= v == variable);
            !used && !does_contain_exists(expr)
        };
        let mut filters = Vec::new();
        loop {
            match inner {
                QueryExpression::Filter {
                    inner: child,
                    expression: filter,
                } => {
                    if !can_cross(filter) {
                        return None;
                    }
                    filters.push(filter);
                    inner = child;
                }
                QueryExpression::Extend {
                    inner: child,
                    expression: bind,
                    variable: bound,
                } => {
                    if bound == variable || !can_cross(bind) {
                        return None;
                    }
                    inner = child;
                }
                QueryExpression::Minus { left, right, .. } => {
                    if uses_variable(right, variable) {
                        return None;
                    }
                    inner = left;
                }
                QueryExpression::Join {
                    algorithm: JoinAlgorithm::HashBuildLeftProbeRight { keys },
                    ..
                } if keys.is_empty() => break,
                _ => return None,
            }
        }
        let input_types = input_types();
        let pairs = estimate(inner, &input_types, self.statistics);
        if !pairs.is_data_based {
            return None;
        }
        // Apply the filters in evaluation order, as in estimate_plan.
        let mut rows = pairs.rows;
        for filter in filters.into_iter().rev() {
            rows = estimate_filtered_rows(rows, filter);
        }
        let target = bind_input(inner, variable, expression, &[], &input_types)?;
        (estimate(target, &input_types, self.statistics).rows < rows).then_some(target)
    }

    /// Replace the eligible NOT EXISTS conjuncts with a MINUS per set of keys.
    fn rewrite_pair_exclusions(
        &self,
        inner: &mut QueryExpression,
        expression: &mut Expression,
        input_types: &VariableTypes,
    ) -> bool {
        // Filter pushdown lifts a filter on the right input above its LATERAL.
        // The exclusion table still belongs inside that input, once per left row.
        #[cfg(feature = "sep-0006")]
        if let QueryExpression::Lateral { left, right } = inner {
            let left_types = infer_query_expression_types(left, input_types.clone());
            return self.rewrite_pair_exclusions(right, expression, &left_types);
        }
        let QueryExpression::Join {
            left,
            right,
            algorithm: JoinAlgorithm::HashBuildLeftProbeRight { keys },
        } = &*inner
        else {
            return false;
        };
        if !keys.is_empty() {
            return false;
        }
        let pairs = estimate(inner, input_types, self.statistics);
        if !pairs.is_data_based {
            return false;
        }
        let left = infer_query_expression_types(left, input_types.clone());
        let right = infer_query_expression_types(right, input_types.clone());
        let mut exclusions = BTreeMap::<Vec<Variable>, Vec<QueryExpression>>::new();
        remove_conjuncts(expression, |filter| {
            let Some((keys, plan)) =
                self.pair_exclusions(filter, &left, &right, input_types, pairs.rows)
            else {
                return false;
            };
            exclusions.entry(keys).or_default().push(plan);
            true
        });
        if exclusions.is_empty() {
            return false;
        }
        let mut join = std::mem::replace(inner, QueryExpression::empty());
        for (keys, plans) in exclusions {
            join = QueryExpression::minus(
                join,
                QueryExpression::union_all(plans),
                MinusAlgorithm::HashBuildRightProbeLeft { keys },
            );
        }
        *inner = join;
        true
    }

    /// Reuse the matches of a mandatory graph pattern across the entire product.
    /// Keys from both sides must be bound, otherwise MINUS can keep a disjoint
    /// mapping that a correlated NOT EXISTS would reject.
    fn pair_exclusions(
        &self,
        filter: &Expression,
        left: &VariableTypes,
        right: &VariableTypes,
        input_types: &VariableTypes,
        pairs: u64,
    ) -> Option<(Vec<Variable>, QueryExpression)> {
        let Expression::FunctionCall(name, args) = filter else {
            return None;
        };
        let [Expression::Exists(pattern)] = args.as_slice() else {
            return None;
        };
        if *name != sparql::LOGICAL_NOT || !is_simple_bgp(pattern) {
            return None;
        }
        let types = infer_query_expression_types(pattern, VariableTypes::default());
        let mut keys = join_key_variables(left, &types, input_types);
        let other = join_key_variables(right, &types, input_types);
        if keys.is_empty() || other.is_empty() {
            return None;
        }
        let plan = self.reorder_joins(*pattern.clone(), input_types, false);
        let cost = estimate(&plan, input_types, self.statistics);
        if !cost.is_data_based || cost.cost.saturating_add(cost.rows) >= pairs {
            return None;
        }
        keys.extend(other);
        keys.sort_unstable();
        Some((keys, plan))
    }

    fn plan_join_operand(
        &self,
        planned: QueryExpression,
        not_reordered: Option<QueryExpression>,
        input_types: &VariableTypes,
    ) -> QueryExpression {
        match not_reordered {
            Some(not_reordered) if has_for_loop_join_candidate(&not_reordered) => {
                self.reorder_joins(not_reordered, input_types, true)
            }
            _ => planned,
        }
    }

    fn build_join_order(
        &self,
        plan: JoinPlan,
        operands: &[QueryExpression],
        originals: &mut [Option<QueryExpression>],
        input_types: &VariableTypes,
    ) -> QueryExpression {
        let mut output = self.plan_join_operand(
            operands[plan.first].clone(),
            originals[plan.first].take(),
            input_types,
        );
        for step in plan.steps {
            let right = match step {
                JoinStep::Hash(right) => {
                    self.build_join_order(right, operands, originals, input_types)
                }
                JoinStep::ForLoop(id) => {
                    let original = originals[id].take();
                    #[cfg(feature = "sep-0006")]
                    {
                        // A quad pattern is always a valid lookup and has no nested joins to replan.
                        if matches!(operands[id], QueryExpression::QuadPattern { .. }) {
                            output = QueryExpression::lateral(output, operands[id].clone());
                            continue;
                        }
                        let left_types = infer_query_expression_types(&output, input_types.clone());
                        let entry = ForLoopInput::new(&left_types, Some(&output));
                        if let Some(bound) =
                            self.for_loop_plan(&operands[id], original.as_ref(), input_types, entry)
                        {
                            let right = self.plan_for_loop_join_right(
                                bound.into_owned(),
                                original,
                                input_types,
                                entry,
                            );
                            output = QueryExpression::lateral(output, right);
                            continue;
                        }
                    }
                    self.plan_join_operand(operands[id].clone(), original, input_types)
                }
            };
            let left_types = infer_query_expression_types(&output, input_types.clone());
            let right_types = infer_query_expression_types(&right, input_types.clone());
            let left_rows = estimate(&output, input_types, self.statistics).rows;
            let right_rows = estimate(&right, input_types, self.statistics).rows;
            output = hash_join(
                output,
                left_rows,
                right,
                right_rows,
                join_key_variables(&left_types, &right_types, input_types),
            );
        }
        output
    }

    /// Use a preliminary plan to cost this candidate. Only the selected operand
    /// recursively finalizes its nested for-loop joins with the outer bindings.
    fn for_loop_plan<'p>(
        &self,
        planned: &'p QueryExpression,
        original: Option<&QueryExpression>,
        input_types: &VariableTypes,
        entry: ForLoopInput<'_>,
    ) -> Option<Cow<'p, QueryExpression>> {
        if !cfg!(feature = "sep-0006") {
            return None;
        }
        if let Some(original) = original
            && is_for_loop_join_candidate(original)
        {
            let bound = self.reorder_joins(original.clone(), entry.types, false);
            if is_fit_for_for_loop_join(&bound, input_types, entry) {
                return Some(Cow::Owned(bound));
            }
        }
        is_fit_for_for_loop_join(planned, input_types, entry).then_some(Cow::Borrowed(planned))
    }

    #[cfg(feature = "sep-0006")]
    fn plan_for_loop_join_right(
        &self,
        planned: QueryExpression,
        not_reordered: Option<QueryExpression>,
        input_types: &VariableTypes,
        entry: ForLoopInput<'_>,
    ) -> QueryExpression {
        if let Some(not_reordered) = not_reordered {
            let replanned = self.reorder_joins(not_reordered, entry.types, true);
            if is_fit_for_for_loop_join(&replanned, input_types, entry) {
                return replanned;
            }
        }
        planned
    }
}

// Keep long left-deep plans iterative. Only a hash join may have a whole
// independently planned subtree on its right.
struct JoinPlan {
    first: usize,
    steps: Vec<JoinStep>,
}

enum JoinStep {
    Hash(JoinPlan),
    ForLoop(usize),
}

impl JoinPlan {
    fn new(first: usize) -> Self {
        Self {
            first,
            steps: Vec::new(),
        }
    }

    fn add_operand(&mut self, id: usize, use_for_loop: bool) {
        self.steps.push(if use_for_loop {
            JoinStep::ForLoop(id)
        } else {
            JoinStep::Hash(Self::new(id))
        });
    }
}

struct BoundJoinEstimates<'a> {
    variables: Vec<&'a Variable>,
    estimates: HashMap<Vec<VariableType>, Option<Estimate>>,
}

impl<'a> BoundJoinEstimates<'a> {
    fn new(operand: &'a QueryExpression) -> Self {
        let mut variables = Vec::new();
        operand.lookup_used_variables(&mut |v| variables.push(v));
        variables.sort_unstable();
        variables.dedup();
        Self {
            variables,
            estimates: HashMap::new(),
        }
    }
}

struct JoinOrderSearch<'a, 's, S: ?Sized> {
    reorderer: &'a JoinReorderer<'s, S>,
    operands: &'a [QueryExpression],
    originals: &'a [Option<QueryExpression>],
    types: &'a [VariableTypes],
    estimates: &'a [Estimate],
    input_types: &'a VariableTypes,
}

impl<S: Statistics + ?Sized> JoinOrderSearch<'_, '_, S> {
    fn prefer_star_scan(
        &self,
        subject: &Variable,
        bridge: usize,
        pending: &[bool],
        left_rows: u64,
        lookup: Estimate,
    ) -> bool {
        let remaining = (0..self.operands.len()).filter(|&i| pending[i]);
        let Some(first) = remaining.clone().min_by_key(|&i| self.estimates[i].rows) else {
            return false;
        };
        if self.estimates[first].rows >= self.estimates[bridge].rows
            || !remaining.clone().all(|i| {
                self.estimates[i].is_data_based
                    && matches!(
                        &self.operands[i], QueryExpression::QuadPattern {
                            subject: TermPattern::Variable(v), ..
                        } if v == subject
                    )
            })
        {
            return false;
        }
        // Charge for all lookups of the star and the final hash join. Only split
        // if this already beats the first lookup of the current plan.
        let types = &self.types[first];
        let mut star = self.estimates[first];
        for i in remaining.filter(|&i| i != first) {
            let bound = estimate(&self.operands[i], types, self.reorderer.statistics);
            if !bound.is_data_based || (i == bridge && bound.rows >= lookup.rows) {
                return false;
            }
            star.cost = star.cost.saturating_add(bound.for_loop_cost(star.rows));
            star.rows = star.rows.saturating_mul(bound.rows);
        }
        star.hash_cost(left_rows) < lookup.for_loop_cost(left_rows)
    }

    fn search(&self, component: &[usize]) -> Option<JoinPlan> {
        if component.len() <= dpccp::MAX_DP_OPERANDS {
            return dpccp::search(self, component);
        }
        // Medium components try each starting operand. Limit larger components
        // to one greedy search, starting from the smallest operand.
        let starts = if component.len() <= 20 {
            component
        } else {
            std::slice::from_ref(
                component
                    .iter()
                    .min_by_key(|id| self.estimates[**id].rows)?,
            )
        };
        let mut lookups = component
            .iter()
            .map(|&id| BoundJoinEstimates::new(&self.operands[id]))
            .collect::<Vec<_>>();
        let mut best = None;
        for &start in starts {
            let mut order = JoinPlan::new(start);
            let mut types = self.types[start].clone();
            let mut left = self.estimates[start];
            let mut used = component.iter().map(|&id| id == start).collect::<Vec<_>>();
            for step in 1..component.len() {
                if !left.is_data_based {
                    return None;
                }
                let left_is_values =
                    step == 1 && matches!(self.operands[start], QueryExpression::Values { .. });
                let mut next: Option<(usize, Estimate, bool)> = None;
                for (i, &id) in component.iter().enumerate() {
                    if used[i] {
                        continue;
                    }
                    let key_count = join_keys(&types, &self.types[id], self.input_types).count();
                    if key_count == 0 {
                        continue;
                    }
                    let bound = self.bound_estimate(id, &types, &mut lookups[i]);
                    let (estimate, use_for_loop) =
                        left.join(self.estimates[id], key_count, bound, left_is_values)?;
                    // Candidates and starts are visited in written order, so keep ties.
                    if next.is_none_or(|(_, old, _)| estimate.cost < old.cost) {
                        next = Some((i, estimate, use_for_loop));
                    }
                }
                let (i, estimate, use_for_loop) = next?;
                used[i] = true;
                order.add_operand(component[i], use_for_loop);
                types.intersect_with(self.types[component[i]].clone());
                left = estimate;
            }
            if best.as_ref().is_none_or(|(cost, _)| left.cost < *cost) {
                best = Some((left.cost, order));
            }
        }
        best.map(|(_, order)| order)
    }

    fn bound_estimate(
        &self,
        id: usize,
        types: &VariableTypes,
        cache: &mut BoundJoinEstimates<'_>,
    ) -> Option<Estimate> {
        let bound_types = cache
            .variables
            .iter()
            .map(|v| types.get(v))
            .collect::<Vec<_>>();
        *cache.estimates.entry(bound_types).or_insert_with(|| {
            self.reorderer
                .for_loop_plan(
                    &self.operands[id],
                    self.originals[id].as_ref(),
                    self.input_types,
                    // The subset search only has types, not a materialized left plan.
                    ForLoopInput::new(types, None),
                )
                .map(|bound| estimate(&bound, types, self.reorderer.statistics))
        })
    }
}

/// Only move simple patterns. In particular, duplicating the input rows could
/// change the results of a BIND with a volatile function on the optional side.
fn can_lift_optional_pattern(
    pattern: &QueryExpression,
    left_types: &VariableTypes,
    other_types: &VariableTypes,
) -> bool {
    if let QueryExpression::Join { left, right, .. } = pattern {
        return can_lift_optional_pattern(left, left_types, other_types)
            && can_lift_optional_pattern(right, left_types, other_types);
    }
    if !matches!(
        pattern,
        QueryExpression::QuadPattern { .. }
            | QueryExpression::Path { .. }
            | QueryExpression::Values { .. }
    ) {
        return false;
    }
    // Every variable shared with the other operand must already be bound
    // on every row of the mandatory side of the OPTIONAL.
    let mut safe = true;
    pattern.lookup_used_variables(&mut |v| {
        safe &= !left_types.get(v).undef || other_types.get(v) == VariableType::UNDEF;
    });
    safe
}

/// Only lift expressions when doing so exposes more operands to join ordering.
/// In particular a filter on a single scan keeps its selectivity estimate.
fn can_lift_join_expressions<'a>(
    operand: &QueryExpression,
    others: impl Iterator<Item = &'a QueryExpression>,
    input_types: &VariableTypes,
) -> bool {
    let (QueryExpression::Filter { inner, .. } | QueryExpression::Extend { inner, .. }) = operand
    else {
        return false;
    };
    let mut base = inner.as_ref();
    while let QueryExpression::Filter { inner, .. } | QueryExpression::Extend { inner, .. } = base {
        base = inner;
    }
    if !matches!(base, QueryExpression::Join { .. }) {
        return false;
    }

    let mut other_types = input_types.clone();
    for other in others {
        other_types.intersect_with(infer_query_expression_types(other, input_types.clone()));
    }
    let mut current = operand;
    loop {
        let (inner, expression) = match current {
            QueryExpression::Filter { inner, expression } => (inner, expression),
            QueryExpression::Extend {
                inner,
                variable,
                expression,
            } => {
                // If another operand binds the target, it must remain a join key.
                if other_types.get(variable) != VariableType::UNDEF {
                    return false;
                }
                (inner, expression)
            }
            _ => return true,
        };
        // A tentative for-loop plan includes bindings from the left side. Only
        // bindings guaranteed by this operand count when deciding to lift.
        let inner_types = infer_query_expression_types(inner, VariableTypes::default());
        if !can_lift_expression(expression, &inner_types, &other_types) {
            return false;
        }
        current = inner;
    }
}

/// A join can duplicate rows. Avoid evaluating volatile functions once per copy,
/// and keep correlated EXISTS expressions in their original scope.
fn can_lift_expression(
    expression: &Expression,
    inner_types: &VariableTypes,
    other_types: &VariableTypes,
) -> bool {
    let can_lift = |e| can_lift_expression(e, inner_types, other_types);
    match expression {
        Expression::NamedNode(_) | Expression::Literal(_) => true,
        // Joining first must not fill a previously unbound input.
        Expression::Variable(v) | Expression::Bound(v) => {
            !inner_types.get(v).undef || other_types.get(v) == VariableType::UNDEF
        }
        Expression::Exists(_) => false,
        Expression::Or(args) | Expression::And(args) | Expression::Coalesce(args) => {
            args.iter().all(can_lift)
        }
        Expression::If(a, b, c) => can_lift(a) && can_lift(b) && can_lift(c),
        Expression::FunctionCall(name, args) => {
            // Unknown functions (including extension functions) have type ANY.
            ![sparql::RAND, sparql::UUID, sparql::STRUUID, sparql::BNODE].contains(name)
                && infer_expression_type(expression, inner_types) != VariableType::ANY
                && args.iter().all(can_lift)
        }
    }
}

#[derive(Clone, Copy)]
struct ForLoopInput<'a> {
    types: &'a VariableTypes,
    left: Option<&'a QueryExpression>,
    graph_name: Option<&'a NamedNodePattern>,
}

impl<'a> ForLoopInput<'a> {
    fn new(types: &'a VariableTypes, left: Option<&'a QueryExpression>) -> Self {
        Self {
            types,
            left,
            graph_name: None,
        }
    }
}

fn is_fit_for_for_loop_join(
    query_expression: &QueryExpression,
    global_input_types: &VariableTypes,
    entry: ForLoopInput<'_>,
) -> bool {
    let entry_types = entry.types;
    match query_expression {
        QueryExpression::Values { .. } | QueryExpression::QuadPattern { .. } => true,
        QueryExpression::Path {
            subject,
            path,
            object,
        } => is_path_fit_for_for_loop_join(subject, path, object, entry),
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, right } => {
            is_fit_for_for_loop_join(left, global_input_types, entry)
                && is_fit_for_for_loop_join(right, global_input_types, entry)
        }
        QueryExpression::LeftJoin {
            left,
            right,
            expression,
            ..
        } => {
            if !is_fit_for_for_loop_join(left, global_input_types, entry) {
                return false;
            }

            // It is not ok to transform into for loop join if right binds a variable also bound by the entry part of the for loop join
            let mut left_types = infer_query_expression_types(left, global_input_types.clone());
            // Keep the global input types for expressions such as BIND(?input AS ?output).
            // Only check variables used by right: other global input bindings pass through unchanged.
            let right_types = infer_query_expression_types(right, global_input_types.clone());
            let mut has_conflicting_variable = false;
            right.lookup_used_variables(&mut |variable| {
                has_conflicting_variable |= right_types.get(variable) != VariableType::UNDEF
                    && left_types.get(variable).undef
                    && entry_types.get(variable) != VariableType::UNDEF;
            });
            if has_conflicting_variable {
                return false;
            }

            // We don't forget the final expression
            left_types.intersect_with(right_types);
            is_expression_fit_for_for_loop_join(expression, &left_types, entry)
        }
        QueryExpression::Union { inner } => inner
            .iter()
            .all(|i| is_fit_for_for_loop_join(i, global_input_types, entry)),
        QueryExpression::Filter { inner, expression } => {
            is_fit_for_for_loop_join(inner, global_input_types, entry)
                && is_expression_fit_for_for_loop_join(
                    expression,
                    &infer_query_expression_types(inner, global_input_types.clone()),
                    entry,
                )
        }
        QueryExpression::Extend {
            inner,
            expression,
            variable,
        } => {
            is_fit_for_for_loop_join(inner, global_input_types, entry)
                && entry_types.get(variable) == VariableType::UNDEF
                && is_expression_fit_for_for_loop_join(
                    expression,
                    &infer_query_expression_types(inner, global_input_types.clone()),
                    entry,
                )
        }
        QueryExpression::Graph { inner, graph_name } => {
            is_fit_for_for_loop_join(
                inner,
                global_input_types,
                ForLoopInput {
                    graph_name: Some(graph_name),
                    ..entry
                },
            ) && if let NamedNodePattern::Variable(variable) = graph_name {
                entry_types.get(variable) == VariableType::UNDEF
            } else {
                true
            }
        }
        QueryExpression::Project { inner, variables } => {
            // The evaluator passes only projected bindings to the subquery and
            // restores the other bindings after evaluating it.
            let entry_types = entry_types.restricted_to(variables);
            entry_types
                .iter()
                .any(|(v, t)| !t.undef && global_input_types.get(v).undef)
                && is_subquery_fit_for_for_loop_join(
                    inner,
                    &global_input_types.restricted_to(variables),
                    ForLoopInput {
                        types: &entry_types,
                        ..entry
                    },
                    false,
                )
        }
        QueryExpression::Join { .. }
        | QueryExpression::Minus { .. }
        | QueryExpression::Service { .. }
        | QueryExpression::OrderBy { .. }
        | QueryExpression::Distinct { .. }
        | QueryExpression::Reduced { .. }
        | QueryExpression::Slice { .. }
        | QueryExpression::Group { .. } => false,
    }
}

/// A subquery may run once for every occurrence of a key. Keep volatile
/// expressions and operations that depend on the full result outside the loop.
fn is_subquery_fit_for_for_loop_join(
    pattern: &QueryExpression,
    input_types: &VariableTypes,
    entry: ForLoopInput<'_>,
    allow_group_join: bool,
) -> bool {
    let entry_types = entry.types;
    let check = |inner| is_subquery_fit_for_for_loop_join(inner, input_types, entry, false);
    match pattern {
        QueryExpression::QuadPattern { .. } | QueryExpression::Path { .. } => {
            is_fit_for_for_loop_join(pattern, input_types, entry)
        }
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, right } => check(left) && check(right),
        QueryExpression::Extend {
            inner, expression, ..
        }
        | QueryExpression::Filter { inner, expression } => {
            if let QueryExpression::Extend { variable, .. } = pattern
                && entry_types.get(variable) != VariableType::UNDEF
            {
                return false;
            }
            check(inner)
                && can_lift_expression(
                    expression,
                    &infer_query_expression_types(inner, input_types.clone()),
                    entry_types,
                )
        }
        QueryExpression::Group {
            inner,
            variables,
            aggregates,
        } => {
            // Only repeat a join if we compared its cost with and without the group key.
            let scan = if let QueryExpression::Filter { inner: scan, .. } = inner.as_ref() {
                scan
            } else {
                inner
            };
            if !allow_group_join && !matches!(scan.as_ref(), QueryExpression::QuadPattern { .. }) {
                return false;
            }
            // Only keys already bound by the input can select whole groups.
            // Filling an unbound key could merge two groups.
            let inner_types = infer_query_expression_types(inner, input_types.clone());
            if entry_types
                .iter()
                .any(|(v, _)| !variables.contains(v) || inner_types.get(v).undef)
            {
                return false;
            }
            for (variable, aggregate) in aggregates {
                if entry_types.get(variable) != VariableType::UNDEF {
                    return false;
                }
                if let AggregateExpression::FunctionCall { name, expr, .. } = aggregate
                    && (![
                        sparql::AGG_COUNT,
                        sparql::AGG_SUM,
                        sparql::AGG_MIN,
                        sparql::AGG_MAX,
                        sparql::AGG_AVG,
                        sparql::AGG_SAMPLE,
                        sparql::AGG_GROUP_CONCAT,
                    ]
                    .contains(name)
                        || !can_lift_expression(expr, &inner_types, entry_types))
                {
                    return false;
                }
            }
            check(inner)
        }
        _ => false,
    }
}

fn is_for_loop_join_candidate(query_expression: &QueryExpression) -> bool {
    if let QueryExpression::Project { inner, .. } = query_expression {
        // A single scan needs no new join order when a key becomes bound.
        return matches!(inner.as_ref(), QueryExpression::Join { .. });
    }
    !matches!(
        query_expression,
        QueryExpression::QuadPattern { .. }
            | QueryExpression::Path { .. }
            | QueryExpression::Values { .. }
            | QueryExpression::Join { .. }
            | QueryExpression::Minus { .. }
            | QueryExpression::Service { .. }
            | QueryExpression::OrderBy { .. }
            | QueryExpression::Distinct { .. }
            | QueryExpression::Reduced { .. }
            | QueryExpression::Slice { .. }
            | QueryExpression::Group { .. }
    )
}

fn has_for_loop_join_candidate(query_expression: &QueryExpression) -> bool {
    match query_expression {
        QueryExpression::QuadPattern { .. }
        | QueryExpression::Path { .. }
        | QueryExpression::Values { .. }
        | QueryExpression::Service { .. } => false,
        QueryExpression::Join { left, right, .. } => [left, right].into_iter().any(|operand| {
            is_for_loop_join_candidate(operand) || has_for_loop_join_candidate(operand)
        }),
        QueryExpression::LeftJoin { left, right, .. }
        | QueryExpression::Minus { left, right, .. } => {
            has_for_loop_join_candidate(left) || has_for_loop_join_candidate(right)
        }
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, right } => {
            has_for_loop_join_candidate(left) || has_for_loop_join_candidate(right)
        }
        QueryExpression::Union { inner } => inner.iter().any(has_for_loop_join_candidate),
        QueryExpression::Graph { inner, .. }
        | QueryExpression::Filter { inner, .. }
        | QueryExpression::Extend { inner, .. }
        | QueryExpression::OrderBy { inner, .. }
        | QueryExpression::Distinct { inner }
        | QueryExpression::Reduced { inner }
        | QueryExpression::Slice { inner, .. }
        | QueryExpression::Project { inner, .. }
        | QueryExpression::Group { inner, .. } => has_for_loop_join_candidate(inner),
    }
}

// Even with incomplete statistics, compare repeated traversals with computing
// the closure once. For paths that can match zero edges, an unbound traversal
// may have to enumerate every node in the graph, so prefer a safe lookup.
fn needs_lookup_cost_check(
    left_plan: &QueryExpression,
    left: Estimate,
    mut right: &QueryExpression,
) -> bool {
    if let QueryExpression::Project { .. } = right {
        return left.is_data_based;
    }
    // Without statistics, fan-out estimates compound across joins and can
    // make a selective input look larger than a full scan of the path.
    if !left.is_data_based && !matches!(left_plan, QueryExpression::QuadPattern { .. }) {
        return false;
    }
    while let QueryExpression::Graph { inner, .. } | QueryExpression::Filter { inner, .. } = right {
        right = inner;
    }
    matches!(right, QueryExpression::Path { path, .. } if !can_path_match_zero_length(path))
}

fn is_path_fit_for_for_loop_join(
    subject: &TermPattern,
    path: &PropertyPathExpression,
    object: &TermPattern,
    entry: ForLoopInput<'_>,
) -> bool {
    // A fully bound path is an existence check. Sequences and negated
    // property sets can return the same endpoints more than once.
    if let PropertyPathExpression::Inv(inner) = path {
        return is_path_fit_for_for_loop_join(object, inner, subject, entry);
    }
    if matches!(
        path,
        PropertyPathExpression::Seq(..) | PropertyPathExpression::Nps(_)
    ) {
        return false;
    }
    // With two variables, a zero-length path only matches nodes of the active
    // graph. Starting from an arbitrary binding could add an identity pair.
    if let (TermPattern::Variable(subject), TermPattern::Variable(object)) = (subject, object)
        && can_path_match_zero_length(path)
    {
        let unbound_or_node = |v| {
            entry.types.get(v) == VariableType::UNDEF
                || entry
                    .left
                    .is_some_and(|left| binds_graph_node(left, v, entry.graph_name))
        };
        unbound_or_node(subject) && unbound_or_node(object)
    } else {
        true
    }
}

/// Does every solution bind this variable as a subject or object in the
/// graph of the path? A predicate or graph name alone is not a graph node.
fn binds_graph_node(
    pattern: &QueryExpression,
    variable: &Variable,
    graph_name: Option<&NamedNodePattern>,
) -> bool {
    let check = |inner| binds_graph_node(inner, variable, graph_name);
    match pattern {
        QueryExpression::QuadPattern {
            subject,
            object,
            graph_name: graph,
            ..
        } => {
            graph.as_ref() == graph_name
                && !matches!(graph_name, Some(NamedNodePattern::Variable(_)))
                && [subject, object]
                    .into_iter()
                    .any(|term| matches!(term, TermPattern::Variable(v) if v == variable))
        }
        QueryExpression::Join { left, right, .. } => check(left) || check(right),
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, right } => check(left) || check(right),
        QueryExpression::LeftJoin { left, .. } | QueryExpression::Minus { left, .. } => check(left),
        QueryExpression::Filter { inner, .. }
        | QueryExpression::OrderBy { inner, .. }
        | QueryExpression::Distinct { inner }
        | QueryExpression::Reduced { inner }
        | QueryExpression::Slice { inner, .. } => check(inner),
        QueryExpression::Extend {
            inner,
            variable: bound,
            ..
        } => bound != variable && check(inner),
        QueryExpression::Project { inner, variables } => {
            variables.contains(variable) && check(inner)
        }
        QueryExpression::Union { inner } => inner.iter().all(check),
        QueryExpression::Path { .. }
        | QueryExpression::Graph { .. }
        | QueryExpression::Values { .. }
        | QueryExpression::Group { .. }
        | QueryExpression::Service { .. } => false,
    }
}

fn can_path_match_zero_length(path: &PropertyPathExpression) -> bool {
    match path {
        PropertyPathExpression::Link(_) | PropertyPathExpression::Nps(_) => false,
        PropertyPathExpression::Inv(path) | PropertyPathExpression::OneOrMorePath(path) => {
            can_path_match_zero_length(path)
        }
        PropertyPathExpression::Seq(left, right) => {
            can_path_match_zero_length(left) && can_path_match_zero_length(right)
        }
        PropertyPathExpression::Alt(left, right) => {
            can_path_match_zero_length(left) || can_path_match_zero_length(right)
        }
        PropertyPathExpression::ZeroOrMorePath(_) | PropertyPathExpression::ZeroOrOnePath(_) => {
            true
        }
    }
}

/// Find a join input that provides all variables needed by both the BIND and its filters.
fn bind_input<'a>(
    inner: &'a mut QueryExpression,
    variable: &Variable,
    expression: &Expression,
    filters: &[Expression],
    input_types: &VariableTypes,
) -> Option<&'a mut QueryExpression> {
    let empty = VariableTypes::default();
    if input_types.get(variable) != VariableType::UNDEF
        || !can_lift_expression(expression, input_types, &empty)
        || !filters
            .iter()
            .all(|f| can_lift_expression(f, input_types, &empty))
        || uses_variable(inner, variable)
    {
        return None;
    }
    let mut inputs = expression.used_variables();
    for filter in filters {
        filter.lookup_used_variables(&mut |v| {
            if v != variable {
                inputs.insert(v);
            }
        });
    }
    if filters.is_empty() && inputs.iter().all(|v| !input_types.get(v).undef) {
        // No input from either side of the join.
        return None;
    }
    let has_inputs = |pattern: &QueryExpression| {
        let types = infer_query_expression_types(pattern, input_types.clone());
        inputs.iter().all(|v| !types.get(v).undef)
    };
    // Only the left side of a for-loop join or OPTIONAL can supply the
    // binding for every output row.
    match inner {
        QueryExpression::Join { left, .. } | QueryExpression::LeftJoin { left, .. }
            if has_inputs(left) =>
        {
            Some(left)
        }
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, .. } if has_inputs(left) => Some(left),
        QueryExpression::Join { right, .. } if has_inputs(right) => Some(right),
        _ => None,
    }
}

fn uses_variable(pattern: &QueryExpression, variable: &Variable) -> bool {
    let mut used = false;
    pattern.lookup_used_variables(&mut |v| used |= v == variable);
    used
}

fn can_push_filter(
    filter: &Expression,
    input: &QueryExpression,
    types: &VariableTypes,
    other: &QueryExpression,
) -> bool {
    let variables = filter.used_variables();
    if variables.iter().all(|v| !types.get(v).undef) {
        return true;
    }
    // A failed BIND leaves its target unbound. It stays unbound after the
    // join if the other operand cannot supply a value for it.
    let QueryExpression::Extend { variable, .. } = input else {
        return false;
    };
    variables
        .iter()
        .all(|v| *v == variable || !types.get(v).undef)
        && !uses_variable(other, variable)
        && can_lift_expression(filter, types, &VariableTypes::default())
}

fn are_all_expression_variables_bound(
    expression: &Expression,
    variable_types: &VariableTypes,
) -> bool {
    expression
        .used_variables()
        .into_iter()
        .all(|v| !variable_types.get(v).undef)
}

fn are_no_expression_variables_bound(
    expression: &Expression,
    variable_types: &VariableTypes,
) -> bool {
    expression
        .used_variables()
        .into_iter()
        .all(|v| variable_types.get(v) == VariableType::UNDEF)
}

fn is_expression_fit_for_for_loop_join(
    expression: &Expression,
    input_types: &VariableTypes,
    entry: ForLoopInput<'_>,
) -> bool {
    match expression {
        Expression::NamedNode(_) | Expression::Literal(_) => true,
        Expression::Variable(v) | Expression::Bound(v) => {
            !input_types.get(v).undef || entry.types.get(v) == VariableType::UNDEF
        }
        Expression::Or(inner)
        | Expression::And(inner)
        | Expression::Coalesce(inner)
        | Expression::FunctionCall(_, inner) => inner
            .iter()
            .all(|e| is_expression_fit_for_for_loop_join(e, input_types, entry)),
        Expression::If(a, b, c) => {
            is_expression_fit_for_for_loop_join(a, input_types, entry)
                && is_expression_fit_for_for_loop_join(b, input_types, entry)
                && is_expression_fit_for_for_loop_join(c, input_types, entry)
        }
        Expression::Exists(inner) => is_fit_for_for_loop_join(inner, input_types, entry),
    }
}

/// Collect every occurrence before renaming so we can decline the entire rewrite
/// if we encounter a different scope or an operator such as OPTIONAL.
fn collect_bgp_variables<'a>(
    pattern: &'a mut QueryExpression,
    variables: &mut Vec<&'a mut Variable>,
) -> bool {
    if let QueryExpression::Join { left, right, .. } = pattern {
        return collect_bgp_variables(left, variables) && collect_bgp_variables(right, variables);
    }
    let QueryExpression::QuadPattern {
        subject,
        predicate,
        object,
        graph_name: None,
    } = pattern
    else {
        return false;
    };
    for term in [subject, object] {
        // A new binding could produce an invalid triple term during an index lookup.
        #[cfg(feature = "sparql-12")]
        if let TermPattern::Triple(_) = term {
            return false;
        }
        if let TermPattern::Variable(v) = term {
            variables.push(v);
        }
    }
    if let NamedNodePattern::Variable(v) = predicate {
        variables.push(v);
    }
    true
}

/// Only top-level conjuncts must hold for every solution.
fn remove_conjuncts(expression: &mut Expression, mut remove: impl FnMut(&Expression) -> bool) {
    if let Expression::And(filters) = expression {
        filters.retain(|filter| !remove(filter));
        if filters.is_empty() {
            *expression = true.into();
        }
    } else if remove(expression) {
        *expression = true.into();
    }
}

/// Only add a VALUES table if a mandatory scan can use its bindings.
fn has_iri_lookup(pattern: &QueryExpression, variable: &Variable) -> bool {
    let mut pending = vec![pattern];
    let mut class_lookup = false;
    let mut star_subject = None;
    let mut is_star = true;
    while let Some(pattern) = pending.pop() {
        match pattern {
            QueryExpression::Join { left, right, .. } => {
                pending.extend([left.as_ref(), right.as_ref()])
            }
            QueryExpression::LeftJoin { left, .. } => pending.push(left),
            QueryExpression::Extend { inner, .. } => pending.push(inner),
            QueryExpression::Graph { inner, graph_name } => {
                if matches!(graph_name, NamedNodePattern::Variable(v) if v == variable) {
                    return true;
                }
                pending.push(inner);
            }
            QueryExpression::QuadPattern {
                subject,
                predicate,
                object,
                ..
            } => {
                if matches!(subject, TermPattern::Variable(v) if v == variable)
                    || matches!(predicate, NamedNodePattern::Variable(v) if v == variable)
                {
                    return true;
                }
                if matches!(object, TermPattern::Variable(v) if v == variable) {
                    if !matches!(predicate, NamedNodePattern::NamedNode(p) if *p == rdf::TYPE) {
                        return true;
                    }
                    class_lookup = true;
                }
                if !matches!(object, TermPattern::Variable(_))
                    || *star_subject.get_or_insert(subject) != subject
                {
                    is_star = false;
                }
            }
            _ => is_star = false,
        }
    }
    // Class sizes vary widely. Avoid driving a chain of joins or repeating a
    // more selective constant lookup for each class in the list.
    class_lookup && is_star
}

/// An IN list of IRIs normalizes to a disjunction of sameTerm comparisons.
/// Keep literals out: value equality need not imply term identity.
fn iri_disjunction(expression: &Expression) -> Option<(&Variable, BTreeSet<NamedNode>)> {
    let Expression::Or(disjuncts) = expression else {
        return None;
    };
    let mut variable = None;
    // Repeated IRIs must not multiply solutions in the VALUES join.
    let mut iris = BTreeSet::new();
    for disjunct in disjuncts {
        let Expression::FunctionCall(name, args) = disjunct else {
            return None;
        };
        let ([Expression::Variable(v), Expression::NamedNode(iri)]
        | [Expression::NamedNode(iri), Expression::Variable(v)]) = args.as_slice()
        else {
            return None;
        };
        if *name != sparql::SAME_TERM || variable.is_some_and(|previous| previous != v) {
            return None;
        }
        variable = Some(v);
        iris.insert(iri.clone());
    }
    Some((variable?, iris))
}

fn has_common_variables(
    left: &VariableTypes,
    right: &VariableTypes,
    input_types: &VariableTypes,
) -> bool {
    join_keys(left, right, input_types).next().is_some()
}

fn join_key_variables(
    left: &VariableTypes,
    right: &VariableTypes,
    input_types: &VariableTypes,
) -> Vec<Variable> {
    join_keys(left, right, input_types).cloned().collect()
}

fn join_keys<'a>(
    left: &'a VariableTypes,
    right: &'a VariableTypes,
    input_types: &'a VariableTypes,
) -> impl Iterator<Item = &'a Variable> {
    left.iter()
        .filter(|(variable, left_type)| {
            !left_type.undef && !right.get(variable).undef && input_types.get(variable).undef
        })
        .map(|(variable, _)| variable)
}

/// Estimated output rows and evaluation work for one invocation of a plan.
#[derive(Clone, Copy)]
struct Estimate {
    rows: u64,
    cost: u64,
    // Input sizes are based on data, with estimates for any cardinality reductions.
    is_data_based: bool,
}

impl Estimate {
    fn scan(rows: u64) -> Self {
        Self {
            rows,
            cost: rows,
            is_data_based: false,
        }
    }

    // Read the right input once, build a hash table and probe it.
    fn hash_cost(self, left_rows: u64) -> u64 {
        self.cost
            .saturating_add(self.rows)
            .saturating_add(left_rows)
    }

    fn for_loop_cost(self, left_rows: u64) -> u64 {
        // One index seek per left row, in units of the cost of reading one row.
        left_rows.saturating_mul(self.cost.saturating_add(1))
    }

    fn cheaper_for_loop(self, left_rows: u64, left_is_values: bool, bound: Self) -> Option<u64> {
        let cost = bound.for_loop_cost(left_rows);
        ((bound.rows < self.rows || left_rows <= 1 || left_is_values)
            && cost <= self.hash_cost(left_rows))
        .then_some(cost)
    }

    fn join(
        self,
        hash: Self,
        key_count: usize,
        bound: Option<Self>,
        left_is_values: bool,
    ) -> Option<(Self, bool)> {
        if let Some(bound) = bound {
            if !bound.is_data_based {
                return None;
            }
            if let Some(cost) = hash.cheaper_for_loop(self.rows, left_is_values, bound) {
                return Some((
                    Self {
                        rows: self.rows.saturating_mul(bound.rows),
                        cost: self.cost.saturating_add(cost),
                        is_data_based: !left_is_values,
                    },
                    true,
                ));
            }
        }
        Some((self.hash_join(hash, key_count), false))
    }

    fn hash_join(self, right: Self, key_count: usize) -> Self {
        Self {
            rows: if self.is_data_based && right.is_data_based {
                self.rows
                    .saturating_mul(right.rows)
                    .div_ceil(hash_join_divisor(key_count))
            } else {
                hash_join_rows(self.rows, right.rows, key_count)
            },
            is_data_based: self.is_data_based && right.is_data_based,
            cost: self.cost.saturating_add(right.hash_cost(self.rows)),
        }
    }
}

// Legacy cardinality heuristic for ranking candidates when dataset statistics are absent.
fn hash_join_rows(left: u64, right: u64, key_count: usize) -> u64 {
    left.saturating_mul(right) / hash_join_divisor(key_count)
}

fn hash_join_divisor(key_count: usize) -> u64 {
    1_000_u64.saturating_pow(key_count.try_into().unwrap())
}

fn estimate(
    expression: &QueryExpression,
    input_types: &VariableTypes,
    statistics: &(impl Statistics + ?Sized),
) -> Estimate {
    estimate_plan::<false>(
        expression,
        input_types,
        statistics,
        Some(&GraphName::DefaultGraph),
    )
}

// The shape-based estimator for an OPTIONAL historically counts its right side
// with its output variables bound. In this mode each child is visited once.
fn heuristic_optional_matches(right: &QueryExpression, input_types: &VariableTypes) -> u64 {
    let bound = infer_query_expression_types(right, input_types.clone());
    estimate_plan::<true>(right, &bound, &NoStatistics, None).rows
}

fn estimate_plan<const HEURISTIC_ROWS_ONLY: bool>(
    expression: &QueryExpression,
    input_types: &VariableTypes,
    statistics: &(impl Statistics + ?Sized),
    active_graph: Option<&GraphName>,
) -> Estimate {
    let child = |p: &QueryExpression, types: &VariableTypes| {
        estimate_plan::<HEURISTIC_ROWS_ONLY>(p, types, statistics, active_graph)
    };
    match expression {
        QueryExpression::Values { bindings, .. } => Estimate {
            is_data_based: true,
            ..Estimate::scan(bindings.len().try_into().unwrap())
        },
        QueryExpression::QuadPattern {
            subject,
            predicate,
            object,
            graph_name,
        } => {
            if let Some(size) = estimate_quad_pattern_size_from_statistics(
                subject,
                predicate,
                object,
                graph_name.as_ref(),
                input_types,
                statistics,
            ) {
                return Estimate {
                    is_data_based: true,
                    ..Estimate::scan(size)
                };
            }
            let mut size = estimate_triple_pattern_size(
                is_term_pattern_bound(subject, input_types),
                is_named_node_pattern_bound(predicate, input_types),
                is_term_pattern_bound(object, input_types),
            );
            if let NamedNodePattern::NamedNode(predicate) = predicate
                && *predicate == rdf::TYPE
            {
                size = size.saturating_add(1);
            }
            if let Some(graph_name) = graph_name
                && !is_named_node_pattern_bound(graph_name, input_types)
            {
                size = size.saturating_mul(100);
            }
            Estimate::scan(size)
        }
        QueryExpression::Path {
            subject,
            path,
            object,
            ..
        } => {
            let start_bound = is_term_pattern_bound(subject, input_types);
            let end_bound = is_term_pattern_bound(object, input_types);
            let mut rows = estimate_path_size(start_bound, path, end_bound);
            // Each pair in p+ starts at a subject of p and ends at an object
            // of p. Apply the same bound to a lookup and to the full closure,
            // counting only one possible value for a bound endpoint.
            if let PropertyPathExpression::OneOrMorePath(inner) = path
                && let PropertyPathExpression::Link(predicate) = inner.as_ref()
            {
                let subjects = if start_bound {
                    Some(1)
                } else {
                    statistics
                        .distinct_subject_count(Some(predicate), active_graph)
                        .value()
                };
                let objects = if end_bound {
                    Some(1)
                } else {
                    statistics
                        .distinct_object_count(Some(predicate), active_graph)
                        .value()
                };
                if let (Some(subjects), Some(objects)) = (subjects, objects) {
                    rows = rows.min(subjects.saturating_mul(objects).max(1));
                }
            }
            Estimate::scan(rows)
        }
        QueryExpression::Graph { graph_name, inner } => {
            let graph = if let NamedNodePattern::NamedNode(name) = graph_name {
                Some(GraphName::from(name.clone()))
            } else {
                None
            };
            let inner = estimate_plan::<HEURISTIC_ROWS_ONLY>(
                inner,
                input_types,
                statistics,
                graph.as_ref(),
            );
            let graphs = if is_named_node_pattern_bound(graph_name, input_types) {
                1
            } else {
                100
            };
            Estimate {
                rows: inner.rows.saturating_mul(graphs),
                cost: inner.cost.saturating_mul(graphs),
                is_data_based: inner.is_data_based
                    && is_named_node_pattern_bound(graph_name, input_types),
            }
        }
        QueryExpression::Join {
            left,
            right,
            algorithm: JoinAlgorithm::HashBuildLeftProbeRight { keys },
        } => child(left, input_types).hash_join(child(right, input_types), keys.len()),
        QueryExpression::LeftJoin {
            left,
            right,
            algorithm: LeftJoinAlgorithm::HashBuildRightProbeLeft { keys },
            ..
        } => {
            let left_estimate = child(left, input_types);
            if HEURISTIC_ROWS_ONLY {
                let rows = heuristic_optional_matches(right, input_types);
                return Estimate::scan(left_estimate.rows.max(hash_join_rows(
                    left_estimate.rows,
                    rows,
                    keys.len(),
                )));
            }
            let right_estimate = child(right, input_types);
            let join = left_estimate.hash_join(right_estimate, keys.len());
            let rows = if !join.is_data_based {
                hash_join_rows(
                    left_estimate.rows,
                    heuristic_optional_matches(right, input_types),
                    keys.len(),
                )
            } else if right_estimate.is_data_based
                && matches!(right.as_ref(), QueryExpression::QuadPattern { .. })
            {
                let left_types = infer_query_expression_types(left, input_types.clone());
                let bound = child(right, &left_types);
                if bound.is_data_based {
                    left_estimate.rows.saturating_mul(bound.rows)
                } else {
                    join.rows
                }
            } else {
                join.rows
            };
            Estimate {
                rows: rows.max(left_estimate.rows),
                ..join
            }
        }
        #[cfg(feature = "sep-0006")]
        QueryExpression::Lateral { left, right } => {
            let has_known_bindings = matches!(left.as_ref(), QueryExpression::Values { .. });
            let left_types = infer_query_expression_types(left, input_types.clone());
            let left = child(left, input_types);
            let bound = match right.as_ref() {
                QueryExpression::LeftJoin {
                    left: optional_left,
                    right,
                    ..
                } if !HEURISTIC_ROWS_ONLY && optional_left.is_empty_singleton() => {
                    let inner = child(right, &left_types);
                    let rows = if left.is_data_based && inner.is_data_based {
                        inner.rows
                    } else {
                        heuristic_optional_matches(right, &left_types)
                    };
                    Estimate {
                        rows: rows.max(1),
                        ..inner
                    }
                }
                _ => child(right, &left_types),
            };
            Estimate {
                rows: left.rows.saturating_mul(bound.rows),
                cost: left.cost.saturating_add(bound.for_loop_cost(left.rows)),
                // A VALUES table can select rare terms. The average lookup size
                // for a bound variable does not describe this distribution.
                is_data_based: left.is_data_based && bound.is_data_based && !has_known_bindings,
            }
        }
        QueryExpression::Union { inner } => inner
            .iter()
            .map(|operand| child(operand, input_types))
            .fold(
                Estimate {
                    is_data_based: true,
                    ..Estimate::scan(0)
                },
                |a, b| Estimate {
                    rows: a.rows.saturating_add(b.rows),
                    cost: a.cost.saturating_add(b.cost),
                    is_data_based: a.is_data_based && b.is_data_based,
                },
            ),
        QueryExpression::Minus { left, right, .. } => {
            let left = child(left, input_types);
            let right = child(right, input_types);
            Estimate {
                rows: left.rows,
                cost: left.cost.saturating_add(right.hash_cost(left.rows)),
                is_data_based: left.is_data_based && right.is_data_based,
            }
        }
        QueryExpression::Filter {
            inner,
            expression: filter,
        } => {
            let inner = child(inner, input_types);
            Estimate {
                rows: estimate_filtered_rows(inner.rows, filter),
                ..inner
            }
        }
        QueryExpression::Group { inner, .. }
        | QueryExpression::Distinct { inner }
        | QueryExpression::Reduced { inner } => Estimate {
            // Their output cardinality is not estimated yet. The input row
            // count can greatly overestimate the number of subsequent lookups.
            is_data_based: false,
            ..child(inner, input_types)
        },
        QueryExpression::Project { inner, variables } => {
            child(inner, &input_types.restricted_to(variables))
        }
        QueryExpression::Extend { inner, .. } | QueryExpression::OrderBy { inner, .. } => {
            child(inner, input_types)
        }
        QueryExpression::Service { inner, .. } => {
            estimate_plan::<HEURISTIC_ROWS_ONLY>(inner, input_types, &NoStatistics, None)
        }
        QueryExpression::Slice {
            inner,
            offset,
            limit,
        } => {
            let inner = child(inner, input_types);
            let rows = inner.rows.saturating_sub(*offset);
            Estimate {
                rows: limit.map_or(rows, |limit| rows.min(limit)),
                ..inner
            }
        }
    }
}

/// Default selectivities assume independent conditions. They affect estimates,
/// never whether a filter or its input is evaluated.
fn filter_selectivity(expression: &Expression) -> f64 {
    match expression {
        Expression::And(inner) => inner.iter().map(filter_selectivity).product(),
        Expression::Or(inner) => {
            1. - inner
                .iter()
                .map(|e| 1. - filter_selectivity(e))
                .product::<f64>()
        }
        Expression::FunctionCall(name, args) => {
            if *name == sparql::LOGICAL_NOT {
                if let [arg] = args.as_slice() {
                    return 1. - filter_selectivity(arg);
                }
            } else if *name == sparql::SAME_TERM || *name == sparql::EQUALS {
                return if args.iter().any(
                    |arg| matches!(arg, Expression::FunctionCall(name, _) if *name == sparql::LANG),
                ) {
                    0.25
                } else {
                    0.1
                };
            } else if *name == sparql::NOT_EQUALS {
                return 0.9;
            } else if [
                sparql::GREATER_THAN,
                sparql::GREATER_THAN_OR_EQUAL,
                sparql::LESS_THAN,
                sparql::LESS_THAN_OR_EQUAL,
            ]
            .contains(name)
            {
                return 0.33;
            } else if [
                sparql::STRSTARTS,
                sparql::STRENDS,
                sparql::CONTAINS,
                sparql::REGEX,
                sparql::LANG_MATCHES,
            ]
            .contains(name)
            {
                return 0.25;
            }
            0.5
        }
        _ => expression
            .effective_boolean_value()
            .map_or(0.5, |value| if value { 1. } else { 0. }),
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Cardinalities are approximate; selectivities are between zero and one"
)]
fn estimate_filtered_rows(rows: u64, expression: &Expression) -> u64 {
    // Round up and keep a positive estimate for a nonempty input. Guessed
    // selectivity, including underflow in a long conjunction, must not hide work.
    rows.min(((rows as f64 * filter_selectivity(expression)).ceil() as u64).max(1))
}

fn hash_join(
    left: QueryExpression,
    left_size: u64,
    right: QueryExpression,
    right_size: u64,
    keys: Vec<Variable>,
) -> QueryExpression {
    let (build, probe) = if left_size <= right_size {
        (left, right)
    } else {
        (right, left)
    };
    QueryExpression::join(
        build,
        probe,
        JoinAlgorithm::HashBuildLeftProbeRight { keys },
    )
}

fn estimate_quad_pattern_size_from_statistics(
    subject: &TermPattern,
    predicate: &NamedNodePattern,
    object: &TermPattern,
    graph_name: Option<&NamedNodePattern>,
    input_types: &VariableTypes,
    statistics: &(impl Statistics + ?Sized),
) -> Option<u64> {
    let subject_constant = term_pattern_constant(subject);
    let predicate_constant = if let NamedNodePattern::NamedNode(predicate) = predicate {
        Some(predicate)
    } else {
        None
    };
    let object_constant = term_pattern_constant(object);
    let graph_name_constant = match graph_name {
        None => Some(GraphName::DefaultGraph),
        Some(NamedNodePattern::NamedNode(graph_name)) => Some(graph_name.clone().into()),
        Some(NamedNodePattern::Variable(_)) => None,
    };
    let mut size = statistics
        .quad_count(
            subject_constant.as_ref(),
            predicate_constant,
            object_constant.as_ref(),
            graph_name_constant.as_ref(),
        )
        .value()?;
    if matches!(graph_name, Some(NamedNodePattern::Variable(v)) if !input_types.get(v).undef) {
        size = size.div_ceil(statistics.named_graph_count().value()?.max(1));
    }
    if matches!(predicate, NamedNodePattern::Variable(v) if !input_types.get(v).undef) {
        size = size.div_ceil(
            statistics
                .distinct_predicate_count(graph_name_constant.as_ref())
                .value()?
                .max(1),
        );
    }
    if subject_constant.is_none() && is_term_pattern_bound(subject, input_types) {
        size = size.div_ceil(
            statistics
                .distinct_subject_count(predicate_constant, graph_name_constant.as_ref())
                .value()?
                .max(1),
        );
    }
    if object_constant.is_none() && is_term_pattern_bound(object, input_types) {
        size = size.div_ceil(
            statistics
                .distinct_object_count(predicate_constant, graph_name_constant.as_ref())
                .value()?
                .max(1),
        );
    }
    Some(size.max(1))
}

fn term_pattern_constant(pattern: &TermPattern) -> Option<Term> {
    match pattern {
        TermPattern::NamedNode(term) => Some(term.clone().into()),
        TermPattern::Literal(term) => Some(term.clone().into()),
        TermPattern::Variable(_) => None,
        #[cfg(feature = "sparql-12")]
        TermPattern::Triple(_) => None,
    }
}

fn estimate_triple_pattern_size(
    subject_bound: bool,
    predicate_bound: bool,
    object_bound: bool,
) -> u64 {
    match (subject_bound, predicate_bound, object_bound) {
        (true, true, true) => 1,
        (true, true, false) => 10,
        (true, false, true) => 2,
        (false, true, true) => 1_000,
        (true, false, false) => 100,
        (false, false, false) => 1_000_000_000,
        (false, true, false) => 1_000_000,
        (false, false, true) => 10_000,
    }
}

fn estimate_path_size(start_bound: bool, path: &PropertyPathExpression, end_bound: bool) -> u64 {
    match path {
        PropertyPathExpression::Link(_) => {
            estimate_triple_pattern_size(start_bound, true, end_bound)
        }
        PropertyPathExpression::Inv(p) => estimate_path_size(end_bound, p, start_bound),
        PropertyPathExpression::Seq(a, b) => {
            // We do a for loop join in the best direction
            min(
                estimate_path_size(start_bound, a, false)
                    .saturating_mul(estimate_path_size(true, b, end_bound)),
                estimate_path_size(start_bound, a, true)
                    .saturating_mul(estimate_path_size(false, b, end_bound)),
            )
        }
        PropertyPathExpression::Alt(a, b) => estimate_path_size(start_bound, a, end_bound)
            .saturating_add(estimate_path_size(start_bound, b, end_bound)),
        PropertyPathExpression::ZeroOrMorePath(p) => {
            if start_bound && end_bound {
                1
            } else if start_bound || end_bound {
                estimate_path_size(start_bound, p, end_bound).saturating_mul(1000)
            } else {
                1_000_000_000
            }
        }
        PropertyPathExpression::OneOrMorePath(p) => {
            if start_bound && end_bound {
                1
            } else {
                estimate_path_size(start_bound, p, end_bound).saturating_mul(1000)
            }
        }
        PropertyPathExpression::ZeroOrOnePath(p) => {
            if start_bound && end_bound {
                1
            } else if start_bound || end_bound {
                estimate_path_size(start_bound, p, end_bound)
            } else {
                1_000_000_000
            }
        }
        PropertyPathExpression::Nps(_) => {
            estimate_triple_pattern_size(start_bound, false, end_bound)
        }
    }
}

fn is_term_pattern_bound(pattern: &TermPattern, input_types: &VariableTypes) -> bool {
    match pattern {
        TermPattern::NamedNode(_) | TermPattern::Literal(_) => true,
        TermPattern::Variable(v) => !input_types.get(v).undef,
        #[cfg(feature = "sparql-12")]
        TermPattern::Triple(t) => {
            is_term_pattern_bound(&t.subject, input_types)
                && is_named_node_pattern_bound(&t.predicate, input_types)
                && is_term_pattern_bound(&t.object, input_types)
        }
    }
}

fn is_named_node_pattern_bound(pattern: &NamedNodePattern, input_types: &VariableTypes) -> bool {
    match pattern {
        NamedNodePattern::NamedNode(_) => true,
        NamedNodePattern::Variable(v) => !input_types.get(v).undef,
    }
}

fn wrap_in_possible_graph(
    expression: QueryExpression,
    graph_name: Option<NamedNodePattern>,
) -> QueryExpression {
    if let Some(graph_name) = graph_name {
        QueryExpression::graph(expression, graph_name)
    } else {
        expression
    }
}

fn is_simple_bgp(pattern: &QueryExpression) -> bool {
    let triple = |p: &QueryExpression| {
        matches!(
            p,
            QueryExpression::QuadPattern {
                graph_name: None,
                ..
            }
        )
    };
    if let QueryExpression::Join { left, right, .. } = pattern {
        triple(left) && triple(right)
    } else {
        triple(pattern)
    }
}

fn does_contain_exists(expression: &Expression) -> bool {
    match expression {
        Expression::Exists(_) => true,
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => false,
        Expression::Or(e)
        | Expression::And(e)
        | Expression::Coalesce(e)
        | Expression::FunctionCall(_, e) => e.iter().any(does_contain_exists),
        Expression::If(a, b, c) => {
            does_contain_exists(a) || does_contain_exists(b) || does_contain_exists(c)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxrdf::NamedNode;

    fn estimate_slice_size(offset: u64, limit: Option<u64>) -> u64 {
        estimate(
            &QueryExpression::slice(
                QueryExpression::values(Vec::new(), vec![Vec::new(); 5]),
                offset,
                limit,
            ),
            &VariableTypes::default(),
            &NoStatistics,
        )
        .rows
    }

    #[test]
    fn slice_size_applies_offset_before_limit() {
        assert_eq!(estimate_slice_size(2, Some(1)), 1);
        assert_eq!(estimate_slice_size(6, Some(1)), 0);
        assert_eq!(estimate_slice_size(2, None), 3);
    }

    #[test]
    fn quad_pattern_size_accounts_for_graph_variable_binding() {
        let graph = Variable::new_unchecked("g");
        let quad_with_var_graph = QueryExpression::QuadPattern {
            subject: TermPattern::Variable(Variable::new_unchecked("s")),
            predicate: NamedNodePattern::Variable(Variable::new_unchecked("p")),
            object: TermPattern::Variable(Variable::new_unchecked("o")),
            graph_name: Some(NamedNodePattern::Variable(graph.clone())),
        };
        let quad_default_graph = QueryExpression::QuadPattern {
            subject: TermPattern::Variable(Variable::new_unchecked("s")),
            predicate: NamedNodePattern::Variable(Variable::new_unchecked("p")),
            object: TermPattern::Variable(Variable::new_unchecked("o")),
            graph_name: None,
        };
        let quad_named_graph = QueryExpression::QuadPattern {
            subject: TermPattern::Variable(Variable::new_unchecked("s")),
            predicate: NamedNodePattern::Variable(Variable::new_unchecked("p")),
            object: TermPattern::Variable(Variable::new_unchecked("o")),
            graph_name: Some(NamedNodePattern::NamedNode(NamedNode::new_unchecked(
                "urn:g:0",
            ))),
        };

        let unbound_types = VariableTypes::default();
        let bound_types = infer_query_expression_types(
            &QueryExpression::extend(
                QueryExpression::empty_singleton(),
                graph,
                NamedNode::new_unchecked("urn:g:0").into(),
            ),
            VariableTypes::default(),
        );

        let unbound_size = estimate(&quad_with_var_graph, &unbound_types, &NoStatistics).rows;
        let bound_size = estimate(&quad_with_var_graph, &bound_types, &NoStatistics).rows;
        assert_eq!(unbound_size, bound_size * 100);
        assert_eq!(
            estimate(&quad_default_graph, &unbound_types, &NoStatistics).rows,
            bound_size
        );
        assert_eq!(
            estimate(&quad_named_graph, &unbound_types, &NoStatistics).rows,
            bound_size
        );
    }

    #[cfg(feature = "sep-0006")]
    #[test]
    fn missing_lookup_statistics_keep_legacy_join_selection() {
        use crate::Precision;
        use spargebra::{Query, SparqlParser};

        struct Counts;

        impl Statistics for Counts {
            fn quad_count(
                &self,
                _subject: Option<&Term>,
                predicate: Option<&NamedNode>,
                _object: Option<&Term>,
                _graph_name: Option<&GraphName>,
            ) -> Precision<u64> {
                if predicate.is_some_and(|p| p.as_str() == "urn:left") {
                    Precision::Inexact(500)
                } else {
                    Precision::Inexact(1_000)
                }
            }
        }

        // All scans have statistics, but estimating a lookup with ?s bound also
        // requires distinct subject counts, which this provider does not have.
        for sparql in [
            "SELECT * WHERE { ?s <urn:left> ?x . ?s <urn:right> ?y }",
            "SELECT * WHERE { ?s <urn:left> ?x . ?s <urn:right> ?y . ?s <urn:third> ?z }",
            "SELECT * WHERE { ?s <urn:left> ?x OPTIONAL { ?s <urn:right> ?y } }",
        ] {
            let Query::Select(query) = SparqlParser::new().parse_query(sparql).unwrap() else {
                unreachable!()
            };
            let optimized =
                Optimizer::optimize_query_expression_with((&query.expression).into(), &Counts);
            let optimized = if let QueryExpression::Project { inner, .. } = optimized {
                *inner
            } else {
                optimized
            };
            assert!(
                matches!(optimized, QueryExpression::Lateral { .. }),
                "expected indexed lookups for query: {sparql}, got: {optimized:?}"
            );
        }
    }

    #[cfg(feature = "sep-0006")]
    #[test]
    fn optional_with_bound_graph_optimizes_to_lateral() {
        use spargebra::{Query, SparqlParser};

        let optimize = |sparql: &str| {
            let Query::Select(query) = SparqlParser::new().parse_query(sparql).unwrap() else {
                unreachable!()
            };
            let optimized = Optimizer::optimize_query_expression((&query.expression).into());
            if let QueryExpression::Project { inner, .. } = optimized {
                *inner
            } else {
                optimized
            }
        };

        for sparql in [
            "SELECT * WHERE { BIND(<urn:g:0> AS ?g) OPTIONAL { GRAPH ?g { ?s ?p ?o } } }",
            "SELECT * WHERE { VALUES ?g { <urn:g:0> } OPTIONAL { GRAPH ?g { ?s ?p ?o } } }",
            "SELECT * WHERE { BIND(<urn:g:0> AS ?g) OPTIONAL { GRAPH ?g { ?s ?p ?o . ?s <urn:q> ?o2 } } }",
        ] {
            let optimized = optimize(sparql);
            assert!(
                matches!(optimized, QueryExpression::Lateral { .. }),
                "expected Lateral for query: {sparql}, got: {optimized:?}"
            );
        }

        let unbound_graph = "SELECT * WHERE { ?a <urn:p> ?b OPTIONAL { GRAPH ?g { ?s ?p ?o } } }";
        let optimized = optimize(unbound_graph);
        assert!(
            matches!(optimized, QueryExpression::LeftJoin { .. }),
            "expected LeftJoin for unbound graph query, got: {optimized:?}"
        );
    }
}
