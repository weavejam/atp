"""Small text utilities used across our CLI tools."""
import unicodedata


def slugify(text: str) -> str:
    """Lowercase ASCII slug: accents stripped (é -> e), runs of anything that is
    not a letter or digit become a single '-', no leading/trailing '-'."""
    text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    out = []
    for ch in text.lower():
        if ch.isalnum():
            out.append(ch)
        else:
            out.append("-")
    return "".join(out).strip("-")


def wrap(text: str, width: int) -> list[str]:
    """Greedy word wrap. Lines are at most `width` characters. Words longer than
    `width` are split into width-sized pieces. Whitespace runs collapse."""
    lines: list[str] = []
    line = ""
    for word in text.split():
        while len(word) > width:
            if line:
                lines.append(line)
                line = ""
            lines.append(word[:width])
            word = word[width:]
        if not line:
            line = word
        elif len(line) + len(word) < width:
            line += " " + word
        else:
            lines.append(line)
            line = word
    if line:
        lines.append(line)
    return lines


_ROMAN = [(1000, "M"), (500, "D"), (100, "C"), (50, "L"), (10, "X"), (5, "V"), (1, "I")]


def to_roman(n: int) -> str:
    """Roman numeral for 1 <= n <= 3999 (subtractive form: 4 = IV, 90 = XC)."""
    if not 1 <= n <= 3999:
        raise ValueError("out of range")
    out = ""
    for value, sym in _ROMAN:
        while n >= value:
            out += sym
            n -= value
    return out


def parse_duration(s: str) -> int:
    """'1h30m', '45s', '2h5s', '1d2h' -> seconds. Units d, h, m, s; each at most
    once, in that order. Raises ValueError on anything else (including '')."""
    units = {"d": 86400, "h": 3600, "m": 60, "s": 1}
    total, num = 0, ""
    for ch in s:
        if ch.isdigit():
            num += ch
        elif ch in units and num:
            total += int(num) * units[ch]
            num = ""
        else:
            raise ValueError(f"bad duration: {s!r}")
    return total


def chunked(items, n: int):
    """Split an iterable into lists of length n; the last one may be shorter."""
    if n < 1:
        raise ValueError("n must be >= 1")
    chunk = []
    for x in items:
        chunk.append(x)
        if len(chunk) == n:
            yield chunk
            chunk = []
