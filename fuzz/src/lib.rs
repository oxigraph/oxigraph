use oxrdf::{Quad, Term, Triple};
use oxrdfcanon::CanonicalizationProcessor;

pub mod result_format;

pub fn canonicalization_processor() -> CanonicalizationProcessor {
    CanonicalizationProcessor::default().with_complexity_limit(100)
}

pub fn triple_has_blank_nodes(triple: &Triple) -> bool {
    triple.subject.is_blank_node() || term_has_blank_nodes(&triple.object)
}

pub fn quad_has_blank_nodes(quad: &Quad) -> bool {
    quad.subject.is_blank_node()
        || quad.graph_name.is_blank_node()
        || term_has_blank_nodes(&quad.object)
}

fn term_has_blank_nodes(term: &Term) -> bool {
    if let Term::Triple(triple) = term {
        triple_has_blank_nodes(triple)
    } else {
        term.is_blank_node()
    }
}
