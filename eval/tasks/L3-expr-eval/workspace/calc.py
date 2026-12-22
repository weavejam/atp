"""Safe arithmetic expression evaluator. Implement `evaluate` and `CalcError`.

evaluate(expr: str, variables: dict[str, int | float] | None = None) -> int | float

Results must equal what Python itself computes for the same expression, including the result type
(int vs float): e.g. 7 // 2 -> 3, 7 / 2 -> 3.5, 2 ** -1 -> 0.5, -7 % 3 -> 2, 2 * 3.0 -> 6.0.
You must NOT use eval, exec, compile, the ast module or any other Python-code execution; write a
real tokenizer and parser.

Syntax
  * Numbers: 12, 3.5, .5, 5., 1e3, 2.5E-2 (no leading sign; signs are unary operators).
    A literal with a '.' or an exponent is a float, otherwise an int.
  * Names: [A-Za-z_][A-Za-z0-9_]*. Looked up in `variables`; `pi` and `e` (math.pi, math.e) are
    predefined but a variable with the same name overrides them.
  * Binary operators, by increasing precedence (same as Python):
        + -            left-associative
        * / // %       left-associative
        unary + -      (prefix)
        **             right-associative; binds tighter than a unary operator on its LEFT
                       (-2 ** 2 == -4) but its right operand may itself be unary (2 ** -1 == 0.5)
  * Parentheses.
  * Function calls: abs(x), sqrt(x) (math.sqrt, float result), round(x) / round(x, n) (as Python's
    round), min(a, b, ...) and max(a, b, ...) (one or more args).
  * Whitespace (spaces, tabs) may appear between any tokens.

Errors: raise CalcError(message, position) where `position` is a 0-based index into `expr`, exposed
as the attribute `.position`. CalcError must subclass Exception. Positions:
  * unknown character               -> index of that character
  * unknown name or unknown function-> index of the name's first character
  * wrong number of arguments,
    or a math domain error (sqrt(-1))-> index of the function name's first character
  * division / floor division / modulo by zero, and 0 (or 0.0) raised to a negative power
    -> index of the operator's first character
  * unexpected token                -> index of that token's first character
  * unexpected end of input (including '' and '(1+2') -> len(expr)
  * a variable used as a function (x(1)) -> index of the name
"""


class CalcError(Exception):
    pass  # TODO


def evaluate(expr, variables=None):
    raise NotImplementedError  # TODO
