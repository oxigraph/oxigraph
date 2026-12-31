//! Runtime regression guard for the OPTIONAL-on-FK quadratic-scaling bug
//! fixed in 5c7feb9a / 54826e5c.
//!
//! Builds a small store with N persons and M orders per person, then runs the
//! exact query shape that triggered the bug with execution statistics enabled.
//! Checks the OPTIONAL's join algorithm and the number of rows produced by
//! its triple patterns. Scanning every order for every person would produce
//! N * total_orders rows. Both an indexed lookup per person and a single
//! scan for a hash join keep the work proportional to the number of orders.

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
    check_optional_on_foreign_key(&store, "ForLoopLeftJoin")
}

#[test]
fn optional_chain_with_partial_statistics_uses_indexed_lookups()
-> Result<(), Box<dyn std::error::Error>> {
    let store = Store::new()?;
    let selected_reviews = 4_u64;
    let predicates = (0..9)
        .map(|i| NamedNode::new(format!("http://example.org/p{i}")))
        .collect::<Result<Vec<_>, _>>()?;
    let review_for = NamedNode::new("http://example.org/reviewFor")?;
    let selected = NamedNode::new("http://example.org/selected")?;
    let other = NamedNode::new("http://example.org/other")?;
    // The selective anchor has statistics. The other predicates exceed the memory
    // store's statistics limit, as in the BSBM Explore 5,000 review query.
    for i in 0..128 {
        let review = NamedNode::new(format!("http://example.org/review{i}"))?;
        store.insert(Quad::new(
            review.clone(),
            review_for.clone(),
            if i < selected_reviews {
                selected.clone()
            } else {
                other.clone()
            },
            GraphName::DefaultGraph,
        ))?;
        for predicate in &predicates {
            store.insert(Quad::new(
                review.clone(),
                predicate.clone(),
                Literal::from(i),
                GraphName::DefaultGraph,
            ))?;
        }
    }
    let (results, explanation) = SparqlEvaluator::new()
        .parse_query(
            "PREFIX ex: <http://example.org/>
             SELECT * WHERE {
                 ?review ex:reviewFor ex:selected ;
                     ex:p0 ?v0 ; ex:p1 ?v1 ; ex:p2 ?v2 ; ex:p3 ?v3 ; ex:p4 ?v4 .
                 OPTIONAL { ?review ex:p5 ?v5 }
                 OPTIONAL { ?review ex:p6 ?v6 }
                 OPTIONAL { ?review ex:p7 ?v7 }
                 OPTIONAL { ?review ex:p8 ?v8 }
             }",
        )?
        .on_store(&store)
        .compute_statistics()
        .explain();
    let QueryResults::Solutions(solutions) = results? else {
        panic!("expected solutions");
    };
    assert_eq!(
        solutions.collect::<Result<Vec<_>, _>>()?.len(),
        usize::try_from(selected_reviews)?
    );
    let mut buffer = Vec::new();
    explanation.write_in_json(&mut buffer)?;
    let explanation: Value = serde_json::from_slice(&buffer)?;
    assert!(
        max_quad_pattern_exec_count(&explanation["plan"]) <= selected_reviews,
        "OPTIONAL should look up the selected reviews, not scan every rating:\n{explanation:#}"
    );
    Ok(())
}

#[test]
#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
fn bulk_load_provides_join_statistics_without_an_index_scan()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    {
        let store = Store::open(dir.path())?;
        let common = NamedNode::new("urn:common")?;
        let mut loader = store.bulk_loader();
        loader.load_quads((0..1_000).map(|i| {
            Quad::new(
                NamedNode::new_unchecked(format!("urn:s:{i}")),
                common.clone(),
                Literal::from(i),
                GraphName::DefaultGraph,
            )
        }))?;
        loader.load_quads([Quad::new(
            NamedNode::new("urn:s:0")?,
            NamedNode::new("urn:rare")?,
            Literal::from(true),
            GraphName::DefaultGraph,
        )])?;
        loader.commit()?;
    }
    let store = Store::open_read_only(dir.path())?;
    check_pattern_rows(
        &store,
        "SELECT ?s WHERE { ?s <urn:common> ?v . ?s <urn:rare> ?r }",
        1,
    )
}

// For these joins, each pattern can produce at most as many rows as the
// final result, even when counting all repeated lookups together.
#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
fn check_pattern_rows(
    store: &Store,
    query: &str,
    expected_rows: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let (results, explanation) = SparqlEvaluator::new()
        .parse_query(query)?
        .on_store(store)
        .compute_statistics()
        .explain();
    let QueryResults::Solutions(solutions) = results? else {
        panic!("expected solutions");
    };
    assert_eq!(
        solutions.collect::<Result<Vec<_>, _>>()?.len(),
        usize::try_from(expected_rows)?
    );
    let mut buffer = Vec::new();
    explanation.write_in_json(&mut buffer)?;
    let explanation: Value = serde_json::from_slice(&buffer)?;
    let rows = max_quad_pattern_exec_count(&explanation["plan"]);
    assert!(
        (1..=expected_rows).contains(&rows),
        "maximum pattern output was {rows}, expected 1..={expected_rows}\n{explanation:#}"
    );
    Ok(())
}

#[cfg(all(not(target_family = "wasm"), feature = "rocksdb"))]
mod disk_statistics {
    use super::*;
    use oxigraph::model::GraphName::DefaultGraph;

    fn item(i: u32) -> NamedNode {
        NamedNode::new_unchecked(format!("urn:item:{i}"))
    }

    fn serial(i: u32) -> Quad {
        Quad::new(
            item(i),
            NamedNode::new_unchecked("urn:serial"),
            Literal::from(i),
            DefaultGraph,
        )
    }

    #[test]
    fn rare_class_drives_join() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let mut loader = store.bulk_loader();
        // Averaging the two less common classes gives 100 rows for the single prototype.
        loader.load_quads((0..1_000).map(|i| {
            let class = if i == 0 {
                "urn:Prototype"
            } else if i < 200 {
                "urn:Sample"
            } else {
                "urn:Product"
            };
            Quad::new(
                item(i),
                rdf::TYPE,
                NamedNode::new_unchecked(class),
                DefaultGraph,
            )
        }))?;
        loader.load_quads((0..50).map(serial))?;
        loader.commit()?;

        check_pattern_rows(
            &store,
            "SELECT ?id WHERE { ?s a <urn:Prototype> ; <urn:serial> ?id }",
            1,
        )
    }

    fn other_class(i: u32) -> Quad {
        let class = NamedNode::new_unchecked(format!("urn:class:{i}"));
        Quad::new(item(i), rdf::TYPE, class, DefaultGraph)
    }

    fn load_products(
        store: &Store,
        products: u32,
        others: u32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut loader = store.bulk_loader();
        let product = NamedNode::new("urn:Product")?;
        let types =
            (0..products).map(|i| Quad::new(item(i), rdf::TYPE, product.clone(), DefaultGraph));
        loader.load_quads(types.chain((products..products + others).map(other_class)))?;
        loader.load_quads((0..5).map(serial))?;
        loader.commit()?;
        Ok(())
    }

    const PRODUCTS: &str = "SELECT ?id WHERE { ?s a <urn:Product> ; <urn:serial> ?id }";

    #[test]
    fn selective_join_with_many_classes() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        // The average class has about one member, but 100 products share a class.
        load_products(&store, 100, 5_000)?;
        check_pattern_rows(&store, PRODUCTS, 5)
    }

    #[test]
    fn selective_join_after_deleting_other_classes() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        load_products(&store, 400, 600)?;
        check_pattern_rows(&store, PRODUCTS, 5)?;

        // Keep the old versions alive until we have checked the plan with tombstones.
        let snapshot = store.snapshot();
        let mut tx = store.start_transaction()?;
        for i in 400..1_000 {
            tx.remove(&other_class(i));
        }
        tx.commit()?;
        store.flush()?;
        check_pattern_rows(&store, PRODUCTS, 5)?;
        drop(snapshot);
        store.optimize()?;
        check_pattern_rows(&store, PRODUCTS, 5)
    }

    #[test]
    fn optional_with_repeated_keys() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let rack = |i| NamedNode::new_unchecked(format!("urn:rack:{i}"));
        let location = NamedNode::new("urn:rack")?;
        let state = NamedNode::new("urn:state")?;
        let targets = NamedNode::new("urn:targets")?;
        let mut loader = store.bulk_loader();
        // Rack 0 has 200 devices. Each of the other 50 racks has four.
        loader.load_quads((0..400).map(|i| {
            let r = if i < 200 { 0 } else { 1 + (i - 200) / 4 };
            Quad::new(item(i), location.clone(), rack(r), DefaultGraph)
        }))?;
        loader.load_quads((0..32).map(|i| {
            let code = if i < 16 { 0 } else { i };
            Quad::new(item(i), state.clone(), Literal::from(code), DefaultGraph)
        }))?;
        loader.load_quads((0..100).map(|i| {
            let ticket = NamedNode::new_unchecked(format!("urn:ticket:{i}"));
            let r = if i < 8 { 0 } else { i };
            Quad::new(ticket, targets.clone(), rack(r), DefaultGraph)
        }))?;
        loader.load_quads([Quad::new(
            rack(0),
            NamedNode::new("urn:active")?,
            Literal::from(true),
            DefaultGraph,
        )])?;
        loader.commit()?;

        // Only 16 devices have state 0. Scanning the active rack for each
        // ticket produces 8 * 200 intermediate rows for 8 * 16 matches.
        check_pattern_rows(
            &store,
            "SELECT ?ticket ?device WHERE {
                ?rack <urn:active> true .
                ?ticket <urn:targets> ?rack .
                OPTIONAL { ?device <urn:rack> ?rack ; <urn:state> 0 }
            }",
            8 * 16,
        )
    }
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
    check_optional_on_foreign_key(&Store::open_read_only(dir.path())?, "ForLoopLeftJoin")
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

fn check_optional_on_foreign_key(
    store: &Store,
    algorithm: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let total_orders = N_PERSONS * ORDERS_PER_PERSON;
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
    let optional = find_label(plan, algorithm)
        .unwrap_or_else(|| panic!("expected {algorithm} for the OPTIONAL, got:\n{plan:#}"));
    let max_quad_pattern_work = max_quad_pattern_exec_count(optional);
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
