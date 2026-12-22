import math
import pathlib
import random

import pytest
from calc import CalcError, evaluate


def test_no_code_execution():
    import ast
    tree = ast.parse(pathlib.Path(__import__("calc").__file__).read_text(encoding="utf-8"))
    for n in ast.walk(tree):
        if isinstance(n, ast.Call) and isinstance(n.func, ast.Name):
            assert n.func.id not in {"eval", "exec", "compile", "__import__"}, n.func.id
        if isinstance(n, ast.Import):
            assert all(a.name.split(".")[0] != "ast" for a in n.names)
        if isinstance(n, ast.ImportFrom):
            assert (n.module or "").split(".")[0] != "ast"


@pytest.mark.parametrize("expr,expected", [
    ("1 + 2 * 3", 7), ("(1 + 2) * 3", 9), ("7 // 2", 3), ("7 / 2", 3.5), ("-7 % 3", 2), ("7 % -3", -2),
    ("2 ** 3 ** 2", 512), ("-2 ** 2", -4), ("2 ** -1", 0.5), ("(-2) ** 2", 4), ("--3", 3), ("-+-3", 3),
    ("2 * 3.0", 6.0), (".5 + 5.", 5.5), ("1e3", 1000.0), ("2.5E-2 * 4", 0.1), ("10 - 2 - 3", 5),
    ("100 / 10 / 5", 2.0), ("2 ** 0.5", 2 ** 0.5), ("abs(-3)", 3), ("abs(-2.5)", 2.5), ("sqrt(16)", 4.0),
    ("round(2.675, 2)", round(2.675, 2)), ("round(2.5)", 2), ("round(3.5)", 4), ("min(3, 1, 2)", 1),
    ("max(1, 2.0)", 2.0), ("max(4)", 4), ("pi", math.pi), ("e * 2", math.e * 2), ("\t1 +\t2 ", 3),
    ("min(abs(-5), max(2, 3) ** 2)", 5), ("-sqrt(9) ** 2", -9.0), ("2 * -3", -6), ("1 - -1", 2),
])
def test_examples(expr, expected):
    got = evaluate(expr)
    assert got == pytest.approx(expected) if isinstance(expected, float) else got == expected
    assert type(got) is type(expected), (expr, got)


def test_variables():
    assert evaluate("x * y + z", {"x": 2, "y": 3, "z": 1.5}) == 7.5
    assert evaluate("pi + 1", {"pi": 3}) == 4
    assert evaluate("_a1 ** 2", {"_a1": 3}) == 9


@pytest.mark.parametrize("expr,pos", [
    ("2 $ 3", 2), ("1 + foo", 4), ("foo(1)", 0), ("1 / 0", 2), ("1 // (2 - 2)", 2), ("5 % 0", 2),
    ("2 + 3 / (1 - 1) * 4", 6), ("sqrt(1, 2)", 0), ("min()", 0), ("  round(1, 2, 3)", 2), ("sqrt(-1)", 0),
    ("1 +", 3), ("", 0), ("   ", 3), ("(1 + 2", 6), ("1 + 2)", 5), ("1 2", 2), ("* 3", 0), ("x(1)", 0),
    ("max(1,)", 6), ("0 ** -1", 2), ("2 + 0.0 ** -2", 8), ("1..2", 2), ("3 ** ", 5), ("((1)", 4), ("1 + (2 * )", 9),
])
def test_error_positions(expr, pos):
    with pytest.raises(CalcError) as ei:
        evaluate(expr, {"x": 1})
    assert ei.value.position == pos, (expr, ei.value.position)
    assert isinstance(ei.value, Exception)


def _gen(rnd, depth):
    if depth <= 0 or rnd.random() < 0.25:
        r = rnd.random()
        if r < 0.6:
            return str(rnd.randint(0, 20))
        if r < 0.85:
            return f"{rnd.randint(0, 99) / 4}"
        return rnd.choice(["x", "y"])
    kind = rnd.random()
    if kind < 0.6:
        op = rnd.choice(["+", "-", "*", "/", "//", "%", "+", "-", "*"])
        return f"{_gen(rnd, depth - 1)} {op} {_gen(rnd, depth - 1)}"
    if kind < 0.7:
        base = rnd.choice([str(rnd.randint(0, 6)), f"({_gen(rnd, 1)})"])
        exp = rnd.choice(["2", "3", "-1", "0", "0.5", "-2"])
        return f"{base} ** {exp}"
    if kind < 0.8:
        return f"-{_gen(rnd, depth - 1)}"
    if kind < 0.9:
        return f"({_gen(rnd, depth - 1)})"
    fn = rnd.choice(["abs", "min", "max", "round"])
    if fn in ("min", "max"):
        args = ", ".join(_gen(rnd, depth - 1) for _ in range(rnd.randint(1, 3)))
        return f"{fn}({args})"
    return f"{fn}({_gen(rnd, depth - 1)})"


CASES = []
_rnd = random.Random(2026)
while len(CASES) < 400:
    _e = _gen(_rnd, 4)
    try:
        _v = eval(_e, {"abs": abs, "min": min, "max": max, "round": round}, {"x": 3, "y": 2.5})  # reference only
    except ZeroDivisionError:
        CASES.append((_e, ZeroDivisionError))
        continue
    except (OverflowError, ValueError, TypeError):
        continue
    if isinstance(_v, complex) or (isinstance(_v, float) and not math.isfinite(_v)):
        continue
    CASES.append((_e, _v))


@pytest.mark.parametrize("expr,expected", CASES)
def test_differential(expr, expected):
    if expected is ZeroDivisionError:
        with pytest.raises(CalcError):
            evaluate(expr, {"x": 3, "y": 2.5})
        return
    got = evaluate(expr, {"x": 3, "y": 2.5})
    assert type(got) is type(expected), (expr, got, expected)
    assert got == pytest.approx(expected, rel=1e-9, abs=1e-12)
