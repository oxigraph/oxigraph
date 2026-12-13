#![cfg_attr(doc, doc = include_str!("../README.md"))]
#![doc(test(attr(deny(warnings))))]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]

mod parse;
mod units;

pub mod vocab;

use crate::parse::{CRS84_URI, extract_argument, result_to_geojson_literal, result_to_wkt_literal};
use crate::units::{
    area_iri_to_square_meter_factor, extract_units_iri, length_iri_to_meter_factor,
};
use crate::vocab::{geosparql, geosparql_functions};
use geo::algorithm::Validation;
use geo::bool_ops::OpType;
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::relate::IntersectionMatrix;
use geo::{
    BooleanOps, BoundingRect, Centroid, ConvexHull, Distance, GeodesicArea, Geometry,
    HasDimensions, Haversine, Length, MultiPolygon, Point, Polygon, Relate,
};
use oxrdf::vocab::xsd;
use oxrdf::{Literal, NamedNode, Term};

/// GeoSPARQL functions in name and implementation pairs.
pub const GEOSPARQL_EXTENSION_FUNCTIONS: &[(NamedNode, fn(&[Term]) -> Option<Term>)] = &[
    (geosparql_functions::AREA, geof_area),
    (geosparql_functions::AS_GEO_JSON, geof_as_geojson),
    (geosparql_functions::CENTROID, geof_centroid),
    (geosparql_functions::CONVEX_HULL, geof_convex_hull),
    (
        geosparql_functions::COORDINATE_DIMENSION,
        geof_coordinate_dimension,
    ),
    (geosparql_functions::DIFFERENCE, geof_difference),
    (geosparql_functions::DIMENSION, geof_dimension),
    (geosparql_functions::DISTANCE, geof_distance),
    (geosparql_functions::EH_CONTAINS, geof_eh_contains),
    (geosparql_functions::EH_COVERED_BY, geof_eh_covered_by),
    (geosparql_functions::EH_COVERS, geof_eh_covers),
    (geosparql_functions::EH_DISJOINT, geof_eh_disjoint),
    (geosparql_functions::EH_EQUALS, geof_eh_equals),
    (geosparql_functions::EH_INSIDE, geof_eh_inside),
    (geosparql_functions::EH_MEET, geof_eh_meet),
    (geosparql_functions::EH_OVERLAP, geof_eh_overlap),
    (geosparql_functions::ENVELOPE, geof_envelope),
    (geosparql_functions::GET_SRID, geof_get_srid),
    (geosparql_functions::INTERSECTION, geof_intersection),
    (geosparql_functions::IS_EMPTY, geof_is_empty),
    (geosparql_functions::IS_SIMPLE, geof_is_simple),
    (geosparql_functions::LENGTH, geof_length),
    (geosparql_functions::PERIMETER, geof_perimeter),
    (geosparql_functions::RCC8_DC, geof_rcc8_dc),
    (geosparql_functions::RCC8_EC, geof_rcc8_ec),
    (geosparql_functions::RCC8_EQ, geof_rcc8_eq),
    (geosparql_functions::RCC8_NTPP, geof_rcc8_ntpp),
    (geosparql_functions::RCC8_NTPPI, geof_rcc8_ntppi),
    (geosparql_functions::RCC8_PO, geof_rcc8_po),
    (geosparql_functions::RCC8_TPP, geof_rcc8_tpp),
    (geosparql_functions::RCC8_TPPI, geof_rcc8_tppi),
    (geosparql_functions::RELATE, geof_relate),
    (geosparql_functions::SF_CONTAINS, geof_sf_contains),
    (geosparql_functions::SF_CROSSES, geof_sf_crosses),
    (geosparql_functions::SF_DISJOINT, geof_sf_disjoint),
    (geosparql_functions::SF_EQUALS, geof_sf_equals),
    (geosparql_functions::SF_INTERSECTS, geof_sf_intersects),
    (geosparql_functions::SF_OVERLAPS, geof_sf_overlaps),
    (geosparql_functions::SF_TOUCHES, geof_sf_touches),
    (geosparql_functions::SF_WITHIN, geof_sf_within),
    (
        geosparql_functions::SPATIAL_DIMENSION,
        geof_spatial_dimension,
    ),
    (geosparql_functions::SYM_DIFFERENCE, geof_sym_difference),
    (geosparql_functions::UNION, geof_union),
];

/// <http://www.opengis.net/def/function/geosparql/area>.
fn geof_area(args: &[Term]) -> Option<Term> {
    let [left, right] = args else {
        return None;
    };
    let geom = extract_argument(left)?;
    let units_iri = extract_units_iri(right)?;
    let factor = area_iri_to_square_meter_factor(units_iri)?;
    let square_metres = geom.geodesic_area_unsigned();
    Some(Literal::from(square_metres / factor).into())
}

/// <http://www.opengis.net/def/function/geosparql/distance>.
fn geof_distance(args: &[Term]) -> Option<Term> {
    let [left, right, units] = args else {
        return None;
    };
    let left = extract_argument(left)?;
    let right = extract_argument(right)?;
    let units_iri = extract_units_iri(units)?;
    let factor = length_iri_to_meter_factor(units_iri)?;
    let p1 = as_point(&left)?;
    let p2 = as_point(&right)?;
    let meters = Haversine.distance(p1, p2);
    Some(Literal::from(meters / factor).into())
}

fn as_point(geom: &Geometry) -> Option<Point> {
    match geom {
        Geometry::Point(p) => Some(*p),
        _ => None,
    }
}

/// Serializes a geometry using the datatype of the source literal.
fn geometry_to_term(geom: &Geometry, source: &Term) -> Option<Term> {
    let Term::Literal(source) = source else {
        return None;
    };
    if *source.datatype() == geosparql::WKT_LITERAL {
        Some(result_to_wkt_literal(geom).into())
    } else if *source.datatype() == geosparql::GEO_JSON_LITERAL {
        Some(result_to_geojson_literal(geom).into())
    } else {
        None
    }
}

/// <http://www.opengis.net/def/function/geosparql/length>.
fn geof_length(args: &[Term]) -> Option<Term> {
    let [left, right] = args else {
        return None;
    };
    let geom = extract_argument(left)?;
    let units_iri = extract_units_iri(right)?;
    let factor = length_iri_to_meter_factor(units_iri)?;
    let metres = match &geom {
        Geometry::Line(l) => Haversine.length(l),
        Geometry::LineString(ls) => Haversine.length(ls),
        Geometry::MultiLineString(mls) => Haversine.length(mls),
        Geometry::Polygon(p) => polygon_perimeter(p),
        Geometry::MultiPolygon(mp) => mp.iter().map(polygon_perimeter).sum(),
        Geometry::Rect(r) => polygon_perimeter(&r.to_polygon()),
        Geometry::Triangle(t) => polygon_perimeter(&t.to_polygon()),
        Geometry::Point(_) | Geometry::MultiPoint(_) => 0.,
        Geometry::GeometryCollection(_) => return None,
    };
    Some(Literal::from(metres / factor).into())
}

/// <http://www.opengis.net/def/function/geosparql/envelope>.
fn geof_envelope(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    let rect = geom.bounding_rect()?;
    geometry_to_term(&Geometry::Polygon(rect.to_polygon()), arg)
}

/// <http://www.opengis.net/def/function/geosparql/centroid>.
fn geof_centroid(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    let point = geom.centroid()?;
    geometry_to_term(&Geometry::Point(point), arg)
}

/// <http://www.opengis.net/def/function/geosparql/convexHull>.
fn geof_convex_hull(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    let hull = geom.convex_hull();
    geometry_to_term(&Geometry::Polygon(hull), arg)
}

/// <http://www.opengis.net/def/function/geosparql/getSRID>.
fn geof_get_srid(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    extract_argument(arg)?;
    Some(Literal::new_typed_unchecked(CRS84_URI, xsd::ANY_URI).into())
}

/// <http://www.opengis.net/def/function/geosparql/isEmpty>.
fn geof_is_empty(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    Some(Literal::from(geom.is_empty()).into())
}

/// <http://www.opengis.net/def/function/geosparql/isSimple>.
fn geof_is_simple(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    Some(Literal::from(geom.is_valid()).into())
}

/// Map a `geo` dimensions value to the OGC integer code.
///
/// Follows the SFA convention of returning minus one for empty geometries.
fn dim_to_int(d: Dimensions) -> i64 {
    match d {
        Dimensions::Empty => -1,
        Dimensions::ZeroDimensional => 0,
        Dimensions::OneDimensional => 1,
        Dimensions::TwoDimensional => 2,
    }
}

/// <http://www.opengis.net/def/function/geosparql/dimension>.
fn geof_dimension(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    Some(Literal::from(dim_to_int(geom.dimensions())).into())
}

/// <http://www.opengis.net/def/function/geosparql/coordinateDimension>.
fn geof_coordinate_dimension(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    extract_argument(arg)?;
    Some(Literal::from(2_i64).into())
}

/// <http://www.opengis.net/def/function/geosparql/spatialDimension>.
fn geof_spatial_dimension(args: &[Term]) -> Option<Term> {
    // The geometry representation stores only XY coordinates.
    geof_coordinate_dimension(args)
}

/// <http://www.opengis.net/def/function/geosparql/asGeoJSON>.
fn geof_as_geojson(args: &[Term]) -> Option<Term> {
    let [arg] = args else {
        return None;
    };
    let geom = extract_argument(arg)?;
    Some(result_to_geojson_literal(&geom).into())
}

/// Extract a `Polygon` or `MultiPolygon` as a `MultiPolygon` for boolean
/// operations. Returns `None` for non polygonal geometries.
fn as_multi_polygon(geom: Geometry) -> Option<MultiPolygon> {
    match geom {
        Geometry::Polygon(p) => Some(MultiPolygon::new(vec![p])),
        Geometry::MultiPolygon(mp) => Some(mp),
        _ => None,
    }
}

/// <http://www.opengis.net/def/function/geosparql/intersection>.
fn geof_intersection(args: &[Term]) -> Option<Term> {
    polygon_operation(args, OpType::Intersection)
}

/// <http://www.opengis.net/def/function/geosparql/union>.
fn geof_union(args: &[Term]) -> Option<Term> {
    polygon_operation(args, OpType::Union)
}

/// <http://www.opengis.net/def/function/geosparql/difference>.
fn geof_difference(args: &[Term]) -> Option<Term> {
    polygon_operation(args, OpType::Difference)
}

/// <http://www.opengis.net/def/function/geosparql/symDifference>.
fn geof_sym_difference(args: &[Term]) -> Option<Term> {
    polygon_operation(args, OpType::Xor)
}

fn polygon_operation(args: &[Term], operation: OpType) -> Option<Term> {
    let [left, right] = args else {
        return None;
    };
    let a = as_multi_polygon(extract_argument(left)?)?;
    let b = as_multi_polygon(extract_argument(right)?)?;
    geometry_to_term(&Geometry::MultiPolygon(a.boolean_op(&b, operation)), left)
}

/// <http://www.opengis.net/def/function/geosparql/relate>.
fn geof_relate(args: &[Term]) -> Option<Term> {
    let [geometries @ .., Term::Literal(pattern)] = args else {
        return None;
    };
    match_relation(geometries, pattern.value())
}

/// <http://www.opengis.net/def/function/geosparql/perimeter>.
fn geof_perimeter(args: &[Term]) -> Option<Term> {
    geof_length(args)
}

fn polygon_perimeter(p: &Polygon) -> f64 {
    let mut total = Haversine.length(p.exterior());
    for interior in p.interiors() {
        total += Haversine.length(interior);
    }
    total
}

/// <http://www.opengis.net/def/function/geosparql/ehEquals>.
fn geof_eh_equals(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_equal_topo)
}

/// <http://www.opengis.net/def/function/geosparql/ehDisjoint>.
fn geof_eh_disjoint(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_disjoint)
}

/// <http://www.opengis.net/def/function/geosparql/ehMeet>.
fn geof_eh_meet(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_touches)
}

/// <http://www.opengis.net/def/function/geosparql/ehOverlap>.
fn geof_eh_overlap(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_overlaps)
}

/// <http://www.opengis.net/def/function/geosparql/ehCovers>.
fn geof_eh_covers(args: &[Term]) -> Option<Term> {
    match_relation(args, "T*TFT*FF*")
}

/// <http://www.opengis.net/def/function/geosparql/ehCoveredBy>.
fn geof_eh_covered_by(args: &[Term]) -> Option<Term> {
    match_relation(args, "TFF*TFT**")
}

/// <http://www.opengis.net/def/function/geosparql/ehInside>.
fn geof_eh_inside(args: &[Term]) -> Option<Term> {
    match_relation(args, "TFF*FFT**")
}

/// <http://www.opengis.net/def/function/geosparql/ehContains>.
fn geof_eh_contains(args: &[Term]) -> Option<Term> {
    match_relation(args, "T*TFF*FF*")
}

/// <http://www.opengis.net/def/function/geosparql/rcc8eq>.
fn geof_rcc8_eq(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_equal_topo)
}

/// <http://www.opengis.net/def/function/geosparql/rcc8dc>.
fn geof_rcc8_dc(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_disjoint)
}

/// <http://www.opengis.net/def/function/geosparql/rcc8ec>.
fn geof_rcc8_ec(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_touches)
}

/// <http://www.opengis.net/def/function/geosparql/rcc8po>.
fn geof_rcc8_po(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_overlaps)
}

fn boundaries_touch(matrix: &IntersectionMatrix) -> bool {
    matrix.get(CoordPos::OnBoundary, CoordPos::OnBoundary) != Dimensions::Empty
}

/// <http://www.opengis.net/def/function/geosparql/rcc8tpp>.
fn geof_rcc8_tpp(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, |m| {
        m.is_coveredby() && !m.is_equal_topo() && boundaries_touch(m)
    })
}

/// <http://www.opengis.net/def/function/geosparql/rcc8ntpp>.
fn geof_rcc8_ntpp(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, |m| {
        m.is_coveredby() && !m.is_equal_topo() && !boundaries_touch(m)
    })
}

/// <http://www.opengis.net/def/function/geosparql/rcc8tppi>.
fn geof_rcc8_tppi(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, |m| {
        m.is_covers() && !m.is_equal_topo() && boundaries_touch(m)
    })
}

/// <http://www.opengis.net/def/function/geosparql/rcc8ntppi>.
fn geof_rcc8_ntppi(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, |m| {
        m.is_covers() && !m.is_equal_topo() && !boundaries_touch(m)
    })
}

/// <http://www.opengis.net/def/function/geosparql/sfEquals>.
fn geof_sf_equals(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_equal_topo)
}

/// <http://www.opengis.net/def/function/geosparql/sfDisjoint>.
fn geof_sf_disjoint(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_disjoint)
}

/// <http://www.opengis.net/def/function/geosparql/sfIntersects>.
fn geof_sf_intersects(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_intersects)
}

/// <http://www.opengis.net/def/function/geosparql/sfTouches>.
fn geof_sf_touches(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_touches)
}

/// <http://www.opengis.net/def/function/geosparql/sfCrosses>.
fn geof_sf_crosses(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_crosses)
}

/// <http://www.opengis.net/def/function/geosparql/sfWithin>.
fn geof_sf_within(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_within)
}

/// <http://www.opengis.net/def/function/geosparql/sfContains>.
fn geof_sf_contains(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_contains)
}

/// <http://www.opengis.net/def/function/geosparql/sfOverlaps>.
fn geof_sf_overlaps(args: &[Term]) -> Option<Term> {
    evaluate_relation(args, IntersectionMatrix::is_overlaps)
}

fn evaluate_relation(
    args: &[Term],
    predicate: impl FnOnce(&IntersectionMatrix) -> bool,
) -> Option<Term> {
    Some(Literal::from(predicate(&intersection_matrix(args)?)).into())
}

fn match_relation(args: &[Term], pattern: &str) -> Option<Term> {
    let matches = intersection_matrix(args)?.matches(pattern).ok()?;
    Some(Literal::from(matches).into())
}

fn intersection_matrix(args: &[Term]) -> Option<IntersectionMatrix> {
    let [left, right] = args else {
        return None;
    };
    Some(extract_argument(left)?.relate(&extract_argument(right)?))
}
