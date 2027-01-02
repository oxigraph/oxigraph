#![expect(clippy::panic)]

use bzip2::read::MultiBzDecoder;
use codspeed_criterion_compat::{Criterion, criterion_group, criterion_main};
use oxhttp::model::{Request, Uri};
use oxigraph::io::{JsonLdProfile, JsonLdProfileSet, RdfFormat, RdfParser, RdfSerializer};
use oxigraph::model::{GraphName, Quad};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use spargebra::update::UpdateOperation;
use spargebra::{Query, Update};
use std::cell::{LazyCell, OnceCell};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::str::FromStr;
use std::sync::OnceLock;
use std::{fs, str};
use tar::Archive;
use tempfile::{NamedTempFile, TempDir};

fn parse_bsbm(c: &mut Criterion) {
    for format in [
        RdfFormat::NTriples,
        RdfFormat::Turtle,
        RdfFormat::RdfXml,
        RdfFormat::JsonLd {
            profile: JsonLdProfileSet::empty(),
        },
        RdfFormat::JsonLd {
            profile: JsonLdProfile::Streaming.into(),
        },
    ] {
        do_parse(c, format);
    }
}

fn do_parse(c: &mut Criterion, format: RdfFormat) {
    let converted = OnceCell::new();
    let parser_input = || {
        if format == RdfFormat::NTriples {
            bsbm_1000_data()
        } else {
            converted
                .get_or_init(|| convert_from_nt(bsbm_1000_data(), format))
                .as_slice()
        }
    };
    let group_name = format!("parse {format}");
    let benchmark_name = format!("{group_name} BSBM explore 1000");
    let mut group = c.benchmark_group(group_name);
    group.bench_function(&benchmark_name, |b| {
        let data = parser_input();
        b.iter(|| {
            for r in RdfParser::from_format(format).for_slice(data) {
                r.unwrap();
            }
        })
    });
    group.bench_function(format!("{benchmark_name} with Read"), |b| {
        let data = parser_input();
        b.iter(|| {
            for r in RdfParser::from_format(format).for_reader(data) {
                r.unwrap();
            }
        })
    });
    group.bench_function(format!("{benchmark_name} unchecked"), |b| {
        let data = parser_input();
        b.iter(|| {
            for r in RdfParser::from_format(format).lenient().for_slice(data) {
                r.unwrap();
            }
        })
    });
    group.bench_function(format!("{benchmark_name} unchecked with Read"), |b| {
        let data = parser_input();
        b.iter(|| {
            for r in RdfParser::from_format(format).lenient().for_reader(data) {
                r.unwrap();
            }
        })
    });
}

fn convert_from_nt(data: &[u8], to_format: RdfFormat) -> Vec<u8> {
    let mut serializer = RdfSerializer::from_format(to_format).for_writer(Vec::new());
    for quad in RdfParser::from_format(RdfFormat::NTriples).for_slice(data) {
        serializer.serialize_quad(&quad.unwrap()).unwrap();
    }
    serializer.finish().unwrap()
}

fn store_load(c: &mut Criterion) {
    let mut group = c.benchmark_group("store load");
    group.bench_function("load BSBM explore 1000 in memory", |b| {
        let data = bsbm_1000_data();
        b.iter(|| {
            let store = Store::new().unwrap();
            do_load(&store, data);
        })
    });
    group.bench_function("load BSBM explore 1000 in on disk", |b| {
        let data = bsbm_1000_data();
        b.iter(|| {
            let path = TempDir::new().unwrap();
            let store = Store::open(&path).unwrap();
            do_load(&store, data);
        })
    });
    group.bench_function("load BSBM explore 1000 in memory with bulk load", |b| {
        let data = bsbm_1000_data();
        b.iter(|| {
            let store = Store::new().unwrap();
            do_bulk_load(&store, data);
        })
    });
    group.bench_function("load BSBM explore 1000 in on disk with bulk load", |b| {
        let data = bsbm_1000_data();
        b.iter(|| {
            let path = TempDir::new().unwrap();
            let store = Store::open(&path).unwrap();
            do_bulk_load(&store, data);
        })
    });
    group.bench_function("load BSBM explore 5000 on disk with bulk load", |b| {
        let data = bsbm_5000_data();
        b.iter(|| {
            let path = TempDir::new().unwrap();
            let store = Store::open(&path).unwrap();
            do_bulk_load(&store, data);
        })
    });
}

fn bsbm_1000_data() -> &'static [u8] {
    static DATA: OnceLock<Vec<u8>> = OnceLock::new();
    DATA.get_or_init(|| {
        read_bz2_data("https://zenodo.org/records/25847890/files/dataset-1000.nt.bz2")
    })
}

fn bsbm_5000_data() -> &'static [u8] {
    static DATA: OnceLock<Vec<u8>> = OnceLock::new();
    DATA.get_or_init(|| {
        read_bz2_data("https://zenodo.org/records/25847890/files/dataset-5000.nt.bz2")
    })
}

fn do_load(store: &Store, data: &[u8]) {
    store.load_from_slice(RdfFormat::NTriples, data).unwrap();
    store.optimize().unwrap();
}

fn do_bulk_load(store: &Store, data: &[u8]) {
    let mut loader = store.bulk_loader();
    loader
        .load_from_slice(RdfParser::from_format(RdfFormat::NTriples).lenient(), data)
        .unwrap();
    loader.commit().unwrap();
    store.optimize().unwrap();
}

/// Triples inserted by the INSERT DATA operations of a BSBM exploreAndUpdate workload.
fn workload_inserted_quads(workload_file: &str) -> HashSet<Quad> {
    let inserted = bsbm_records(workload_file)
        .filter(|record| &record[1] == "update")
        .flat_map(|record| Update::from_str(&record[2]).unwrap().operations)
        .flat_map(|op| {
            if let UpdateOperation::InsertData(insert) = op {
                insert.data
            } else {
                Vec::new()
            }
        })
        .map(|q| {
            assert_eq!(
                q.graph_name,
                spargebra::term::GraphName::DefaultGraph,
                "Expected BSBM triples in the default graph"
            );
            assert!(
                !matches!(q.subject, spargebra::term::NamedOrBlankNode::BlankNode(_))
                    && !matches!(q.object, spargebra::term::Term::BlankNode(_)),
                "Expected ground INSERT DATA triples (blank nodes are relabeled on insert)"
            );
            Quad::new(q.subject, q.predicate, q.object, GraphName::DefaultGraph)
        })
        .collect::<HashSet<_>>();
    assert!(
        !inserted.is_empty(),
        "Expected INSERT DATA operations in {workload_file}"
    );
    inserted
}

/// Remove from the BSBM dataset the triples that will get inserted in an INSERT DATA operation
fn load_bsbm_without_workload_instances(store: &Store, data: &[u8], inserted: &HashSet<Quad>) {
    let mut loader = store.bulk_loader();
    let quads = RdfParser::from_format(RdfFormat::NTriples)
        .lenient()
        .for_slice(data)
        .map(Result::unwrap)
        .filter(|q| !inserted.contains(q));
    loader.load_quads(quads).unwrap();
    loader.commit().unwrap();
    store.optimize().unwrap();
}

fn store_bsbm(c: &mut Criterion) {
    for (data_size, with_business_intelligence) in [(1_000, false), (5_000, false)] {
        // TODO: enable BI
        do_store_bsbm(c, data_size, with_business_intelligence)
    }
}

fn do_store_bsbm(c: &mut Criterion, data_size: usize, with_business_intelligence: bool) {
    // CodSpeed registers every benchmark in each child process. Build the fixtures
    // inside the selected benchmark's callback, before starting the measurement.
    let workload_file = format!("exploreAndUpdate-{data_size}.csv.bz2");
    let data = LazyCell::new(|| {
        read_bz2_data(&format!(
            "https://zenodo.org/records/25847890/files/dataset-{data_size}.nt.bz2"
        ))
    });
    let inserted_quads = LazyCell::new(|| workload_inserted_quads(&workload_file));
    let explore_operations = LazyCell::new(|| {
        bsbm_sparql_operation(&workload_file)
            .into_iter()
            .map(|op| match op {
                RawOperation::Query(q) => Operation::Query(Query::from_str(&q).unwrap()),
                RawOperation::Update(q) => Operation::Update(Update::from_str(&q).unwrap()),
            })
            .collect::<Vec<_>>()
    });
    let explore_query_operations = LazyCell::new(|| {
        explore_operations
            .iter()
            .filter(|o| matches!(o, Operation::Query(_)))
            .cloned()
            .collect::<Vec<_>>()
    });
    let business_operations = LazyCell::new(|| {
        bsbm_sparql_operation("businessIntelligence-1000.csv.bz2")
            .into_iter()
            .map(|op| {
                if let RawOperation::Query(q) = op {
                    Operation::Query(Query::from_str(&q.replace("# ", "")).unwrap())
                } else {
                    unreachable!()
                }
            })
            .collect::<Vec<_>>()
    });

    let mut group = c.benchmark_group("store operations");

    for (location, on_disk) in [("in memory", false), ("on disk", true)] {
        let path = LazyCell::new(|| TempDir::new().unwrap());
        let open_store = |subdir: &str| {
            if on_disk {
                Store::open(path.path().join(subdir)).unwrap()
            } else {
                Store::new().unwrap()
            }
        };
        let store_fixture = LazyCell::new(|| {
            let store = open_store("queries");
            do_bulk_load(&store, &data);
            store.update_statistics().unwrap();
            store
        });
        let update_store_fixture = LazyCell::new(|| {
            let store = open_store("updates");
            load_bsbm_without_workload_instances(&store, &data, &inserted_quads);
            store.update_statistics().unwrap();
            store
        });

        group.bench_function(format!("BSBM explore {data_size} query {location}"), |b| {
            let store = &*store_fixture;
            let operations = &*explore_query_operations;
            b.iter(|| run_operations(store, operations, true));
        });
        group.bench_function(
            format!("BSBM explore {data_size} queryAndUpdate {location}"),
            |b| {
                let store = &*update_store_fixture;
                let operations = &*explore_operations;
                b.iter(|| run_operations(store, operations, true));
            },
        );
        if with_business_intelligence {
            group.bench_function(
                format!("BSBM business intelligence {data_size} {location}"),
                |b| {
                    let store = &*store_fixture;
                    let operations = &*business_operations;
                    b.iter(|| run_operations(store, operations, true));
                },
            );
        }
    }
}

fn do_store_sparqloscope_like(c: &mut Criterion, name: &str, file_name: &str) {
    let queries = csv::Reader::from_path(Path::new("benches").join(file_name))
        .unwrap()
        .records()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let mut group = c.benchmark_group("store operations");
    for (location, on_disk) in [("in memory", false), ("on disk", true)] {
        let path = LazyCell::new(|| TempDir::new().unwrap());
        let store_fixture = LazyCell::new(|| {
            let store = if on_disk {
                Store::open(&*path).unwrap()
            } else {
                Store::new().unwrap()
            };
            do_bulk_load(&store, bsbm_1000_data());
            store.update_statistics().unwrap();
            store
        });
        for record in &queries {
            group.bench_function(
                format!("{name} BSBM 1000 {location} - {}", &record[0]),
                |b| {
                    let store = &*store_fixture;
                    let operations = [Operation::Query(Query::from_str(&record[1]).unwrap())];
                    b.iter(|| run_operations(store, &operations, true));
                },
            );
        }
    }
}

fn store_sparqloscope(c: &mut Criterion) {
    do_store_sparqloscope_like(c, "Sparqloscope", "sparqloscope-bsbm-5000.csv");
}

fn store_sparqloscope_extra(c: &mut Criterion) {
    do_store_sparqloscope_like(c, "Sparqloscope Extra", "sparqloscope-extra-bsbm-5000.csv");
}

fn store_watdiv(c: &mut Criterion) {
    let workload = LazyCell::new(watdiv_queries);
    let mut group = c.benchmark_group("store operations");
    for (location, on_disk) in [("in memory", false), ("on disk", true)] {
        let path = LazyCell::new(|| TempDir::new().unwrap());
        let store_fixture = LazyCell::new(|| {
            let store = if on_disk {
                Store::open(&*path).unwrap()
            } else {
                Store::new().unwrap()
            };
            load_watdiv(&store);
            store.update_statistics().unwrap();
            store
        });
        group.bench_function(format!("WatDiv 10M basic query {location}"), |b| {
            let store = &*store_fixture;
            let queries = &*workload;
            b.iter(|| run_operations(store, queries, true));
        });
    }
}

fn load_watdiv(store: &Store) {
    let file = open_benchmark_data("https://dsg.uwaterloo.ca/watdiv/watdiv.10M.tar.bz2");
    let mut archive = Archive::new(MultiBzDecoder::new(file));
    let data = archive
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.path().unwrap() == Path::new("watdiv.10M.nt"))
        .unwrap();
    let mut loader = store.bulk_loader();
    loader
        .load_from_reader(RdfParser::from_format(RdfFormat::NTriples).lenient(), data)
        .unwrap();
    loader.commit().unwrap();
    store.optimize().unwrap();
}

fn watdiv_queries() -> Vec<Operation> {
    // One instance of each WatDiv v0.6 Basic Testing template on the 10M dataset.
    // https://dsg.uwaterloo.ca/watdiv/basic-testing.shtml
    // C2 returns no results on this dataset, and C3 is capped at 10,000 rows.
    csv::Reader::from_reader(include_bytes!("watdiv-10m-basic.csv").as_slice())
        .into_records()
        .map(|record| Operation::Query(Query::from_str(&record.unwrap()[1]).unwrap()))
        .collect()
}

fn run_operations(store: &Store, operations: &[Operation], with_opts: bool) {
    let mut evaluator = SparqlEvaluator::new();
    if !with_opts {
        evaluator = evaluator.without_optimizations();
    }
    for operation in operations {
        match operation {
            Operation::Query(q) => match evaluator
                .clone()
                .for_query(q.clone())
                .on_store(store)
                .execute()
                .unwrap()
            {
                QueryResults::Boolean(_) => (),
                QueryResults::Solutions(s) => {
                    for s in s {
                        s.unwrap();
                    }
                }
                QueryResults::Graph(g) => {
                    for t in g {
                        t.unwrap();
                    }
                }
            },
            Operation::Update(u) => evaluator
                .clone()
                .for_update(u.clone())
                .on_store(store)
                .execute()
                .unwrap(),
        }
    }
}

fn sparql_parsing(c: &mut Criterion) {
    let workload = LazyCell::new(|| bsbm_sparql_operation("exploreAndUpdate-1000.csv.bz2"));
    let mut group = c.benchmark_group("sparql parsing");
    group.bench_function("BSBM query and update set", |b| {
        let operations = workload.as_slice();
        b.iter(|| {
            for operation in operations {
                match operation {
                    RawOperation::Query(q) => {
                        Query::from_str(q).unwrap();
                    }
                    RawOperation::Update(u) => {
                        Update::from_str(u).unwrap();
                    }
                }
            }
        })
    });
}

criterion_group!(
    name = parse;
    config = Criterion::default().sample_size(10);
    targets = parse_bsbm
);
criterion_group!(
    name = store;
    config = Criterion::default().sample_size(10);
    targets = sparql_parsing, store_bsbm, store_sparqloscope, store_sparqloscope_extra, store_load, store_watdiv
);

criterion_main!(parse, store);

fn read_bz2_data(url: &str) -> Vec<u8> {
    let mut buf = Vec::new();
    MultiBzDecoder::new(open_benchmark_data(url))
        .read_to_end(&mut buf)
        .unwrap();
    buf
}

fn open_benchmark_data(url: &str) -> File {
    let url = Uri::from_str(url).unwrap();
    let target_data_dir = Path::new("benches").join("data");
    fs::create_dir_all(&target_data_dir).unwrap();
    let file_path = target_data_dir.join(url.path().split('/').next_back().unwrap());
    if !file_path.exists() {
        let client = oxhttp::Client::new()
            .with_redirection_limit(5)
            .with_user_agent(concat!("Oxigraph/", env!("CARGO_PKG_VERSION")))
            .unwrap();
        let request = Request::builder().uri(&url).body(()).unwrap();
        let response = client.request(request).unwrap();
        assert!(
            response.status().is_success(),
            "{url} returned {} with body:\n{}",
            response.status(),
            response.into_body().to_string().unwrap()
        );
        let mut download = NamedTempFile::new_in(&target_data_dir).unwrap();
        std::io::copy(&mut response.into_body(), &mut download).unwrap();
        download.persist(&file_path).unwrap();
    }
    File::open(file_path).unwrap()
}

fn bsbm_records(file_name: &str) -> impl Iterator<Item = csv::StringRecord> {
    let file = open_benchmark_data(&format!(
        "https://zenodo.org/records/25847890/files/{file_name}"
    ));
    csv::Reader::from_reader(MultiBzDecoder::new(file))
        .into_records()
        .map(Result::unwrap)
}

fn bsbm_sparql_operation(file_name: &str) -> Vec<RawOperation> {
    bsbm_records(file_name)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .take(300) // We take only 10 groups
        .map(|l| match &l[1] {
            "query" => RawOperation::Query(l[2].into()),
            "update" => RawOperation::Update(l[2].into()),
            _ => panic!("Unexpected operation kind {}", &l[1]),
        })
        .collect()
}

#[derive(Clone)]
enum RawOperation {
    Query(String),
    Update(String),
}

#[derive(Clone)]
enum Operation {
    Query(Query),
    Update(Update),
}
