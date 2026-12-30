//! Unit of measure helpers for GeoSPARQL extension functions.
//!
//! Several GeoSPARQL functions accept a unit of measure IRI alongside their
//! geometry argument. This module provides conversion factors from the base
//! units to the requested OGC units.
//!
//! The convention used here: every kind-specific conversion function returns
//! the number of base units contained in one target unit. For a measurement
//! `value` already expressed in the base unit, the value in the target unit
//! is `value / factor`.
//!
//! Base units used by this crate:
//!
//! * length base is the metre (see [`length_iri_to_meter_factor`]).
//! * area base is the square metre (see [`area_iri_to_square_meter_factor`]).
//!
//! Each conversion function accepts both the canonical OGC British spellings
//! (`metre`, `kilometre`, `square_metre`, `square_kilometre`) and the US
//! spellings (`meter`, `kilometer`, `square_meter`, `square_kilometer`), so
//! we line up with Apache Jena's published constants.

use oxrdf::vocab::xsd;
use spareval::ExpressionTerm;

/// OGC uom IRI root shared by all supported units of measure.
const OGC_UOM_PREFIX: &str = "http://www.opengis.net/def/uom/OGC/1.0/";

/// Convert a length units of measure IRI into the number of metres it
/// represents.
///
/// Returns `None` for any IRI that is not a recognised OGC length unit.
pub fn length_iri_to_meter_factor(iri: &str) -> Option<f64> {
    let local = iri.strip_prefix(OGC_UOM_PREFIX)?;
    match local {
        "metre" | "meter" => Some(1.0),
        "kilometre" | "kilometer" => Some(1000.0),
        _ => None,
    }
}

/// Convert an area units of measure IRI into the number of square metres it
/// represents.
///
/// Returns `None` for any IRI that is not a recognised OGC area unit.
pub fn area_iri_to_square_meter_factor(iri: &str) -> Option<f64> {
    let local = iri.strip_prefix(OGC_UOM_PREFIX)?;
    match local {
        "square_metre" | "square_meter" => Some(1.0),
        "square_kilometre" | "square_kilometer" => Some(1_000_000.0),
        _ => None,
    }
}

/// Extract an OGC units of measure IRI from a SPARQL argument term.
///
/// The GeoSPARQL specification defines units arguments as `xsd:anyURI`
/// literals but implementations in the wild also pass them as plain
/// `NamedNode` terms. This helper accepts either shape. Literal terms must
/// carry the `xsd:anyURI` datatype; any other datatype is rejected.
pub fn extract_units_iri(term: &ExpressionTerm) -> Option<&str> {
    match term {
        ExpressionTerm::NamedNode(node) => Some(node.as_str()),
        ExpressionTerm::OtherTypedLiteral { value, datatype } if *datatype == xsd::ANY_URI => {
            Some(value)
        }
        _ => None,
    }
}
