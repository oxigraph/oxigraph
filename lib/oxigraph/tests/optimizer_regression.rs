//! Runtime regression guard for the OPTIONAL-on-FK quadratic-scaling bug
//! fixed in 5c7feb9a / 54826e5c.
//!
//! Builds a small store with N persons and M orders per person, then runs the
//! exact query shape that triggered the bug with execution statistics enabled.
//! Inspects the explanation tree and asserts:
//!   1. The OPTIONAL was rewritten to a `ForLoopLeftJoin` (Lateral form).
//!   2. The max `exec_count` across QuadPattern nodes under that
//!      ForLoopLeftJoin stays well below the quadratic floor.
//!
//! With the fix, the inner BGP is reordered so `?order schema:customer ?c`
//! runs first as an indexed FK lookup, yielding ~N * ORDERS_PER_PERSON inner
//! work per node. Without the BGP reorder, the inner BGP would start with
//! `?order a schema:Order` and each outer iteration scans every order,
//! yielding ~N * total_orders inner work — the quadratic regression we want
//! to catch.

#![cfg(test)]
#![expect(clippy::panic, clippy::panic_in_result_fn)]

use oxigraph::model::vocab::rdf;
use oxigraph::model::{GraphName, Literal, NamedNode, Quad};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use serde_json::Value;

const N_PERSONS: usize = 20;
const ORDERS_PER_PERSON: usize = 20;

const QUERY: &str = "
PREFIX schema: <http://schema.org/>
PREFIX ex: <http://example.org/>
SELECT * WHERE {
  ?c a schema:Person ;
     schema:addressCountry ?country ;
     ex:segment ?segment .
  OPTIONAL {
    ?order a schema:Order ;
           schema:customer ?c ;
           schema:totalPrice ?total .
  }
}
";

#[test]
fn optional_on_foreign_key_is_not_quadratic() -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::new()?;
    insert_orders(&store)?;
    check_optional_on_foreign_key(&store)
}

#[test]
#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
fn optional_on_foreign_key_with_disk_statistics() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    {
        let store = Store::open(dir.path())?;
        insert_orders(&store)?;
        store.optimize()?;
    }
    check_optional_on_foreign_key(&Store::open_read_only(dir.path())?)
}

fn insert_orders(store: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let person_type = NamedNode::new("http://schema.org/Person")?;
    let order_type = NamedNode::new("http://schema.org/Order")?;
    let address_country = NamedNode::new("http://schema.org/addressCountry")?;
    let segment = NamedNode::new("http://example.org/segment")?;
    let customer = NamedNode::new("http://schema.org/customer")?;
    let total_price = NamedNode::new("http://schema.org/totalPrice")?;
    let country = Literal::from("FR");
    let seg = Literal::from("retail");

    let persons: Vec<NamedNode> = (0..N_PERSONS)
        .map(|i| NamedNode::new(format!("http://example.org/person/{i}")).unwrap())
        .collect();

    for p in &persons {
        store.insert(Quad::new(
            p.clone(),
            rdf::TYPE,
            person_type.clone(),
            GraphName::DefaultGraph,
        ))?;
        store.insert(Quad::new(
            p.clone(),
            address_country.clone(),
            country.clone(),
            GraphName::DefaultGraph,
        ))?;
        store.insert(Quad::new(
            p.clone(),
            segment.clone(),
            seg.clone(),
            GraphName::DefaultGraph,
        ))?;
    }
    let mut order_idx = 0;
    for p in &persons {
        for _ in 0..ORDERS_PER_PERSON {
            let order = NamedNode::new(format!("http://example.org/order/{order_idx}"))?;
            order_idx += 1;
            let price = Literal::from(format!("{}", 10 + order_idx));
            store.insert(Quad::new(
                order.clone(),
                rdf::TYPE,
                order_type.clone(),
                GraphName::DefaultGraph,
            ))?;
            store.insert(Quad::new(
                order.clone(),
                customer.clone(),
                p.clone(),
                GraphName::DefaultGraph,
            ))?;
            store.insert(Quad::new(
                order.clone(),
                total_price.clone(),
                price,
                GraphName::DefaultGraph,
            ))?;
        }
    }

    Ok(())
}

fn check_optional_on_foreign_key(store: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let total_orders = N_PERSONS * ORDERS_PER_PERSON;
    // Inner BGP, when iterated per outer person via ForLoopLeftJoin, hits
    // ~total_orders work per person if it scans `?order a Order` first
    // (regression), and ~ORDERS_PER_PERSON work per person if it scans
    // `?order schema:customer ?c` first (optimized FK lookup).
    let quadratic_floor = N_PERSONS * total_orders; // regression plan order of magnitude

    let (results, explanation) = SparqlEvaluator::new()
        .parse_query(QUERY)?
        .on_store(store)
        .compute_statistics()
        .explain();
    let QueryResults::Solutions(solutions) = results? else {
        panic!("expected solutions");
    };
    let row_count = solutions.count();
    assert_eq!(row_count, total_orders, "result row count mismatch");

    let mut buf = Vec::new();
    explanation.write_in_json(&mut buf)?;
    let json: Value = serde_json::from_slice(&buf)?;

    let plan = &json["plan"];
    let for_loop = find_label(plan, "ForLoopLeftJoin").unwrap_or_else(|| {
        panic!("expected the OPTIONAL to be rewritten as ForLoopLeftJoin (Lateral); plan was:\n{plan:#}")
    });

    // The inner BGP under the ForLoopLeftJoin is iterated per outer person.
    // With the FK-first reorder, each outer iteration's first inner pattern
    // (`?order schema:customer ?c`) is an indexed lookup yielding
    // ~ORDERS_PER_PERSON, so the max exec_count across the inner triple
    // patterns stays at ~N_PERSONS * ORDERS_PER_PERSON.
    // Regression: if the inner BGP starts with `?order a schema:Order` (or
    // any pattern not constrained by the outer bindings), each outer iteration
    // scans the full order set and exec_count blows up to
    // ~N_PERSONS * total_orders.
    let max_quad_pattern_work = max_quad_pattern_exec_count(for_loop);
    assert!(
        max_quad_pattern_work < (quadratic_floor / 4) as u64,
        "max inner QuadPattern exec_count = {max_quad_pattern_work} is in the quadratic regime (floor = {quadratic_floor}); plan:\n{plan:#}"
    );

    Ok(())
}

fn max_quad_pattern_exec_count(node: &Value) -> u64 {
    let label = node.get("name").and_then(Value::as_str).unwrap_or("");
    let here = if label.starts_with("QuadPattern(") {
        node.get("number of results")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    } else {
        0
    };
    let children = node
        .get("children")
        .and_then(Value::as_array)
        .map_or(0, |c| {
            c.iter().map(max_quad_pattern_exec_count).max().unwrap_or(0)
        });
    here.max(children)
}

fn find_label<'a>(node: &'a Value, needle: &str) -> Option<&'a Value> {
    if node
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|n| n.contains(needle))
    {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|c| find_label(c, needle))
}
