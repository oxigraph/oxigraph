PREFIX : <http://example.com/>
BASE <http://example.com/first/>

INSERT { :first :p ?iri }
WHERE { BIND(IRI("item") AS ?iri) };

BASE <http://example.com/second/>

INSERT { :second :p ?iri }
WHERE { BIND(IRI("item") AS ?iri) }
