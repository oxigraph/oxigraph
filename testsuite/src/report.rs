use anyhow::Result;
use dissimilar::{Chunk, diff};
use oxigraph::model::NamedNode;
use std::fmt::{Display, Write};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

#[derive(Debug)]
pub struct TestResult {
    pub test: NamedNode,
    pub outcome: Result<()>,
    pub date: OffsetDateTime,
}

pub(super) fn rdf_diff<T: Display>(
    expected: impl IntoIterator<Item = T>,
    actual: impl IntoIterator<Item = T>,
    kind: &str,
) -> String {
    format_diff(
        &normalize_rdf_text(expected),
        &normalize_rdf_text(actual),
        kind,
    )
}

fn normalize_rdf_text(statements: impl IntoIterator<Item: Display>) -> String {
    let mut lines = statements
        .into_iter()
        .map(|statement| statement.to_string())
        .collect::<Vec<_>>();
    lines.sort_unstable();
    lines.join("\n")
}

pub(super) fn format_diff(expected: &str, actual: &str, kind: &str) -> String {
    let mut ret = String::new();
    writeln!(
        &mut ret,
        "Note: missing {kind} in yellow and extra {kind} in blue"
    )
    .unwrap();
    for seq in diff(expected, actual) {
        match seq {
            Chunk::Equal(x) => {
                write!(&mut ret, "{x}").unwrap();
            }
            Chunk::Insert(x) => {
                write!(&mut ret, "\x1B[94m{x}\x1B[0m").unwrap();
            }
            Chunk::Delete(x) => {
                write!(&mut ret, "\x1B[93m{x}\x1B[0m").unwrap();
            }
        }
    }
    ret
}

pub fn build_report(results: impl IntoIterator<Item = TestResult>) -> String {
    let mut buffer = format!(
        concat!(
            "@prefix dc: <http://purl.org/dc/terms/> .\n",
            "@prefix doap: <http://usefulinc.com/ns/doap#> .\n",
            "@prefix earl: <http://www.w3.org/ns/earl#> .\n",
            "@prefix foaf: <http://xmlns.com/foaf/0.1/> .\n",
            "@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n",
            "@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\n",
            "<> foaf:primaryTopic <http://oxigraph.org/> ;\n",
            "\tdc:issued \"{issued}\"^^xsd:dateTime ;\n",
            "\tfoaf:maker <https://thomas.pellissier-tanon.fr/#me> .\n\n",
            "<http://oxigraph.org/> a doap:Project, earl:TestSubject, earl:Software ;\n",
            "\tdoap:name \"Oxigraph\" ;\n",
            "\tdoap:release [\n",
            "\t\tdoap:name \"Oxigraph {version}\";\n",
            "\t\tdoap:revision \"{version}\" ;\n",
            "\t] ;\n",
            "\tdoap:developer <https://thomas.pellissier-tanon.fr/#me> ;\n",
            "\tdoap:homepage <https://oxigraph.org/> ;\n",
            "\tdoap:description \"Oxigraph is an embedded triple store.\"@en ;\n",
            "\tdoap:programming-language \"Rust\" .\n\n",
            "<https://thomas.pellissier-tanon.fr/#me> a foaf:Person, earl:Assertor ;\n",
            "\tfoaf:name \"Thomas Tanon\"; \n",
            "\tfoaf:homepage <https://thomas.pellissier-tanon.fr/> .\n\n",
        ),
        issued = OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
        version = env!("CARGO_PKG_VERSION"),
    );
    for result in results {
        writeln!(
            &mut buffer,
            concat!(
                "\n[\n",
                "\ta earl:Assertion ;\n",
                "\tearl:assertedBy <https://thomas.pellissier-tanon.fr/#me> ;\n",
                "\tearl:subject <http://oxigraph.org/> ;\n",
                "\tearl:test {test} ;\n",
                "\tearl:result [\n",
                "\t\ta earl:TestResult ;\n",
                "\t\tearl:outcome earl:{outcome} ;\n",
                "\t\tdc:date \"{date}\"^^xsd:dateTime\n",
                "\t] ;\n",
                "\tearl:mode earl:automatic\n",
                "] .",
            ),
            test = result.test,
            outcome = if result.outcome.is_ok() {
                "passed"
            } else {
                "failed"
            },
            date = result.date.format(&Rfc3339).unwrap(),
        )
        .unwrap();
    }
    buffer
}
