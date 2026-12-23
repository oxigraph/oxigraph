#![no_main]

use libfuzzer_sys::fuzz_target;
use oxigraph_fuzz::canonicalization_processor;
use oxjsonld::{JsonLdParser, JsonLdProcessingMode, JsonLdProfile, JsonLdSerializer};
use oxrdf::Dataset;

type ParseOutput = (Dataset, Vec<String>, Vec<(String, String)>, Option<String>);

fn parse(
    input: &[u8],
    lenient: bool,
    streaming: bool,
    processing_mode: JsonLdProcessingMode,
) -> ParseOutput {
    let mut quads = Dataset::new();
    let mut errors = Vec::new();
    let mut parser = JsonLdParser::new()
        .with_processing_mode(processing_mode)
        .with_base_iri("http://example.com/")
        .unwrap();
    if lenient {
        parser = parser.lenient();
    }
    if streaming {
        parser = parser.with_profile(JsonLdProfile::Streaming);
    }
    let mut parser = parser.for_slice(input);
    for result in &mut parser {
        match result {
            Ok(quad) => {
                quads.insert(quad);
            }
            Err(error) => errors.push(error.to_string()),
        }
    }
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
    quads: &Dataset,
    prefixes: Vec<(String, String)>,
    base_iri: Option<String>,
) -> Vec<u8> {
    let mut serializer = JsonLdSerializer::new();
    for (prefix_name, prefix_iri) in prefixes {
        serializer = serializer.with_prefix(&prefix_name, &prefix_iri).unwrap();
    }
    if let Some(base_iri) = base_iri {
        serializer = serializer.with_base_iri(&base_iri).unwrap();
    }
    let mut serializer = serializer.for_writer(Vec::new());
    for quad in quads {
        serializer.serialize_quad(&quad).unwrap();
    }
    serializer.finish().unwrap()
}

fuzz_target!(|data: &[u8]| {
    // We parse with splitting
    let (mut quads, errors, prefixes, base_iri) =
        parse(data, false, false, JsonLdProcessingMode::JsonLd1_1);
    let (quads_streaming, errors_streaming, _, _) =
        parse(data, false, true, JsonLdProcessingMode::JsonLd1_1);
    let (quads_lenient_1_1, errors_lenient_1_1, _, _) =
        parse(data, true, false, JsonLdProcessingMode::JsonLd1_1);
    let (quads_lenient_1_0, _, _, _) = parse(data, true, false, JsonLdProcessingMode::JsonLd1_0);
    if errors_streaming.is_empty() {
        assert!(errors.is_empty());
    }
    if errors.is_empty() {
        assert!(errors_lenient_1_1.is_empty());
    }

    let processor = canonicalization_processor();
    if errors_streaming.is_empty() {
        let buffered = processor
            .canonicalize_dataset(&quads)
            .map(Iterator::collect);
        if let (Ok(buffered), Ok(streaming)) =
            (buffered, processor.canonicalize_dataset(quads_streaming))
        {
            quads = buffered;
            let quads_streaming = streaming.collect::<Dataset>();
            assert_eq!(
                quads,
                quads_streaming,
                "Buffering:\n{}\nStreaming:\n{}",
                String::from_utf8_lossy(&serialize_quads(&quads, Vec::new(), None)),
                String::from_utf8_lossy(&serialize_quads(&quads_streaming, Vec::new(), None))
            );
        }
    }

    let data_str = String::from_utf8_lossy(data);
    if !data_str.contains("\"@included\"") && !data_str.contains("\"@direction\"") {
        // @included and @direction are ignored when processing mode is json-ld-1.0, leading to silent different outputs...
        if let (Ok(lenient_1_1), Ok(lenient_1_0)) = (
            processor.canonicalize_dataset(quads_lenient_1_1),
            processor.canonicalize_dataset(quads_lenient_1_0),
        ) {
            let quads_lenient_1_1 = lenient_1_1.collect::<Dataset>();
            let quads_lenient_1_0 = lenient_1_0.collect::<Dataset>();
            assert_eq!(
                quads_lenient_1_1,
                quads_lenient_1_0,
                "Lenient 1.1:\n{}\nLenient 1.0:\n{}",
                String::from_utf8_lossy(&serialize_quads(&quads_lenient_1_1, Vec::new(), None)),
                String::from_utf8_lossy(&serialize_quads(&quads_lenient_1_0, Vec::new(), None))
            );
        }
    }

    // We serialize
    let new_serialization = serialize_quads(&quads, prefixes, base_iri);

    // We parse the serialization
    let new_quads = JsonLdParser::new()
        .with_processing_mode(JsonLdProcessingMode::JsonLd1_1)
        .with_profile(JsonLdProfile::Streaming)
        .for_slice(&new_serialization)
        .collect::<Result<Dataset, _>>()
        .map_err(|e| {
            format!(
                "Error on {:?} from {quads} based on {:?}: {e}",
                String::from_utf8_lossy(&new_serialization),
                String::from_utf8_lossy(data)
            )
        })
        .unwrap();

    // We check the roundtrip has not changed anything
    assert_eq!(
        new_quads,
        quads,
        "{}\n{new_quads}\n{quads}",
        String::from_utf8_lossy(&new_serialization),
    );
});
