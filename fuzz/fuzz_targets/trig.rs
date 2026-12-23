#![no_main]

use libfuzzer_sys::fuzz_target;
use oxigraph_fuzz::{canonicalization_processor, quad_has_blank_nodes};
use oxrdf::{Dataset, Quad};
use oxttl::{TriGParser, TriGSerializer};

type ParseOutput = (
    Vec<Quad>,
    Vec<String>,
    Vec<(String, String)>,
    Option<String>,
);

fn parse<'a>(chunks: impl IntoIterator<Item = &'a [u8]>, unchecked: bool) -> ParseOutput {
    let mut quads = Vec::new();
    let mut errors = Vec::new();
    let mut parser = TriGParser::new()
        .with_base_iri("http://example.com/")
        .unwrap();
    if unchecked {
        parser = parser.lenient();
    }
    let mut parser = parser.low_level();
    for chunk in chunks {
        parser.extend_from_slice(chunk);
        while let Some(result) = parser.parse_next() {
            match result {
                Ok(quad) => quads.push(quad),
                Err(error) => errors.push(error.to_string()),
            }
        }
    }
    parser.end();
    while let Some(result) = parser.parse_next() {
        match result {
            Ok(quad) => quads.push(quad),
            Err(error) => errors.push(error.to_string()),
        }
    }
    assert!(parser.is_end());
    (
        quads,
        errors,
        parser
            .prefixes()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        parser.base_iri().map(ToString::to_string),
    )
}

fn serialize_quads(
    quads: &[Quad],
    prefixes: Vec<(String, String)>,
    base_iri: Option<String>,
) -> Vec<u8> {
    let mut serializer = TriGSerializer::new();
    for (prefix_name, prefix_iri) in prefixes {
        serializer = serializer.with_prefix(&prefix_name, &prefix_iri).unwrap();
    }
    if let Some(base_iri) = base_iri {
        serializer = serializer.with_base_iri(&base_iri).unwrap();
    }
    let mut serializer = serializer.for_writer(Vec::new());
    for quad in quads {
        serializer.serialize_quad(quad).unwrap();
    }
    serializer.finish().unwrap()
}

fuzz_target!(|data: &[u8]| {
    // We parse with splitting
    let (quads, errors, prefixes, base_iri) = parse(data.split(|c| *c == 0xFF), false);
    // We parse without splitting
    let (quads_without_split, errors_without_split, _, _) = parse(
        [data
            .iter()
            .copied()
            .filter(|c| *c != 0xFF)
            .collect::<Vec<_>>()
            .as_slice()],
        false,
    );
    let (quads_unchecked, errors_unchecked, _, _) = parse(data.split(|c| *c == 0xFF), true);
    if errors.is_empty() {
        assert!(errors_unchecked.is_empty());
    }

    if !quads.iter().any(quad_has_blank_nodes) {
        assert_eq!(
            quads,
            quads_without_split,
            "With split:\n{}\nWithout split:\n{}",
            String::from_utf8_lossy(&serialize_quads(&quads, Vec::new(), None)),
            String::from_utf8_lossy(&serialize_quads(&quads_without_split, Vec::new(), None))
        );
        if errors.is_empty() {
            assert_eq!(
                quads,
                quads_unchecked,
                "Validating:\n{}\nUnchecked:\n{}",
                String::from_utf8_lossy(&serialize_quads(&quads, Vec::new(), None)),
                String::from_utf8_lossy(&serialize_quads(&quads_unchecked, Vec::new(), None))
            );
        }
    } else {
        let dataset_with_split = quads.clone().into_iter().collect::<Dataset>();
        let dataset_without_split = quads_without_split.clone().into_iter().collect::<Dataset>();
        let processor = canonicalization_processor();
        if let (Ok(with_split), Ok(without_split)) = (
            processor.canonicalize_dataset(dataset_with_split),
            processor.canonicalize_dataset(dataset_without_split),
        ) {
            let dataset_with_split = with_split.collect::<Dataset>();
            assert_eq!(
                dataset_with_split,
                without_split.collect::<Dataset>(),
                "With split:\n{}\nWithout split:\n{}",
                String::from_utf8_lossy(&serialize_quads(&quads, Vec::new(), None)),
                String::from_utf8_lossy(&serialize_quads(&quads_without_split, Vec::new(), None))
            );
            if errors.is_empty() {
                let dataset_unchecked = quads_unchecked.iter().cloned().collect::<Dataset>();
                if let Ok(unchecked) = processor.canonicalize_dataset(dataset_unchecked) {
                    assert_eq!(
                        dataset_with_split,
                        unchecked.collect::<Dataset>(),
                        "Validating:\n{}\nUnchecked:\n{}",
                        String::from_utf8_lossy(&serialize_quads(&quads, Vec::new(), None)),
                        String::from_utf8_lossy(&serialize_quads(
                            &quads_unchecked,
                            Vec::new(),
                            None
                        ))
                    );
                }
            }
        }
    }
    assert_eq!(errors, errors_without_split);

    // We serialize
    let new_serialization = serialize_quads(&quads, prefixes, base_iri);

    // We parse the serialization
    match TriGParser::new()
        .for_slice(&new_serialization)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(new_quads) => {
            // We check the roundtrip has not changed anything
            assert_eq!(new_quads, quads);
        }
        Err(e) => {
            if errors.is_empty() {
                panic!(
                    "Error on {:?} from {quads:?} based on {:?}: {e}",
                    String::from_utf8_lossy(&new_serialization),
                    String::from_utf8_lossy(data)
                )
            }
        }
    }
});
