use codspeed_criterion_compat::{Bencher, Criterion, criterion_group, criterion_main};
use oxigraph::io::RdfFormat;
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use std::cell::LazyCell;
use std::fmt::Write;
use std::hint::black_box;
use tempfile::TempDir;

// Each predicate in the join comparison has 512 triples. The :kind triples
// have 512 distinct subjects, while the :dense triples have only eight.
fn load_batch(store: &Store, start: usize) {
    let mut data = String::from("PREFIX : <http://example.org/>\n");
    for i in start..start + 256 {
        let bucket = i % 8;
        writeln!(
            data,
            ":s{i} a :Common ; :peer :t{i} ; :bucket :b{bucket} ; :kind 'item' .
             :s{bucket} :dense {i} .
             :g{} {{ :s{i} :peer :t{i} }}",
            i % 64
        )
        .unwrap();
        if i < 8 {
            writeln!(
                data,
                ":s{i} a :Rare ; :seed :t{i} . :g{i} {{ :s{i} :rarePeer :t{i} }}"
            )
            .unwrap();
        }
        if i < 16 {
            writeln!(data, ":t{i} :chapter :b{bucket} .").unwrap();
        }
        if i < 32 {
            writeln!(data, ":s{i} :reason {i} .").unwrap();
        }
    }
    let mut loader = store.bulk_loader();
    loader
        .load_from_slice(RdfFormat::TriG, data.as_bytes())
        .unwrap();
    loader.commit().unwrap();
}

// Each case gives a name, the expected number of solutions (including duplicates)
// and the query. Keep independent timings even when two cases share a fixture.
const MEMORY: &[(&str, usize, &str)] = &[
    (
        "merged default graph",
        2,
        "SELECT * FROM :g1 FROM :g2 WHERE {
            ?s :peer ?peer . ?s :rarePeer ?seed
        }",
    ),
    (
        "IF graph lookup",
        18,
        "SELECT * WHERE {
            VALUES ?phase { 'before' 'after' }
            BIND(IF(?phase = 'before', :g1, :g2) AS ?g)
            GRAPH ?g { ?s ?p ?o }
        }",
    ),
];

const ROCKSDB: &[(&str, usize, &str)] = &[
    (
        "rare class",
        8,
        "SELECT * WHERE {
            ?s a :Common ; a :Rare ; :peer ?peer
        }",
    ),
    (
        "indexed join",
        512,
        "SELECT * WHERE {
            ?s :peer ?peer . { ?s :kind ?k . BIND(?k AS ?kind) }
        }",
    ),
    (
        "high fanout hash join",
        512,
        "SELECT * WHERE {
            ?s :peer ?peer . { ?s :dense ?n . BIND(?n AS ?number) }
        }",
    ),
    (
        "indexed OPTIONAL misses",
        512,
        "SELECT * WHERE {
            ?s :peer ?t . OPTIONAL { ?t :kind ?k . BIND(?k AS ?kind) }
        }",
    ),
    (
        "high fanout OPTIONAL",
        1016,
        "SELECT * WHERE {
            ?s :peer ?peer . OPTIONAL { ?s :dense ?n . BIND(?n AS ?number) }
        }",
    ),
    (
        "filtered star",
        62,
        "SELECT * WHERE {
            ?x :chapter ?key .
            ?y :bucket ?key ; :reason ?r .
            FILTER(?r > 0 && ?x != ?y)
        }",
    ),
];

fn bench_query(b: &mut Bencher<'_>, store: &Store, query: &str, expected: usize) {
    let query = SparqlEvaluator::new()
        .parse_query(&format!("PREFIX : <http://example.org/> {query}"))
        .unwrap();
    b.iter(|| {
        let QueryResults::Solutions(solutions) = query.clone().on_store(store).execute().unwrap()
        else {
            unreachable!()
        };
        let mut count = 0;
        for solution in solutions {
            black_box(solution.unwrap());
            count += 1;
        }
        assert_eq!(count, expected, "Unexpected number of solutions");
    });
}

fn optimizer(c: &mut Criterion) {
    for (name, on_disk, cases) in [("in memory", false, MEMORY), ("RocksDB", true, ROCKSDB)] {
        // CodSpeed registers all cases in each child process. Only build selected fixtures.
        let path = LazyCell::new(|| TempDir::new().unwrap());
        let fixture = LazyCell::new(|| {
            let store = if on_disk {
                Store::open(&*path).unwrap()
            } else {
                Store::new().unwrap()
            };
            for start in [0, 256] {
                load_batch(&store, start);
            }
            if on_disk {
                drop(store);
                // Use the statistics from the SSTs without an explicit refresh.
                Store::open_read_only(&*path).unwrap()
            } else {
                store
            }
        });
        let mut group = c.benchmark_group(name);
        for &(case, expected, query) in cases {
            group.bench_function(case, |b| bench_query(b, &fixture, query, expected));
        }
        if on_disk {
            group.bench_function("merge SST statistics", |b| {
                let store = &*fixture;
                b.iter(|| store.update_statistics().unwrap());
            });
            // Cross both join search cutoffs. The one-to-one chain and LIMIT
            // keep the execution work small as we increase the planning work.
            for size in [10, 11, 20, 21] {
                group.bench_function(format!("chain of {size} patterns"), |b| {
                    let mut query = String::from("SELECT * WHERE {");
                    for i in 0..size {
                        let (s, t) = if i % 2 == 0 { (i, i + 1) } else { (i + 1, i) };
                        write!(query, " ?v{s} :seed ?v{t} .").unwrap();
                    }
                    query.push_str(" } LIMIT 1");
                    bench_query(b, &fixture, &query, 1);
                });
            }
        }
    }
}

criterion_group!(benches, optimizer);
criterion_main!(benches);
