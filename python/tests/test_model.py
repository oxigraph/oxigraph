import copy
import math
import pickle
import unittest

from pyoxigraph import (
    BaseDirection,
    BlankNode,
    CanonicalizationAlgorithm,
    Dataset,
    DefaultGraph,
    Literal,
    NamedNode,
    Quad,
    Triple,
    Variable,
)

XSD_STRING = NamedNode("http://www.w3.org/2001/XMLSchema#string")
XSD_INTEGER = NamedNode("http://www.w3.org/2001/XMLSchema#integer")
XSD_DOUBLE = NamedNode("http://www.w3.org/2001/XMLSchema#double")
XSD_BOOLEAN = NamedNode("http://www.w3.org/2001/XMLSchema#boolean")
RDF_LANG_STRING = NamedNode("http://www.w3.org/1999/02/22-rdf-syntax-ns#langString")
RDF_DIR_LANG_STRING = NamedNode("http://www.w3.org/1999/02/22-rdf-syntax-ns#dirLangString")


class TestNamedNode(unittest.TestCase):
    def test_constructor(self) -> None:
        self.assertEqual(NamedNode("http://foo").value, "http://foo")

    def test_string(self) -> None:
        self.assertEqual(str(NamedNode("http://foo")), "<http://foo>")

    def test_equal(self) -> None:
        self.assertEqual(NamedNode("http://foo"), NamedNode("http://foo"))
        self.assertNotEqual(NamedNode("http://foo"), NamedNode("http://bar"))

    def test_pickle(self) -> None:
        node = NamedNode("http://foo")
        self.assertEqual(pickle.loads(pickle.dumps(node)), node)
        self.assertEqual(copy.copy(node), node)
        self.assertEqual(copy.deepcopy(node), node)

    def test_basic_match(self) -> None:
        match NamedNode("http://foo"):
            case NamedNode("http://foo"):
                pass
            case _:
                self.fail("Expected NamedNode pattern to match")

    def test_wildcard_match(self) -> None:
        match NamedNode("http://foo"):
            case NamedNode(_):
                pass
            case _:
                self.fail("Expected NamedNode pattern to match")


class TestBlankNode(unittest.TestCase):
    def test_constructor(self) -> None:
        self.assertEqual(BlankNode("foo").value, "foo")
        self.assertNotEqual(BlankNode(), BlankNode())

    def test_string(self) -> None:
        self.assertEqual(str(BlankNode("foo")), "_:foo")

    def test_equal(self) -> None:
        self.assertEqual(BlankNode("foo"), BlankNode("foo"))
        self.assertNotEqual(BlankNode("foo"), BlankNode("bar"))
        self.assertNotEqual(BlankNode("foo"), NamedNode("http://foo"))
        self.assertNotEqual(NamedNode("http://foo"), BlankNode("foo"))

    def test_pickle(self) -> None:
        node = BlankNode("foo")
        self.assertEqual(pickle.loads(pickle.dumps(node)), node)
        self.assertEqual(copy.copy(node), node)
        self.assertEqual(copy.deepcopy(node), node)

        auto = BlankNode()
        self.assertEqual(pickle.loads(pickle.dumps(auto)), auto)
        self.assertEqual(copy.copy(auto), auto)
        self.assertEqual(copy.deepcopy(auto), auto)

    def test_basic_match(self) -> None:
        match BlankNode("foo"):
            case BlankNode("foo"):
                pass
            case _:
                self.fail("Expected BlankNode pattern to match")

    def test_wildcard_match(self) -> None:
        match BlankNode("foo"):
            case BlankNode(_):
                pass
            case _:
                self.fail("Expected BlankNode pattern to match")


class TestLiteral(unittest.TestCase):
    def test_constructor(self) -> None:
        self.assertEqual(Literal("foo").value, "foo")
        self.assertEqual(Literal("foo").datatype, XSD_STRING)

        self.assertEqual(Literal("foo", language="en").value, "foo")
        self.assertEqual(Literal("foo", language="en").language, "en")
        self.assertEqual(Literal("foo", language="en").datatype, RDF_LANG_STRING)

        self.assertEqual(Literal("foo", language="en", direction=BaseDirection.LTR).value, "foo")
        self.assertEqual(Literal("foo", language="en", direction=BaseDirection.LTR).language, "en")
        self.assertEqual(Literal("foo", language="en", direction=BaseDirection.LTR).direction, BaseDirection.LTR)
        self.assertEqual(Literal("foo", language="en", direction=BaseDirection.LTR).datatype, RDF_DIR_LANG_STRING)

        self.assertEqual(Literal("foo", datatype=XSD_INTEGER).value, "foo")
        self.assertEqual(Literal("foo", datatype=XSD_INTEGER).datatype, XSD_INTEGER)

        self.assertEqual(Literal(True), Literal("true", datatype=XSD_BOOLEAN))
        self.assertEqual(Literal(False), Literal("false", datatype=XSD_BOOLEAN))

        self.assertEqual(Literal(0), Literal("0", datatype=XSD_INTEGER))
        self.assertEqual(Literal(1), Literal("1", datatype=XSD_INTEGER))

        self.assertEqual(Literal(0.1), Literal("1.0E-1", datatype=XSD_DOUBLE))
        self.assertEqual(Literal(math.inf), Literal("INF", datatype=XSD_DOUBLE))
        self.assertEqual(Literal(-math.inf), Literal("-INF", datatype=XSD_DOUBLE))
        self.assertEqual(Literal(-math.nan), Literal("NaN", datatype=XSD_DOUBLE))

    def test_string(self) -> None:
        self.assertEqual(str(Literal("foo")), '"foo"')
        self.assertEqual(str(Literal("foo", language="en")), '"foo"@en')
        self.assertEqual(str(Literal("foo", language="en", direction=BaseDirection.RTL)), '"foo"@en--rtl')
        self.assertEqual(
            str(Literal("foo", datatype=XSD_INTEGER)),
            '"foo"^^<http://www.w3.org/2001/XMLSchema#integer>',
        )

    def test_equals(self) -> None:
        self.assertEqual(Literal("foo", datatype=XSD_STRING), Literal("foo"))
        self.assertEqual(
            Literal("foo", language="en", datatype=RDF_LANG_STRING),
            Literal("foo", language="en"),
        )
        self.assertEqual(
            Literal("foo", language="en", direction=BaseDirection.RTL, datatype=RDF_DIR_LANG_STRING),
            Literal("foo", language="en", direction=BaseDirection.RTL),
        )
        self.assertNotEqual(NamedNode("http://foo"), Literal("foo"))
        self.assertNotEqual(Literal("foo"), NamedNode("http://foo"))
        self.assertNotEqual(BlankNode("foo"), Literal("foo"))
        self.assertNotEqual(Literal("foo"), BlankNode("foo"))

    def test_pickle(self) -> None:
        simple = Literal("foo")
        self.assertEqual(pickle.loads(pickle.dumps(simple)), simple)
        self.assertEqual(copy.copy(simple), simple)
        self.assertEqual(copy.deepcopy(simple), simple)

        lang_tagged = Literal("foo", language="en")
        self.assertEqual(pickle.loads(pickle.dumps(lang_tagged)), lang_tagged)
        self.assertEqual(copy.copy(lang_tagged), lang_tagged)
        self.assertEqual(copy.deepcopy(lang_tagged), lang_tagged)

        dir_lang_tagged = Literal("foo", language="en", direction=BaseDirection.RTL)
        self.assertEqual(pickle.loads(pickle.dumps(dir_lang_tagged)), dir_lang_tagged)
        self.assertEqual(copy.copy(dir_lang_tagged), dir_lang_tagged)
        self.assertEqual(copy.deepcopy(dir_lang_tagged), dir_lang_tagged)

        number = Literal("1", datatype=XSD_INTEGER)
        self.assertEqual(pickle.loads(pickle.dumps(number)), number)
        self.assertEqual(copy.copy(number), number)
        self.assertEqual(copy.deepcopy(number), number)

    def test_basic_match(self) -> None:
        match Literal("foo", language="en"):
            case Literal("foo", language="en"):
                pass
            case _:
                self.fail("Expected Literal pattern to match")
        match Literal("foo", language="en", direction=BaseDirection.RTL):
            case Literal("foo", language="en", direction=BaseDirection.RTL):
                pass
            case _:
                self.fail("Expected Literal pattern to match")
        match Literal("1", datatype=XSD_INTEGER):
            case Literal("1", datatype=NamedNode("http://www.w3.org/2001/XMLSchema#integer")):
                pass
            case _:
                self.fail("Expected Literal pattern to match")

    def test_wildcard_match(self) -> None:
        match Literal("foo", language="en"):
            case Literal(_, language=_):
                pass
            case _:
                self.fail("Expected Literal pattern to match")
        match Literal("foo", language="en", direction=BaseDirection.RTL):
            case Literal(_, language=_, direction=_):
                pass
            case _:
                self.fail("Expected Literal pattern to match")
        match Literal("1", datatype=XSD_INTEGER):
            case Literal(_, datatype=_):
                pass
            case _:
                self.fail("Expected Literal pattern to match")


class TestBaseDirection(unittest.TestCase):
    def test_constructor(self) -> None:
        self.assertEqual(BaseDirection("ltr"), BaseDirection.LTR)
        self.assertEqual(BaseDirection("rtl"), BaseDirection.RTL)

    def test_string(self) -> None:
        self.assertEqual(str(BaseDirection("ltr")), "ltr")

    def test_equal(self) -> None:
        self.assertEqual(BaseDirection("rtl"), BaseDirection("rtl"))
        self.assertNotEqual(BaseDirection("rtl"), BaseDirection("ltr"))

    def test_pickle(self) -> None:
        v = BaseDirection("rtl")
        self.assertEqual(pickle.loads(pickle.dumps(v)), v)
        self.assertEqual(copy.copy(v), v)
        self.assertEqual(copy.deepcopy(v), v)

    def test_basic_match(self) -> None:
        match BaseDirection("rtl"):
            case BaseDirection("rtl"):
                pass
            case _:
                self.fail("Expected BaseDirection pattern to match")

    def test_wildcard_match(self) -> None:
        match BaseDirection("rtl"):
            case BaseDirection(_):
                pass
            case _:
                self.fail("Expected BaseDirection pattern to match")


class TestTriple(unittest.TestCase):
    def test_constructor(self) -> None:
        t = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
        )
        self.assertEqual(t.subject, NamedNode("http://example.com/s"))
        self.assertEqual(t.predicate, NamedNode("http://example.com/p"))
        self.assertEqual(t.object, NamedNode("http://example.com/o"))

    def test_rdf_star_constructor(self) -> None:
        t = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            Triple(
                NamedNode("http://example.com/os"),
                NamedNode("http://example.com/op"),
                NamedNode("http://example.com/oo"),
            ),
        )
        self.assertEqual(t.subject, NamedNode("http://example.com/s"))
        self.assertEqual(t.predicate, NamedNode("http://example.com/p"))
        self.assertEqual(
            t.object,
            Triple(
                NamedNode("http://example.com/os"),
                NamedNode("http://example.com/op"),
                NamedNode("http://example.com/oo"),
            ),
        )

    def test_mapping(self) -> None:
        t = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
        )
        self.assertEqual(t[0], NamedNode("http://example.com/s"))
        self.assertEqual(t[1], NamedNode("http://example.com/p"))
        self.assertEqual(t[2], NamedNode("http://example.com/o"))

    def test_destruct(self) -> None:
        (s, p, o) = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
        )
        self.assertEqual(s, NamedNode("http://example.com/s"))
        self.assertEqual(p, NamedNode("http://example.com/p"))
        self.assertEqual(o, NamedNode("http://example.com/o"))

    def test_string(self) -> None:
        self.assertEqual(
            str(
                Triple(
                    NamedNode("http://example.com/s"),
                    NamedNode("http://example.com/p"),
                    NamedNode("http://example.com/o"),
                )
            ),
            "<http://example.com/s> <http://example.com/p> <http://example.com/o>",
        )

    def test_equals(self) -> None:
        t = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
        )
        self.assertEqual(
            t,
            Triple(
                NamedNode("http://example.com/s"),
                NamedNode("http://example.com/p"),
                NamedNode("http://example.com/o"),
            ),
        )
        self.assertNotEqual(
            t,
            Triple(
                NamedNode("http://example.com/s"),
                NamedNode("http://example.com/p"),
                NamedNode("http://example.com/s"),
            ),
        )
        self.assertNotEqual(t, NamedNode("http://foo"))
        self.assertNotEqual(t, BlankNode("foo"))
        self.assertNotEqual(t, Literal("foo"))
        self.assertNotEqual(t, DefaultGraph())
        self.assertNotEqual(NamedNode("http://foo"), t)
        self.assertNotEqual(BlankNode("foo"), t)
        self.assertNotEqual(Literal("foo"), t)
        self.assertNotEqual(DefaultGraph(), t)

    def test_pickle(self) -> None:
        triple = Triple(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
        )
        self.assertEqual(pickle.loads(pickle.dumps(triple)), triple)
        self.assertEqual(copy.copy(triple), triple)
        self.assertEqual(copy.deepcopy(triple), triple)

    def test_match(self) -> None:
        match Triple(
            NamedNode("http://example.com/s"), NamedNode("http://example.com/p"), NamedNode("http://example.com/o")
        ):
            case Triple(NamedNode("http://example.com/s"), NamedNode(_), _):
                pass
            case _:
                self.fail("Expected Triple pattern to match")


class TestDefaultGraph(unittest.TestCase):
    def test_equal(self) -> None:
        self.assertEqual(DefaultGraph(), DefaultGraph())
        self.assertNotEqual(DefaultGraph(), NamedNode("http://bar"))

    def test_pickle(self) -> None:
        self.assertEqual(pickle.loads(pickle.dumps(DefaultGraph())), DefaultGraph())
        self.assertEqual(copy.copy(DefaultGraph()), DefaultGraph())
        self.assertEqual(copy.deepcopy(DefaultGraph()), DefaultGraph())

    def test_match(self) -> None:
        match DefaultGraph():
            case DefaultGraph():
                pass
            case _:
                self.fail("Expected DefaultGraph pattern to match")


class TestQuad(unittest.TestCase):
    def test_constructor(self) -> None:
        t = Quad(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
            NamedNode("http://example.com/g"),
        )
        self.assertEqual(t.subject, NamedNode("http://example.com/s"))
        self.assertEqual(t.predicate, NamedNode("http://example.com/p"))
        self.assertEqual(t.object, NamedNode("http://example.com/o"))
        self.assertEqual(t.graph_name, NamedNode("http://example.com/g"))
        self.assertEqual(
            t.triple,
            Triple(
                NamedNode("http://example.com/s"),
                NamedNode("http://example.com/p"),
                NamedNode("http://example.com/o"),
            ),
        )
        self.assertEqual(
            Quad(
                NamedNode("http://example.com/s"),
                NamedNode("http://example.com/p"),
                NamedNode("http://example.com/o"),
            ),
            Quad(
                NamedNode("http://example.com/s"),
                NamedNode("http://example.com/p"),
                NamedNode("http://example.com/o"),
                DefaultGraph(),
            ),
        )

    def test_mapping(self) -> None:
        t = Quad(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
            NamedNode("http://example.com/g"),
        )
        self.assertEqual(t[0], NamedNode("http://example.com/s"))
        self.assertEqual(t[1], NamedNode("http://example.com/p"))
        self.assertEqual(t[2], NamedNode("http://example.com/o"))
        self.assertEqual(t[3], NamedNode("http://example.com/g"))

    def test_destruct(self) -> None:
        (s, p, o, g) = Quad(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
            NamedNode("http://example.com/g"),
        )
        self.assertEqual(s, NamedNode("http://example.com/s"))
        self.assertEqual(p, NamedNode("http://example.com/p"))
        self.assertEqual(o, NamedNode("http://example.com/o"))
        self.assertEqual(g, NamedNode("http://example.com/g"))

    def test_string(self) -> None:
        self.assertEqual(
            str(
                Triple(
                    NamedNode("http://example.com/s"),
                    NamedNode("http://example.com/p"),
                    NamedNode("http://example.com/o"),
                )
            ),
            "<http://example.com/s> <http://example.com/p> <http://example.com/o>",
        )

    def test_pickle(self) -> None:
        quad = Quad(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
            NamedNode("http://example.com/g"),
        )
        self.assertEqual(pickle.loads(pickle.dumps(quad)), quad)
        self.assertEqual(copy.copy(quad), quad)
        self.assertEqual(copy.deepcopy(quad), quad)

    def test_match(self) -> None:
        match Quad(
            NamedNode("http://example.com/s"),
            NamedNode("http://example.com/p"),
            NamedNode("http://example.com/o"),
            NamedNode("http://example.com/g"),
        ):
            case Quad(NamedNode("http://example.com/s"), NamedNode(_), _, NamedNode("http://example.com/g")):
                pass
            case _:
                self.fail("Expected Quad pattern to match")


class TestDataset(unittest.TestCase):
    def test_canonicalization_complexity_limit(self) -> None:
        predicate = NamedNode("http://example.com/p")
        quads = [Quad(node, predicate, node) for node in (BlankNode("a"), BlankNode("b"))]
        dataset = Dataset(quads)
        algorithm = CanonicalizationAlgorithm.RDFC_1_0

        with self.assertRaises(RuntimeError):
            dataset.canonicalize(algorithm, complexity_limit=0)
        self.assertEqual(dataset, Dataset(quads))

        with self.assertRaises(RuntimeError):
            dataset.canonicalize_blank_nodes(algorithm, complexity_limit=0)
        mapping = dataset.canonicalize_blank_nodes(algorithm, complexity_limit=1)
        self.assertEqual(set(mapping), {BlankNode("a"), BlankNode("b")})
        unlimited_mapping = dataset.canonicalize_blank_nodes(algorithm, complexity_limit=None)
        self.assertEqual(set(unlimited_mapping.values()), set(mapping.values()))

        dataset.canonicalize(algorithm, complexity_limit=1)
        self.assertEqual(set(dataset), {Quad(node, predicate, node) for node in mapping.values()})


class TestVariable(unittest.TestCase):
    def test_constructor(self) -> None:
        self.assertEqual(Variable("foo").value, "foo")

    def test_string(self) -> None:
        self.assertEqual(str(Variable("foo")), "?foo")

    def test_equal(self) -> None:
        self.assertEqual(Variable("foo"), Variable("foo"))
        self.assertNotEqual(Variable("foo"), Variable("bar"))

    def test_pickle(self) -> None:
        v = Variable("foo")
        self.assertEqual(pickle.loads(pickle.dumps(v)), v)
        self.assertEqual(copy.copy(v), v)
        self.assertEqual(copy.deepcopy(v), v)

    def test_basic_match(self) -> None:
        match Variable("foo"):
            case Variable("foo"):
                pass
            case _:
                self.fail("Expected Variable pattern to match")

    def test_wildcard_match(self) -> None:
        match Variable("foo"):
            case Variable(_):
                pass
            case _:
                self.fail("Expected Variable pattern to match")


if __name__ == "__main__":
    unittest.main()
