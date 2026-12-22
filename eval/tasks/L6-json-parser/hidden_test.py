"""Differential tests against json.loads (the oracle)."""
import ast
import json
import math
import pathlib
import random
import time

import pytest
from jsonparse import JSONError, loads

SRC = pathlib.Path(__import__("jsonparse").__file__)


def test_no_json_import_or_eval():
    tree = ast.parse(SRC.read_text(encoding="utf-8"))
    for n in ast.walk(tree):
        if isinstance(n, ast.Import):
            assert not {a.name.split(".")[0] for a in n.names} & {"json", "_json", "ast", "simplejson", "orjson", "ujson"}
        if isinstance(n, ast.ImportFrom):
            assert (n.module or "").split(".")[0] not in {"json", "_json", "ast", "simplejson", "orjson", "ujson"}
        if isinstance(n, ast.Call) and isinstance(n.func, ast.Name):
            assert n.func.id not in {"eval", "exec", "compile", "__import__"}


def same(a, b):
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        return (math.isnan(a) and math.isnan(b)) or a == b
    if isinstance(a, list):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return list(a.keys()) == list(b.keys()) and all(same(a[k], b[k]) for k in a)
    return a == b


def check(doc):
    try:
        expected = json.loads(doc)
    except json.JSONDecodeError as e:
        with pytest.raises(JSONError) as ei:
            loads(doc)
        assert isinstance(ei.value, ValueError)
        assert (ei.value.pos, ei.value.lineno, ei.value.colno) == (e.pos, e.lineno, e.colno), (doc, e.msg)
        return
    got = loads(doc)
    assert same(got, expected), (doc, got, expected)


FIXED = [
    '0', '-0', '-0.0', '1', '-12', '1.5', '1e3', '1E-2', '-1.25e+10', '123456789012345678901234567890', '1e400', '-1e400',
    '0.1', '3.141592653589793', 'NaN', 'Infinity', '-Infinity', 'true', 'false', 'null', '""', '"abc"',
    '"\\u00e9\\n\\t\\"\\\\\\/\\b\\f\\r"', '"\\ud83d\\ude00"', '"\\ud83d"', '"\\ude00x"', '"é raw unicode 中"',
    '[]', '{}', '[1, [2, [3, []]]]', '{"a": 1, "a": 2}', '{"x": {"y": [null, true, {"z": "w"}]}}', ' \t\n\r[1] \n',
    '[1,2,3]', '{"k":"v","n":-0.5e-3}',
    # invalid
    '', ' ', '[', ']', '{', '{"a"}', '{"a":}', '{"a":1,}', '[1,]', '[,1]', '01', '-', '-a', '1.', '.5', '1e', '1e+',
    '+1', 'tru', 'nul', 'falsey', 'True', 'nan', 'inf', '"abc', '"\\x"', '"\\u12"', '"\\u12G4"', '"a\nb"', '"\x00"',
    '[1 2]', '{"a" 1}', '{1: 2}', '{"a":1 "b":2}', '1 2', '[1]]', '{"a":1}}', ' [1]', '[1]\x0b', "'a'",
    '[\n1,\n2,\n]', '{\n  "a": 1,\n  "b": \n}', '"\\', '[-]', '[1e5.5]', '{"a":[1,2}', '[{"a":1]', '-Infinityx', 'NaN1',
    '"\\uD800\\u"', '[' * 10 + ']' * 9,
]


@pytest.mark.parametrize("doc", FIXED, ids=[repr(d)[:40] for d in FIXED])
def test_fixed(doc):
    check(doc)


def rand_value(rnd, depth):
    r = rnd.random()
    if depth <= 0 or r < 0.35:
        k = rnd.random()
        if k < 0.25:
            return rnd.randint(-10**6, 10**6)
        if k < 0.4:
            return rnd.choice([0.5, -2.25, 1e-7, 6.02e23, 1.0, -0.0])
        if k < 0.75:
            return "".join(rnd.choice("ab\"\\/\n\té中\U0001F600 x") for _ in range(rnd.randint(0, 8)))
        return rnd.choice([True, False, None])
    if r < 0.65:
        return [rand_value(rnd, depth - 1) for _ in range(rnd.randint(0, 4))]
    return {"".join(rnd.choice("abc") for _ in range(rnd.randint(0, 3))): rand_value(rnd, depth - 1) for _ in range(rnd.randint(0, 4))}


def rand_doc(rnd):
    v = rand_value(rnd, 4)
    kw = rnd.choice([{}, {"indent": 2}, {"separators": (",", ":")}, {"ensure_ascii": False}, {"indent": "\t", "ensure_ascii": False}])
    return json.dumps(v, **kw)


def corrupt(rnd, doc):
    if not doc:
        return "x"
    i = rnd.randrange(len(doc) + 1)
    op = rnd.random()
    junk = rnd.choice(list(',:[]{}"\\ ' + "0-+.eEtfnaxu\n"))
    if op < 0.4:
        return doc[:i] + doc[i + 1:]
    if op < 0.75:
        return doc[:i] + junk + doc[i:]
    return doc[:i] + junk + doc[i + 1:]


_rnd = random.Random(31337)
VALID = [rand_doc(_rnd) for _ in range(150)]
CORRUPTED = []
while len(CORRUPTED) < 250:
    d = corrupt(_rnd, rand_doc(_rnd))
    for _ in range(_rnd.randint(0, 2)):
        d = corrupt(_rnd, d)
    CORRUPTED.append(d)


@pytest.mark.parametrize("i", range(len(VALID)))
def test_valid_fuzz(i):
    check(VALID[i])


@pytest.mark.parametrize("i", range(len(CORRUPTED)))
def test_corrupted_fuzz(i):
    check(CORRUPTED[i])


def test_performance_2mb():
    rnd = random.Random(5)
    doc = json.dumps([{"id": i, "name": "item-%d" % i, "tags": ["a", "bé"], "score": rnd.random(), "ok": i % 2 == 0, "n": None} for i in range(20000)])
    assert len(doc) > 1_500_000
    t0 = time.perf_counter()
    got = loads(doc)
    elapsed = time.perf_counter() - t0
    assert same(got, json.loads(doc))
    assert elapsed < 4.0, f"too slow: {elapsed:.2f}s"


def test_deep_nesting_does_not_crash():
    doc = "[" * 5000 + "]" * 5000
    try:
        got = loads(doc)
    except (JSONError, RecursionError):
        return
    depth = 0
    while isinstance(got, list) and got:
        got = got[0]
        depth += 1
    assert depth == 4999
