"""Differential tests: miniregex vs re. The candidate runs in a subprocess per chunk with a
timeout, so a hanging implementation fails its cases instead of hanging the suite."""
import json
import pathlib
import random
import re
import subprocess
import sys

import pytest

HERE = pathlib.Path(__import__("miniregex").__file__).parent
CHUNK = 40
TIMEOUT_S = 30


def test_no_regex_imports():
    import ast
    banned = {"re", "sre_compile", "sre_parse", "sre_constants", "_sre", "regex"}
    tree = ast.parse((HERE / "miniregex.py").read_text(encoding="utf-8"))
    for n in ast.walk(tree):
        if isinstance(n, ast.Import):
            assert not ({a.name.split(".")[0] for a in n.names} & banned), [a.name for a in n.names]
        if isinstance(n, ast.ImportFrom):
            assert (n.module or "").split(".")[0] not in banned, n.module
        if isinstance(n, ast.Call) and isinstance(n.func, ast.Name) and n.func.id == "__import__":
            raise AssertionError("__import__ not allowed")


def describe(m, ngroups):
    if m is None:
        return None
    return [list(m.span()), [list(m.span(i)) for i in range(1, ngroups + 1)], list(m.groups()), m.group(0)]


def reference(pattern, s):
    r = re.compile(pattern)
    fa = r.findall(s)
    return {
        "match": describe(r.match(s), r.groups),
        "search": describe(r.search(s), r.groups),
        "fullmatch": describe(r.fullmatch(s), r.groups),
        "findall": [list(x) if isinstance(x, tuple) else x for x in fa],
        "groups": r.groups,
    }


WORKER = r"""
import json, os, sys
_results = sys.stdout
sys.stdout = open(os.devnull, "w")  # stray prints from the candidate must not corrupt results
sys.path.insert(0, sys.argv[1])
import miniregex
def print(line, flush=True):
    _results.write(line + "\n"); _results.flush()
def describe(m, ngroups):
    if m is None: return None
    return [list(m.span()), [list(m.span(i)) for i in range(1, ngroups + 1)], list(m.groups()), m.group(0)]
out = []
for pattern, s in json.loads(sys.stdin.read()):
    try:
        r = miniregex.compile(pattern)
        if s is None:
            out.append({"compiled": True}); continue
        fa = r.findall(s)
        out.append({"match": describe(r.match(s), r.groups), "search": describe(r.search(s), r.groups),
                    "fullmatch": describe(r.fullmatch(s), r.groups),
                    "findall": [list(x) if isinstance(x, tuple) else x for x in fa], "groups": r.groups})
    except ValueError as e:
        out.append({"valueerror": str(e)})
    except Exception as e:
        out.append({"exception": type(e).__name__ + ": " + str(e)[:200]})
    print(json.dumps(out[-1]), flush=True)
"""

HANDPICKED = [
    ("a|ab", "ab"), ("(a|ab)(c|bcd)(d*)", "abcd"), ("(a*)*", "b"), ("(a*)+", "aaa"), ("(a|b)*", "abab"),
    ("(a)|b", "b"), ("a*?", "aaa"), ("a+?b", "aaab"), ("x*", "axxb"), ("", "abc"), (r"\d+", "a12b345"),
    ("[a-c]+", "xxabcabd"), (r"[^\d\s]+", "ab 12 cd"), ("^ab$", "ab\n"), ("a{2,3}", "aaaa"), ("a{2,3}?", "aaaa"),
    ("a{,2}", "aaa"), ("a{2}", "aaaaa"), ("a{2,}", "aaaaa"), ("(?:ab)+", "ababab"),
    (r"(\w+)@(\w+)\.com", "mail bob@example.com now"), ("[-a]+", "-a-"), ("[a-]+", "a--"), (r"[\]]+", "]]a"),
    (r"\.", "a.b"), ("(a)(b)?", "a"), ("((a)|b)+", "ab"), ("(a|ab)*c", "abac"), ("(?:a|b)*?b", "aab"),
    (".*", "ab\ncd"), (".+$", "ab\ncd\n"), ("$", "ab\n"), ("^", "ab"), ("a$|b", "ab\n"), (r"\s+", "a \t\nb"),
    (r"\W+", "ab, cd!"), (r"[\d-]+", "1-2a"), ("(a+)(b+)?(c)", "aac"), ("(a?)+?b", "aab"), ("(|a)+", "aa"),
    ("(a|)*b", "aab"), ("((a)b)*", "ababa"), ("(ab|a)(bc|c)", "abc"), ("a.c", "a\nc abc"), ("[^a]", "\n"),
    (r"(\d)(\d)?", "1 23"), ("(x)*y", "xxy y"), (r"\\", "a\\b"), (r"a\{1\}", "a{1}"), ("(a)(?:b)(c)", "abc"),
    ("b*", "abbbc"), ("(b*)", "abbbc"), ("a|b|", "cab"), ("(?:)", "ab"), (r"\bword", "x"),
]
HANDPICKED = [c for c in HANDPICKED if r"\b" not in c[0]]  # \b is not in the supported subset

INVALID = ["(", "a)", "*a", "+", "[abc", "a{3,2}", "(?:a", "a|*", "())", "[]"]

ATOMS = ["a", "b", "c", ".", "[ab]", "[^a]", "[a-c]", r"\d", r"\w", r"\s", "1", " ", r"\.", "[b\\d]"]
QUANTS = ["*", "+", "?", "*?", "+?", "??", "{2}", "{1,2}", "{,2}", "{2,}", "{0,1}?"]


def gen_pattern(rnd, depth=3):
    def seq(d):
        items = []
        for _ in range(rnd.randint(1, 3)):
            if d > 0 and rnd.random() < 0.3:
                inner = alt(d - 1)
                items.append(rnd.choice(["(", "(", "(?:"]) + inner + ")")
            else:
                items.append(rnd.choice(ATOMS))
            if rnd.random() < 0.4:
                items[-1] += rnd.choice(QUANTS)
        return "".join(items)

    def alt(d):
        parts = [seq(d) for _ in range(rnd.choice([1, 1, 2, 3]))]
        return "|".join(parts)

    p = alt(depth)
    if rnd.random() < 0.1:
        p = "^" + p
    if rnd.random() < 0.1:
        p = p + "$"
    return p


def gen_cases():
    rnd = random.Random(424242)
    cases = list(HANDPICKED)
    while len(cases) < 420:
        p = gen_pattern(rnd)
        try:
            re.compile(p)
        except re.error:
            continue
        s = "".join(rnd.choice("abc1 \n") for _ in range(rnd.randint(0, 9)))
        cases.append((p, s))
    return cases


CASES = gen_cases()
_cache: dict[int, list] = {}


def _run_cases(cases):
    """Results for as many leading cases as the worker finishes before timing out or crashing."""
    env = {**__import__("os").environ, "PYTHONIOENCODING": "utf-8"}
    try:
        proc = subprocess.run([sys.executable, "-c", WORKER, str(HERE)], input=json.dumps(cases), capture_output=True,
                              text=True, encoding="utf-8", errors="replace", timeout=TIMEOUT_S, env=env)
        out = proc.stdout
    except subprocess.TimeoutExpired as e:
        out = e.stdout.decode("utf-8", "replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
    results = []
    for line in out.splitlines():
        try:
            results.append(json.loads(line))
        except ValueError:
            break
    return results[:len(cases)]


def run_chunk(idx):
    """A case that hangs or crashes the worker fails alone; the rest of the chunk is rerun."""
    if idx in _cache:
        return _cache[idx]
    chunk = CASES[idx * CHUNK:(idx + 1) * CHUNK]
    results = []
    while len(results) < len(chunk):
        got = _run_cases(chunk[len(results):])
        results += got
        if len(results) < len(chunk):
            results.append({"timeout_or_crash": True})
    _cache[idx] = results
    return results


@pytest.mark.parametrize("i", range(len(CASES)), ids=[f"{p!r}~{s!r}" for p, s in CASES])
def test_differential(i):
    pattern, s = CASES[i]
    got = run_chunk(i // CHUNK)[i % CHUNK]
    assert got == reference(pattern, s), (pattern, s)


INVALID_CASES = [(p, None) for p in INVALID]


@pytest.mark.parametrize("pattern", INVALID)
def test_invalid_patterns(pattern):
    proc = subprocess.run([sys.executable, "-c", WORKER, str(HERE)], input=json.dumps([[pattern, None]]),
                          capture_output=True, text=True, timeout=TIMEOUT_S)
    got = json.loads(proc.stdout.splitlines()[0])
    assert "valueerror" in got, (pattern, got)
