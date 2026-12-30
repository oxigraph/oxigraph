# SPARQL optimizer benchmarks

The `store` target runs 13 optimizer queries as part of [Sparqloscope](sparqloscope-bsbm-5000.csv).
They use the same in-memory BSBM 1000 store as the other Sparqloscope queries.
The first run downloads the dataset into `lib/oxigraph/benches/data`.
The `optimizer` target generates its own data for two named graph queries and 22 RocksDB benchmarks.

Run from the workspace root with the RocksDB and LZ4 submodules initialized.

```sh
cargo test --locked -p oxigraph --bench store -- 'Sparqloscope BSBM 1000 in memory - Optimizer'
cargo test --locked -p oxigraph --bench optimizer
cargo bench --locked -p oxigraph --bench store --features http-client-native-tls -- 'Sparqloscope BSBM 1000 in memory - Optimizer'
cargo bench --locked -p oxigraph --bench optimizer --features http-client-native-tls
```

Append a filter such as `-- 'bushy join'` to the last command for a single case.
The [CodSpeed job](../../../.github/workflows/tests.yml) builds both targets.
Use upstream `main` as the performance baseline for pull requests.
Once the cases run on `main`, CodSpeed can compare each one separately.
Give a changed workload a new name to preserve comparability.

## What is measured

Each SELECT starts with a parsed query, binds it to a fresh store snapshot, plans it, and consumes every solution.
The `optimizer` target also checks the row count including duplicates on each iteration.
The smaller hash build and chain cases use `LIMIT 1` to measure time to the first solution.
The chain sizes cross the 10-pattern DPccp and 20-pattern greedy search limits.

The generated fixture has 512 labeled subjects, two labels per subject, eight buckets and 64 named graphs.
The RocksDB queries use a read-only store reopened after two bulk loads.
This exercises table statistics and keeps the decoded string cache local to each query.
The bulk load case times parsing and committing one batch to a fresh store.
The merge case times an explicit statistics refresh on the existing tables.

## Initial measurements at 719571c8

The [historical measurements](optimizer-719571c8.csv) record performance at [719571c8](https://github.com/oxigraph/oxigraph/commit/719571c86d8e256f0eac9c0999ec424a228dd2c0) and map each case to the relevant pull requests.
All 37 cases used the generated fixture at that revision. The 13 queries moved to Sparqloscope use different data and need fresh baselines.
The indexed OPTIONAL misses case exercises the cancellation checks added in #1987 while the token stays live.

* `instructions` and `repeat_instructions` are the raw instruction counts (`Ir`) from two local CodSpeed simulations. The largest difference between runs was 1.31% for the 20-pattern chain.
* `median_us` and its 95% confidence interval come from Criterion with 30 samples, a one-second warmup and a two-second measurement target. Timing used `taskset -c 4` on an AMD Ryzen 9 9955HX3D running Linux x86-64. The temporary database was on tmpfs. For comparisons, pin both runs to the same CPU and use the same temporary filesystem.
* The build used Rust 1.99.1, cargo-codspeed 6.2.0, codspeed-criterion-compat 6.1.0, CodSpeed CLI 5.8.3 and Valgrind 3.26.0.codspeed14.

## Comparing a change with main

Fetch upstream `main` and check it out in a separate worktree.
For a revision that predates these benchmarks, copy the extended Sparqloscope query list and the `optimizer` target into that worktree.

```sh
base=$(mktemp -d)
git fetch https://github.com/oxigraph/oxigraph.git main
git worktree add --detach "$base" FETCH_HEAD
git -C "$base" submodule update --init oxrocksdb-sys/rocksdb oxrocksdb-sys/lz4
cp lib/oxigraph/benches/sparqloscope-bsbm-5000.csv "$base/lib/oxigraph/benches/"
if [ ! -f "$base/lib/oxigraph/benches/optimizer.rs" ]; then
    cp lib/oxigraph/benches/optimizer.rs "$base/lib/oxigraph/benches/"
    cat >> "$base/lib/oxigraph/Cargo.toml" <<'TOML'

[[bench]]
name = "optimizer"
harness = false
required-features = ["rocksdb"]
TOML
fi
```

To compare wall times, share Criterion results between the two worktrees and keep their build directories separate. Run the following from the checkout under test.

```sh
export CRITERION_HOME="$(mktemp -d)"
bench_oxigraph_optimizer() {
    cargo bench --locked -p oxigraph --bench store --features http-client-native-tls -- \
        'Sparqloscope BSBM 1000 in memory - Optimizer' \
        --sample-size 30 --warm-up-time 1 --measurement-time 2 --noplot "$@" &&
    cargo bench --locked -p oxigraph --bench optimizer --features http-client-native-tls -- \
        --sample-size 30 --warm-up-time 1 --measurement-time 2 --noplot "$@"
}
(cd "$base" && bench_oxigraph_optimizer --save-baseline main) &&
    bench_oxigraph_optimizer --baseline main
```

For CPU simulation, run the following in each worktree with the CodSpeed CLI, its Valgrind executor and cargo-codspeed installed. This prints the first event (`Ir`) from each benchmark's Callgrind totals and skips uploads.

```sh
cargo codspeed build --locked -m simulation -p oxigraph --bench optimizer --bench store --features http-client-native-tls
profiles=$(mktemp -d)
CODSPEED_SKIP_UPLOAD=true codspeed run -m simulation --profile-folder "$profiles" -- \
    cargo codspeed run --bench optimizer --bench store 'optimizer\.rs::|Sparqloscope.*Optimizer'
awk '
    /^desc: Trigger: Client Request: .*\/(optimizer|store)\.rs::/ { name = $0; sub(/^.*\.rs::/, "", name) }
    /^totals:/ && name { print name, $2; name = "" }
' "$profiles"/*.out | sort
```
