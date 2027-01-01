# SPARQL optimizer benchmarks

Add queries that work on BSBM 1000 to [Sparqloscope Extra](sparqloscope-extra-bsbm-5000.csv).
The `store` target runs each query in memory and on RocksDB. It also measures
bulk loading and mixed queries and updates separately.

The `optimizer` target generates data for 13 cases that depend on graph layout,
cardinality or storage state. Each query is parsed once. Each iteration plans
the query, consumes its results and checks the row count including duplicates.

* Two in-memory queries merge named graphs with `FROM` or select a graph with `IF`.
* The RocksDB fixture uses two bulk loads and reopens the store read-only.
  The rare class query tests join ordering using statistics from the SST files.
  The statistics benchmark times an explicit refresh across those files.
* The join and OPTIONAL queries compare 512 triples spread across 512 or eight
  subjects. The filtered star joins a small set of keys to a larger set with
  repeated keys and a selective third predicate.
* Chains of 10, 11, 20 and 21 patterns cross both join search thresholds.
  Each step has one match per bound node and `LIMIT 1` keeps execution short.

Run both sets from the workspace root with the RocksDB and LZ4 submodules initialized.

```sh
cargo test --locked -p oxigraph --bench store --features http-client-native-tls -- 'Sparqloscope Extra'
cargo test --locked -p oxigraph --bench optimizer
```

Use `cargo bench` in place of `cargo test` to collect timings.
