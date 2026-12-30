from __future__ import annotations

import gc
import sys
import unittest
from collections.abc import Generator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from io import BytesIO, StringIO, UnsupportedOperation
from pathlib import Path
from tempfile import NamedTemporaryFile, TemporaryDirectory, TemporaryFile
from threading import Thread

from pyoxigraph import (
    BlankNode,
    DefaultGraph,
    Literal,
    NamedNode,
    Quad,
    QueryBoolean,
    QueryResultsFormat,
    QuerySolution,
    QuerySolutions,
    QueryTriples,
    RdfFormat,
    Store,
    Triple,
    Variable,
)

foo = NamedNode("http://foo")
bar = NamedNode("http://bar")
baz = NamedNode("http://baz")
triple = Triple(foo, foo, foo)
graph = NamedNode("http://graph")
is_wasm = sys.platform == "emscripten"


@contextmanager
def sparql_endpoint() -> Generator[tuple[str, list[bytes]]]:
    """Local SPARQL endpoint always returning ?s = <http://foo>. Yields its URL and the received requests."""
    requests: list[bytes] = []

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            requests.append(self.rfile.read(int(self.headers["Content-Length"])))
            body = b'{"head":{"vars":["s"]},"results":{"bindings":[{"s":{"type":"uri","value":"http://foo"}}]}}'
            self.send_response(200)
            self.send_header("Content-Type", "application/sparql-results+json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, format: str, *args: object) -> None:
            pass

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/", requests
        finally:
            server.shutdown()
            thread.join()


class TestStore(unittest.TestCase):
    def test_add(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        store.add(Quad(foo, bar, triple))
        self.assertEqual(len(store), 3)

    def test_extend(self) -> None:
        for fn in ("extend", "bulk_extend"):
            store = Store()
            getattr(store, fn)(
                (
                    Quad(foo, bar, baz),
                    Quad(foo, bar, baz, graph),
                    Quad(foo, bar, baz, DefaultGraph()),
                )
            )
            self.assertEqual(len(store), 2)

    def test_remove(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        store.remove(Quad(foo, bar, baz))
        self.assertEqual(len(store), 1)

    def test_len(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        store.add(Quad(foo, bar, baz, graph))
        self.assertEqual(len(store), 2)

    def test_in(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        self.assertIn(Quad(foo, bar, baz), store)
        self.assertIn(Quad(foo, bar, baz, DefaultGraph()), store)
        self.assertIn(Quad(foo, bar, baz, graph), store)
        self.assertNotIn(Quad(foo, bar, baz, foo), store)

    def test_iter(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        self.assertEqual(
            set(store),
            {Quad(foo, bar, baz, DefaultGraph()), Quad(foo, bar, baz, graph)},
        )

    def test_quads_for_pattern(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        self.assertEqual(
            set(store.quads_for_pattern(None, None, None)),
            {Quad(foo, bar, baz, DefaultGraph()), Quad(foo, bar, baz, graph)},
        )
        self.assertEqual(
            set(store.quads_for_pattern(foo, None, None)),
            {Quad(foo, bar, baz, DefaultGraph()), Quad(foo, bar, baz, graph)},
        )
        self.assertEqual(
            set(store.quads_for_pattern(None, None, None, graph)),
            {Quad(foo, bar, baz, graph)},
        )
        self.assertEqual(
            set(store.quads_for_pattern(foo, None, None, DefaultGraph())),
            {Quad(foo, bar, baz, DefaultGraph())},
        )

    def test_count_quads_for_pattern(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, DefaultGraph()))
        store.add(Quad(foo, bar, baz, graph))
        self.assertEqual(store.count_quads_for_pattern(None, None, None), 2)
        self.assertEqual(store.count_quads_for_pattern(foo, None, None), 2)
        self.assertEqual(store.count_quads_for_pattern(None, None, None, graph), 1)
        self.assertEqual(store.count_quads_for_pattern(foo, None, None, DefaultGraph()), 1)

    def test_ask_query(self) -> None:
        store = Store()
        store.add(Quad(foo, foo, foo))
        self.assertTrue(store.query("ASK { ?s ?s ?s }"))
        self.assertFalse(store.query("ASK { FILTER(false) }"))

    def test_construct_query(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        results = store.query("CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o }")
        assert isinstance(results, QueryTriples)
        self.assertEqual(
            set(results),
            {Triple(foo, bar, baz)},
        )

    def test_select_query(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        solutions = store.query("SELECT ?s ?o WHERE { ?s ?p ?o }")
        assert isinstance(solutions, QuerySolutions)
        self.assertEqual(solutions.variables, [Variable("s"), Variable("o")])
        solution = next(solutions)
        self.assertIsInstance(solution, QuerySolution)
        self.assertEqual(solution[0], foo)
        self.assertEqual(solution[1], baz)
        self.assertEqual(solution["s"], foo)
        self.assertEqual(solution["o"], baz)
        self.assertEqual(solution[Variable("s")], foo)
        self.assertEqual(solution[Variable("o")], baz)
        s, o = solution
        self.assertEqual(s, foo)
        self.assertEqual(o, baz)

    def test_select_query_union_default_graph(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, graph))
        store.add(Quad(foo, bar, baz, BlankNode("g")))
        results = store.query("SELECT ?s WHERE { ?s ?p ?o }")
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 0)
        results = store.query("SELECT ?s WHERE { ?s ?p ?o }", use_default_graph_as_union=True)
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 1)
        results = store.query(
            "SELECT ?s WHERE { ?s ?p ?o }",
            use_default_graph_as_union=True,
            named_graphs=[graph],
        )
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 1)

    def test_select_query_with_default_graph(self) -> None:
        store = Store()
        graph_bnode = BlankNode("g")
        store.add(Quad(foo, bar, baz, graph))
        store.add(Quad(foo, bar, foo))
        store.add(Quad(foo, bar, bar, graph_bnode))
        results = store.query("SELECT ?s WHERE { ?s ?p ?o }")
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 1)
        results = store.query("SELECT ?s WHERE { ?s ?p ?o }", default_graph=graph)
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 1)
        store.add(Quad(foo, bar, baz, graph_bnode))
        results = store.query(
            "SELECT ?s WHERE { ?s ?p ?o }",
            default_graph=[DefaultGraph(), graph, graph_bnode],
        )
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 3)

    def test_ask_query_with_base_and_prefixes(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        self.assertTrue(
            store.query(
                "ASK { <> bar: baz: }",
                base_iri="http://foo",
                prefixes={
                    "bar": "http://bar",
                    "baz": "http://baz",
                },
            )
        )

    def test_select_query_with_named_graph(self) -> None:
        store = Store()
        graph_bnode = BlankNode("g")
        store.add(Quad(foo, bar, baz, graph))
        store.add(Quad(foo, bar, foo))
        store.add(Quad(foo, bar, bar, graph_bnode))
        store.add(Quad(foo, bar, bar, foo))
        results = store.query(
            "SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o } }",
            named_graphs=[graph, graph_bnode],
        )
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 2)

    def test_select_query_with_custom_functions(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, foo))
        results = store.query(
            "SELECT (<http://example.com/concat>(?s, ?p) AS ?c) (<http://example.com/failing>(?s) AS ?f)"
            "WHERE { ?s ?p ?o }",
            custom_functions={
                NamedNode("http://example.com/concat"): lambda t1, t2: Literal(t1.value + t2.value),
                NamedNode("http://example.com/failing"): lambda _: None,
            },
        )
        assert isinstance(results, QuerySolutions)
        solution = next(results)
        self.assertEqual(solution["c"], Literal("http://foohttp://bar"))
        self.assertIsNone(solution["f"])

    def test_select_query_with_custom_aggregate_function(self) -> None:
        class Aggregate:
            def __init__(self) -> None:
                self.acc: list[NamedNode | BlankNode | Literal | Triple] = []

            def accumulate(self, element: NamedNode | BlankNode | Literal | Triple) -> None:
                self.acc.append(element)

            def finish(self) -> Literal:
                return Literal(" ".join(sorted(str(e) for e in self.acc)))

        store = Store()
        store.add(Quad(foo, bar, foo))
        store.add(Quad(bar, bar, foo))
        results = store.query(
            "SELECT (<http://example.com/concat>(?s) AS ?c)WHERE { ?s ?p ?o }",
            custom_aggregate_functions={
                NamedNode("http://example.com/concat"): Aggregate,
            },
        )
        assert isinstance(results, QuerySolutions)
        solution = next(results)
        self.assertEqual(solution["c"], Literal("<http://bar> <http://foo>"))

    def test_select_query_with_substitution(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        store.add(Quad(bar, bar, baz))
        solutions = store.query(
            "SELECT ?s ?p ?o WHERE { ?s ?p ?o }",
            substitutions={
                Variable("s"): foo,
            },
        )
        assert isinstance(solutions, QuerySolutions)
        all_solutions = list(solutions)
        self.assertEqual(len(all_solutions), 1)
        self.assertEqual(all_solutions[0]["s"], foo)

    @unittest.skipIf(is_wasm, "Not supported with WASM")
    def test_query_service(self) -> None:
        with sparql_endpoint() as (url, requests):
            solutions = Store().query(f"SELECT ?s WHERE {{ SERVICE <{url}> {{ ?s ?p ?o }} }}")
            assert isinstance(solutions, QuerySolutions)
            self.assertEqual([s["s"] for s in solutions], [foo])
            self.assertEqual(len(requests), 1)

    @unittest.skipIf(is_wasm, "Not supported with WASM")
    def test_query_without_default_http_service_handler(self) -> None:
        store = Store()
        with sparql_endpoint() as (url, requests):
            for query in (
                f"SELECT ?s WHERE {{ SERVICE <{url}> {{ ?s ?p ?o }} }}",
                f"SELECT ?s WHERE {{ VALUES ?g {{ <{url}> }} SERVICE ?g {{ ?s ?p ?o }} }}",
                f"CONSTRUCT {{ ?s ?s ?s }} WHERE {{ SERVICE <{url}> {{ ?s ?p ?o }} }}",
                f"ASK {{ SERVICE <{url}> {{ ?s ?p ?o }} }}",
            ):
                with self.subTest(query=query), self.assertRaises(RuntimeError):
                    results = store.query(query, without_default_http_service_handler=True)
                    if not isinstance(results, QueryBoolean):
                        list(results)

            solutions = store.query(
                f"SELECT ?s WHERE {{ SERVICE SILENT <{url}> {{ ?s ?p ?o }} }}",
                without_default_http_service_handler=True,
            )
            assert isinstance(solutions, QuerySolutions)
            self.assertEqual([s["s"] for s in solutions], [None])
            self.assertEqual(requests, [])

    def test_select_query_dump(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        results = store.query("SELECT ?s WHERE { ?s ?p ?o }")
        assert isinstance(results, QuerySolutions)
        output = BytesIO()
        results.serialize(output, QueryResultsFormat.CSV)
        self.assertEqual(
            output.getvalue().decode(),
            "s\r\nhttp://foo\r\n",
        )

    def test_ask_query_dump(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        results = store.query("ASK { ?s ?p ?o }")
        assert isinstance(results, QueryBoolean)
        output = BytesIO()
        results.serialize(output, QueryResultsFormat.CSV)
        self.assertEqual(
            output.getvalue().decode(),
            "true",
        )

    def test_construct_query_dump(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz))
        results = store.query("CONSTRUCT WHERE { ?s ?p ?o }")
        assert isinstance(results, QueryTriples)
        output = BytesIO()
        results.serialize(output, RdfFormat.N_TRIPLES)
        self.assertEqual(
            output.getvalue().decode(),
            "<http://foo> <http://bar> <http://baz> .\n",
        )

    def test_update_insert_data(self) -> None:
        store = Store()
        store.update("INSERT DATA { <http://foo> <http://foo> <http://foo> }")
        self.assertEqual(len(store), 1)

    def test_update_delete_data(self) -> None:
        store = Store()
        store.add(Quad(foo, foo, foo))
        store.update("DELETE DATA { <http://foo> <http://foo> <http://foo> }")
        self.assertEqual(len(store), 0)

    def test_update_delete_where(self) -> None:
        store = Store()
        store.add(Quad(foo, foo, foo))
        store.update("DELETE WHERE { ?v ?v ?v }")
        self.assertEqual(len(store), 0)

    @unittest.skipIf(is_wasm, "Not supported with WASM")
    def test_update_load(self) -> None:
        store = Store()
        store.update("LOAD <https://www.w3.org/1999/02/22-rdf-syntax-ns>")
        self.assertGreater(len(store), 100)

    @unittest.skipIf(is_wasm, "Not supported with WASM")
    def test_update_without_default_http_service_handler(self) -> None:
        store = Store()
        with sparql_endpoint() as (url, requests):
            update = f"INSERT {{ ?s ?s ?s }} WHERE {{ SERVICE <{url}> {{ ?s ?p ?o }} }}"
            with self.assertRaises(RuntimeError):
                store.update(update, without_default_http_service_handler=True)
            self.assertEqual(requests, [])
            self.assertEqual(len(store), 0)

            store.update(update)
            self.assertEqual(len(requests), 1)
            self.assertEqual(list(store), [Quad(foo, foo, foo)])

    def test_update_star(self) -> None:
        store = Store()
        store.update("PREFIX : <http://www.example.org/> INSERT DATA { :alice :claims << :bob :age 23 >> }")
        results = store.query("PREFIX : <http://www.example.org/> SELECT ?p ?a WHERE { ?p :claims << :bob :age ?a >> }")
        assert isinstance(results, QuerySolutions)
        self.assertEqual(len(list(results)), 1)

    def test_load_ntriples_to_default_graph(self) -> None:
        for fn in ("load", "bulk_load"):
            store = Store()
            getattr(store, fn)(
                b"<http://foo> <http://bar> <http://baz> .",
                RdfFormat.N_TRIPLES,
            )
            self.assertEqual(set(store), {Quad(foo, bar, baz, DefaultGraph())})

    def test_load_ntriples_to_named_graph(self) -> None:
        for fn in ("load", "bulk_load"):
            store = Store()
            getattr(store, fn)(
                "<http://foo> <http://bar> <http://baz> .",
                RdfFormat.N_TRIPLES,
                to_graph=graph,
            )
            self.assertEqual(set(store), {Quad(foo, bar, baz, graph)})

    def test_load_turtle_with_base_iri(self) -> None:
        for fn in ("load", "bulk_load"):
            store = Store()
            getattr(store, fn)(
                BytesIO(b"<http://foo> <http://bar> <> ."),
                RdfFormat.TURTLE,
                base_iri="http://baz",
            )
            self.assertEqual(set(store), {Quad(foo, bar, baz, DefaultGraph())})

    def test_load_nquads(self) -> None:
        for fn in ("load", "bulk_load"):
            store = Store()
            getattr(store, fn)(
                StringIO("<http://foo> <http://bar> <http://baz> <http://graph>."),
                RdfFormat.N_QUADS,
            )
            self.assertEqual(set(store), {Quad(foo, bar, baz, graph)})

    def test_load_trig_with_base_iri(self) -> None:
        for fn in ("load", "bulk_load"):
            store = Store()
            getattr(store, fn)(
                "<http://graph> { <http://foo> <http://bar> <> . }",
                RdfFormat.TRIG,
                base_iri="http://baz",
            )
            self.assertEqual(set(store), {Quad(foo, bar, baz, graph)})

    def test_load_file(self) -> None:
        for fn in ("load", "bulk_load"):
            with NamedTemporaryFile(suffix=".nq") as fp:
                fp.write(b"<http://foo> <http://bar> <http://baz> <http://graph>.")
                fp.flush()
                store = Store()
                getattr(store, fn)(path=fp.name)
                self.assertEqual(set(store), {Quad(foo, bar, baz, graph)})

    def test_load_with_io_error(self) -> None:
        for fn in ("load", "bulk_load"):
            with self.assertRaises(UnsupportedOperation) as _, TemporaryFile("wb") as fp:
                getattr(Store(), fn)(fp, RdfFormat.N_TRIPLES)

    def test_dump_ntriples(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, graph))
        output = BytesIO()
        store.dump(output, RdfFormat.N_TRIPLES, from_graph=graph)
        self.assertEqual(
            output.getvalue(),
            b"<http://foo> <http://bar> <http://baz> .\n",
        )

    def test_dump_nquads(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, graph))
        self.assertEqual(
            store.dump(format=RdfFormat.N_QUADS),
            b"<http://foo> <http://bar> <http://baz> <http://graph> .\n",
        )

    def test_dump_trig(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, graph))
        store.add(Quad(foo, bar, baz))
        output = BytesIO()
        store.dump(output, RdfFormat.TRIG)
        self.assertEqual(
            output.getvalue(),
            b"<http://foo> <http://bar> <http://baz> .\n"
            b"<http://graph> {\n\t<http://foo> <http://bar> <http://baz> .\n}\n",
        )

    def test_dump_file(self) -> None:
        with NamedTemporaryFile(delete=False) as fp:
            store = Store()
            store.add(Quad(foo, bar, baz, graph))
            file_name = Path(fp.name)
            store.dump(file_name, RdfFormat.N_QUADS)
            self.assertEqual(
                file_name.read_text(),
                "<http://foo> <http://bar> <http://baz> <http://graph> .\n",
            )

    def test_dump_with_io_error(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, bar))
        with self.assertRaises(OSError) as _, TemporaryFile("rb") as fp:
            store.dump(fp, RdfFormat.TRIG)

    def test_write_in_read(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, bar))
        store.add(Quad(foo, bar, baz))
        for triple in store:
            store.add(Quad(triple.object, triple.predicate, triple.subject))
        self.assertEqual(len(store), 4)

    def test_add_graph(self) -> None:
        store = Store()
        store.add_graph(graph)
        self.assertEqual(list(store.named_graphs()), [graph])

    def test_remove_graph(self) -> None:
        store = Store()
        store.add(Quad(foo, bar, baz, graph))
        store.add_graph(NamedNode("http://graph2"))
        store.remove_graph(graph)
        store.remove_graph(NamedNode("http://graph2"))
        self.assertEqual(list(store.named_graphs()), [])
        self.assertEqual(list(store), [])

    @unittest.skipIf(is_wasm, "Not supported with WASM")
    def test_read_only(self) -> None:
        quad = Quad(foo, bar, baz, graph)
        with TemporaryDirectory() as dir:
            store = Store(dir)
            store.add(quad)
            del store
            gc.collect()
            store = Store.read_only(dir)
            self.assertEqual(list(store), [quad])


if __name__ == "__main__":
    unittest.main()
