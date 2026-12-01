OxRDF Canon
===========

[![Latest Version](https://img.shields.io/crates/v/oxrdfcanon.svg)](https://crates.io/crates/oxrdfcanon)
[![Released API docs](https://docs.rs/oxrdfcanon/badge.svg)](https://docs.rs/oxrdfcanon)
[![Crates.io downloads](https://img.shields.io/crates/d/oxrdfcanon)](https://crates.io/crates/oxrdfcanon)
[![actions status](https://github.com/oxigraph/oxigraph/workflows/build/badge.svg)](https://github.com/oxigraph/oxigraph/actions)
[![Gitter](https://badges.gitter.im/oxigraph/community.svg)](https://gitter.im/oxigraph/community)

Canonicalize OxRDF datasets and graphs by assigning canonical identifiers to their blank nodes.

The `rdfc-10` feature enables the [RDF Dataset Canonicalization 1.0](https://www.w3.org/TR/rdf-canon/) algorithm.
The `rdf-12` feature enables support for triple terms with the `Unstable` and `UnstableHashedIds` algorithms.

The algorithms have exponential worst-case complexity in the number of blank nodes.
See the [specification's discussion of dataset poisoning](https://www.w3.org/TR/rdf-canon/#dataset-poisoning).
Use the `with_complexity_limit` to bound the computation cost per blank node.

```rust
use oxrdf::{Dataset, Quad};
use oxrdfcanon::{CanonicalizationAlgorithm, CanonicalizationProcessor};

let left: Dataset = ["_:left <http://example.com/p> _:left".parse::<Quad>()?]
     .into_iter()
     .collect();
let right: Dataset = ["_:right <http://example.com/p> _:right".parse::<Quad>()?]
    .into_iter()
    .collect();
assert_ne!(left, right);

assert_ne!(left, right);
let processor = CanonicalizationProcessor::new(CanonicalizationAlgorithm::Unstable);
let left = processor.canonicalize_dataset(left)?.collect::<Dataset>();
let right = processor.canonicalize_dataset(right)?.collect::<Dataset>();
assert_eq!(left, right);
# Ok::<_, Box<dyn std::error::Error>>(())
```

## License

Licensed under either the [Apache License, Version 2.0](../../LICENSE-APACHE) or the [MIT license](../../LICENSE-MIT), at your option.
