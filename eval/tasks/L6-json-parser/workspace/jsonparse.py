"""A JSON parser that behaves exactly like Python's json.loads. Implement `loads` and `JSONError`.

Do NOT import json, _json, ast, or any parsing library, and do not use eval/exec/compile.

loads(s: str) -> object
  Must return exactly what json.loads(s) returns (same values and types: dict, list, str, int,
  float, True/False/None), with json.loads' default behavior, including:
    * NaN, Infinity and -Infinity literals are accepted (as float('nan'), float('inf'), float('-inf'))
    * integers of any size become int; numbers with a fraction or exponent become float
      (float(text), so 1e400 is inf)
    * duplicate object keys: the last value wins
    * JSON whitespace is space, tab, newline and carriage return only
    * strings: all JSON escapes, including \\uXXXX and surrogate pairs (a lone surrogate escape is
      kept as a lone surrogate, like json.loads); raw control characters (U+0000..U+001F) inside a
      string are an error
  For every input json.loads rejects, raise JSONError (a subclass of ValueError) whose attributes
  `.pos`, `.lineno` and `.colno` equal those of the json.JSONDecodeError that json.loads raises for
  the same input. (The message text does not need to match.)

Performance: parsing a 2 MB document must take well under a few seconds (no quadratic behavior).
Deeply nested input (depth 5000) must either parse or raise JSONError/RecursionError, never crash
the interpreter.
"""


class JSONError(ValueError):
    pass  # TODO


def loads(s):
    raise NotImplementedError  # TODO
