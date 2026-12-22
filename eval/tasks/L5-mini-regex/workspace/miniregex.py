"""A small regular-expression engine. Implement everything marked TODO.

Do NOT import `re`, `sre_compile`, `sre_parse`, `_sre` or any other regex library.

API (a subset of Python's `re`, with identical results for supported patterns):

compile(pattern: str) -> Pattern
Pattern.match(s)      -> Match | None   anchored at position 0
Pattern.search(s)     -> Match | None   first match scanning left to right
Pattern.fullmatch(s)  -> Match | None   must consume the whole string
Pattern.findall(s)    -> list           like re.findall: whole matches if the pattern has no capturing
                                        groups, the group's string if it has one, tuples if several;
                                        empty matches included, scanning continues past them like re
Pattern.groups        -> int            number of capturing groups
Match.group(n=0) -> str | None, Match.groups() -> tuple (None for groups that did not participate),
Match.span(n=0) -> (start, end) ((-1, -1) for a group that did not participate), Match.start(), Match.end()

Supported syntax (semantics exactly as Python `re`, default flags):
  literal characters; '.' (any char except '\\n')
  character classes [abc] [a-z0-9_] [^...], including escapes inside classes (\\d \\w \\s \\] \\- \\\\)
  and a literal '-' at the start or end of a class; as in `re`, a ']' right after '[' or '[^' is a
  literal member (so '[]' is an unterminated class)
  escapes \\d \\D \\w \\W \\s \\S and escaped metacharacters (\\. \\* \\+ \\? \\( \\) \\[ \\] \\{ \\} \\| \\^ \\$ \\\\)
  (\\d, \\w and \\s must behave like `re` on ASCII input; tests only use ASCII strings)
  quantifiers * + ? {m} {m,} {m,n} {,n} and their lazy forms *? +? ?? {m,n}?
  alternation |, capturing groups ( ), non-capturing groups (?: )
  anchors ^ (start of string) and $ (end of string or before a final '\\n')
  backreferences are NOT required.

Invalid patterns (unbalanced parentheses, nothing to repeat, unterminated class, bad {m,n} with
m > n) must raise ValueError.
"""


def compile(pattern):  # noqa: A001
    raise NotImplementedError  # TODO
