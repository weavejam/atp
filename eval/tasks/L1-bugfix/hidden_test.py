import pytest
from textutils import chunked, parse_duration, slugify, to_roman, wrap


@pytest.mark.parametrize("text,expected", [
    ("Hello World", "hello-world"),
    ("  Hello,   World!!  ", "hello-world"),
    ("Crème brûlée", "creme-brulee"),
    ("a--b__c", "a-b-c"),
    ("---", ""),
    ("ABC123 def", "abc123-def"),
    ("über_cool", "uber-cool"),
])
def test_slugify(text, expected):
    assert slugify(text) == expected


@pytest.mark.parametrize("text,width,expected", [
    ("the quick brown fox", 9, ["the quick", "brown fox"]),
    ("the quick brown fox", 10, ["the quick", "brown fox"]),
    ("aaaa bbbb", 4, ["aaaa", "bbbb"]),
    ("a b c d", 3, ["a b", "c d"]),
    ("abcdefghij", 4, ["abcd", "efgh", "ij"]),
    ("x abcdefghij y", 4, ["x", "abcd", "efgh", "ij y"]),
    ("  many    spaces   here ", 20, ["many spaces here"]),
    ("", 5, []),
])
def test_wrap(text, width, expected):
    assert wrap(text, width) == expected


def test_wrap_never_exceeds_width():
    import random
    rnd = random.Random(7)
    for _ in range(200):
        words = ["".join(rnd.choice("abc") for _ in range(rnd.randint(1, 12))) for _ in range(rnd.randint(0, 15))]
        width = rnd.randint(1, 15)
        lines = wrap(" ".join(words), width)
        assert all(1 <= len(l) <= width for l in lines)
        assert "".join("".join(lines).split()) == "".join(words)


@pytest.mark.parametrize("n,expected", [
    (1, "I"), (3, "III"), (4, "IV"), (9, "IX"), (14, "XIV"), (40, "XL"), (44, "XLIV"),
    (90, "XC"), (400, "CD"), (900, "CM"), (1994, "MCMXCIV"), (2024, "MMXXIV"), (3999, "MMMCMXCIX"),
])
def test_to_roman(n, expected):
    assert to_roman(n) == expected


@pytest.mark.parametrize("n", [0, 4000, -1])
def test_to_roman_range(n):
    with pytest.raises(ValueError):
        to_roman(n)


@pytest.mark.parametrize("s,expected", [
    ("45s", 45), ("1h30m", 5400), ("2h5s", 7205), ("1d2h", 93600), ("1d2h3m4s", 93784), ("0s", 0), ("90m", 5400),
])
def test_parse_duration(s, expected):
    assert parse_duration(s) == expected


@pytest.mark.parametrize("s", ["", "5", "h", "1x", "1m1h", "1h1h", "1.5h", " 1h", "1h "])
def test_parse_duration_invalid(s):
    with pytest.raises(ValueError):
        parse_duration(s)


def test_chunked():
    assert list(chunked(range(7), 3)) == [[0, 1, 2], [3, 4, 5], [6]]
    assert list(chunked(range(6), 3)) == [[0, 1, 2], [3, 4, 5]]
    assert list(chunked([], 2)) == []
    assert list(chunked("ab", 5)) == [["a", "b"]]
    with pytest.raises(ValueError):
        list(chunked([1], 0))
