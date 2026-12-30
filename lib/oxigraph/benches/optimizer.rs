use codspeed_criterion_compat::{BatchSize, Bencher, Criterion, criterion_group, criterion_main};
use oxigraph::io::RdfFormat;
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use std::cell::LazyCell;
use std::fmt::Write;
use std::hint::black_box;
use tempfile::TempDir;

// Two batches so RocksDB has statistics from multiple SSTs to merge. Each subject
// has one peer and two labels. The peers form disjoint chains of eight nodes.
fn batch(start: usize) -> String {
    let mut data = String::from("PREFIX : <http://example.org/>\n");
    for i in start..start + 256 {
        let kind = if i < 4 { "keep" } else { "drop" };
        let bucket = i % 8;
        writeln!(
            data,
            ":s{i} a :Common ; :peer :t{i} ; :bucket :b{bucket} ; :kind '{kind}' ;
                :label 'first{i}', 'second{i}' .
             :t{i} :rank {i} .
             :s{bucket} :dense {i} .
             :g{} {{ :s{i} :peer :t{i} }}",
            i % 64
        )
        .unwrap();
        if bucket < 7 {
            writeln!(data, ":t{i} :next :t{} .", i + 1).unwrap();
        }
        if i % 2 == 0 {
            writeln!(data, ":s{i} :note {i}, {} .", i + 1).unwrap();
        }
        if i < 8 {
            writeln!(
                data,
                ":s{i} a :Rare ; :seed :t{i} . :g{i} {{ :s{i} :rarePeer :t{i} }}"
            )
            .unwrap();
        }
        if i < 16 {
            writeln!(
                data,
                ":s{i} :left {i} . :s{} :right {i} . :t{i} :chapter :b{bucket} .",
                i + 16
            )
            .unwrap();
        }
        if i < 32 {
            writeln!(
                data,
                ":s{i} :reason {i} ; :pair :b{bucket} ; :excludes :s{} .",
                16 + (i + 1) % 16
            )
            .unwrap();
        }
    }
    data
}

fn load(store: &Store, data: &str) {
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
        "nested OPTIONAL",
        12,
        "SELECT * WHERE {
            ?s a :Rare .
            OPTIONAL { ?s :note ?note }
            OPTIONAL {
                ?s :peer ?t .
                OPTIONAL { ?t :next ?u . OPTIONAL { ?u :rank ?rank } }
            }
        }",
    ),
    (
        "LATERAL projection",
        1024,
        "SELECT * WHERE {
            ?s :peer ?t .
            LATERAL { SELECT ?t ?rank WHERE { ?t :rank ?rank } }
            ?s :label ?label
        }",
    ),
    (
        "bound UNION",
        24,
        "SELECT * WHERE {
            ?source :seed ?key .
            { ?s :label ?name ; :peer ?key } UNION { ?key :rank ?rank }
        }",
    ),
    (
        "merged default graph",
        2,
        "SELECT * FROM :g1 FROM :g2 WHERE {
            ?s :peer ?peer . ?s :rarePeer ?seed
        }",
    ),
    (
        "smaller hash build",
        1,
        "SELECT * WHERE {
            VALUES ?class { :Common :Common }
            ?s ?p ?class .
            { SELECT DISTINCT ?p WHERE { VALUES ?p {
                <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> :peer :kind
            } } }
        } LIMIT 1",
    ),
    (
        "sameTerm join",
        512,
        "SELECT * WHERE {
            ?a :peer ?t . ?b :kind ?kind . FILTER(sameTerm(?a, ?b))
        }",
    ),
    (
        "lift nested FILTER",
        512,
        "SELECT * WHERE {
            { ?s :kind ?kind . ?t :rank ?rank . FILTER(isIRI(?s)) }
            ?s :peer ?t
        }",
    ),
    (
        "lift nested BIND",
        512,
        "SELECT * WHERE {
            { ?s :kind ?kind . ?t :rank ?rank . BIND(STR(?s) AS ?name) }
            ?s :peer ?t
        }",
    ),
    (
        "join across OPTIONAL",
        768,
        "SELECT * WHERE {
            ?s :kind ?kind . ?t :rank ?rank .
            OPTIONAL { ?s :note ?note }
            ?s :peer ?t
        }",
    ),
    (
        "projected subquery",
        6,
        "SELECT * WHERE {
            VALUES ?t { :t1 :t2 :t3 }
            { SELECT ?t ?name WHERE { ?s :label ?name ; :peer ?t } }
        }",
    ),
    (
        "IRI list",
        6,
        "SELECT * WHERE {
            ?s :label ?name . FILTER(?s IN (:s1, :s2, :s1, :s3))
        }",
    ),
    (
        "filter on BIND",
        8,
        "SELECT * WHERE {
            ?s :kind ?k ; :label ?name .
            BIND(STR(?k) AS ?kind) FILTER(?kind = 'keep')
        }",
    ),
    (
        "forward path",
        28,
        "SELECT * WHERE {
            ?s :seed ?root . ?root :next+ ?descendant
        }",
    ),
    (
        "reverse path including self",
        8,
        "SELECT * WHERE {
            ?root :rank 7 . ?ancestor :next* ?root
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
        "selective prefix",
        4,
        "SELECT * WHERE {
            ?s :peer ?peer . { ?s :kind ?k . FILTER(STRSTARTS(?k, 'keep')) }
        }",
    ),
    (
        "bushy join",
        32,
        "SELECT * WHERE {
            ?x :left ?a ; :bucket ?key . ?y :bucket ?key ; :right ?b
        }",
    ),
    (
        "grouped lookup",
        3,
        "SELECT * WHERE {
            VALUES ?s { :s1 :s2 :s3 }
            { SELECT ?s (COUNT(?name) AS ?n) WHERE { ?s :label ?name } GROUP BY ?s }
        }",
    ),
    (
        "group key filter",
        3,
        "SELECT * WHERE {
            { SELECT ?s (COUNT(?name) AS ?n) WHERE { ?s :label ?name } GROUP BY ?s }
            FILTER(?s IN (:s1, :s2, :s3) && ?n > 1)
        }",
    ),
    (
        "filtered OPTIONAL",
        2,
        "SELECT * WHERE {
            ?s :left ?x .
            OPTIONAL { ?s :peer ?t . ?other :peer ?t }
            FILTER(?x < 2)
        }",
    ),
    (
        "filtered grouped OPTIONAL",
        2,
        "SELECT * WHERE {
            ?s :left ?x .
            OPTIONAL {
                SELECT ?s (COUNT(?t) AS ?n) WHERE {
                    ?s :peer ?t . ?other :peer ?t . ?third :peer ?t
                } GROUP BY ?s
            }
            FILTER(?x < 2)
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
    (
        "pair exclusions",
        208,
        "SELECT * WHERE {
            ?x :left ?a . ?y :right ?b .
            FILTER NOT EXISTS { ?x :pair ?key . ?y :pair ?key }
            FILTER NOT EXISTS { ?x :excludes ?y }
        }",
    ),
    (
        "pair BIND",
        120,
        "SELECT * WHERE {
            ?x :left ?a . ?y :right ?b .
            FILTER(?a < ?b)
            BIND(REPLACE(STR(?a), '^0', '') AS ?first)
            BIND(REPLACE(STR(?b), '^0', '') AS ?second)
        }",
    ),
    (
        "repeated STR",
        120,
        "SELECT ?x ?y WHERE {
            ?x :left ?a . ?y :left ?b . FILTER(STR(?x) < STR(?y))
        }",
    ),
    (
        "repeated result IRIs",
        4096,
        "SELECT ?s ?peer WHERE {
            ?s :peer ?peer . VALUES ?i { 1 2 3 4 5 6 7 8 }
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
                load(&store, &batch(start));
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
            group.bench_function("bulk load with SST statistics", |b| {
                let data = batch(0);
                b.iter_batched_ref(
                    || {
                        let dir = TempDir::new().unwrap();
                        (Store::open(&dir).unwrap(), dir)
                    },
                    |(store, _)| load(store, &data),
                    BatchSize::PerIteration,
                );
            });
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
