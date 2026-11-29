# Sigil Assignments

Current lexer sigils and their uses in the language.

Sigils are defined in the `bcts` crate (`lexer.rs`).

## Single-Character Sigils

### Punctuation
- `.` - Dot
  - Member access in import statements: `import u32.negate`
  - Field and tuple element access: `p.x`, `t.0`
  - Part of comparison operators: `.<`, `.>`
  - Decimal point in float literals: `3.14`

- `,` - Comma
  - Separating items in lists, tuples, function parameters, etc.
  - Tensor axis separators: `,` between rows, `,,` between slabs, and so on

- `;` - Semicolon
  - A line break written on the line: it separates statements and table rows
    as a newline does, and is an error anywhere else

### Adapt
- `@` - At
  - Postfix adapt operator: clone, widen, or coerce

- `$` - Dollar
  - Reserved, unassigned. Lexed, not read by the parser

- `~` - Tilde
  - Reserved, unassigned. Lexed, not read by the parser

### Hash
- `#` - Hash
  - Part of `#{` set open sigil

### Percent
- `%` - Percent
  - Reserved alone, not yet used in parser. Part of the wrapping operators,
    `+%` and its siblings. The `%{` map open is the longer match, so a `%`
    written against a `{` is still that.

### Type Constructors / Modifiers
- `?` - Question
  - Prefix: Option type constructor: `let x: ?u32`
  - Postfix: Try operator for Option (early return on None)

- `!` - Exclamation
  - Prefix: Result type constructor: `let x: !u32`
  - Postfix: Try operator for Result (early return on Error)

### Arithmetic Operators
- `+` - Plus
  - Total addition

- `-` - Minus
  - Total subtraction
  - Unary negation

- `*` - Star
  - Total multiplication

- `/` - SlashForward
  - Float division (`f32`, `f64` only; integers use `/!` or `/?`)
  - Path separator in require statements: `require module sys/std/u32`
  - Type hint / expression separator: `: u32 / @42`

### Structural
- `:` - Colon: annotates; what follows is the type of what it annotates
  - Type hint separator: `let x: u32`
  - Function parameter types: `fun foo(x: u32)`
  - Function return types: `fun foo(): u32`
  - Struct field type separator: `struct { x: u32 }`
  - Type hint before an expression: `: u32 / 1`

- `=` - Equals: defines; what follows is what a name stands for
  - Assignment in let statements: `let x = value`
  - Struct field assignment: `{ x = 1 }`
  - Type alias definition: `type Point = { x: f32 }`

  A type alias takes `=` and not `:`, since `Point` is the type rather than a
  value of it. Where the left side is not a name, as a map key is not,
  neither sigil is used.

- `|` - Pipe
  - Binding delimiter in if statements: `if condition |x|`
  - Tensor shape header separator: `[| 1 3 | 1 2 3 |]`
  - Part of the saturating operators, `+|` and its siblings

### Braces (Balanced Pairs)
- `(` `)` - ParenOpen, ParenClose
  - Function parameters: `fun foo(a: u32, b: u32)`
  - Function calls: `foo(1, 2)`
  - Tuples: `(1, 2, 3)`
  - Tuple type hints: `(u32, u32)`
  - Expression grouping

- `{` `}` - BraceOpen, BraceClose
  - Structs: `{ x = 1, y = 2 }`
  - Enum type hints: `enum { atom A, term B u32 }`
  - Anonymous struct type hints: `{ x: u32 }`
  - Closes `%{` and `#{` sigils

- `[` `]` - BracketOpen, BracketClose
  - Lists: `[1, 2, 3]`
  - List types: `[u32]`

- `<` `>` - AngleOpen, AngleClose
  - Type parameters on a function: `fun pick_first<T>(a: T, b: T): T`
  - Part of comparison operators: `.<`, `.>`

### Earmuff Braces (Pipe-Delimited)

- `[|` `|]` - BracketPipeOpen, BracketPipeClose
  - Tensor types: `[|u32, 2|]`
  - Tensor literals: `[| 1 2 3, 4 5 6 |]`
- `{|` `|}` - BracePipeOpen, BracePipeClose
  - Table types and literals: `{| x: u32, y: u32 |}`
- `(|` `|)` - ParenPipeOpen, ParenPipeClose
  - Reserved. Lexed and balanced by the bracer, not read by the parser
- `<|` `|>` - AnglePipeOpen, AnglePipeClose
  - Reserved. Lexed and balanced by the bracer, not read by the parser

### Asymmetric Braces (close with `}`)

- `%{` - PercentBraceOpen (closes with `}`)
  - Map types: `%{K -> V}`
  - Map literals: `%{ 1 -> 10, 2 -> 20 }`
- `#{` - HashBraceOpen (closes with `}`)
  - Set types: `#{T}`
  - Set literals: `#{ 1, 2, 3 }`

## Two-Character Sigils

### Arithmetic Variants - Optional (?)
Early-return `none` on overflow or division by zero.

- `+?` - PlusQuestion: Optional addition
- `-?` - MinusQuestion: Optional subtraction / unary optional negation
- `*?` - StarQuestion: Optional multiplication
- `/?` - SlashQuestion: Optional division

### Arithmetic Variants - Checked (!)
Early-return an error on overflow or division by zero.

- `+!` - PlusExclamation: Checked addition
- `-!` - MinusExclamation: Checked subtraction / unary checked negation
- `*!` - StarExclamation: Checked multiplication
- `/!` - SlashExclamation: Checked division

### Arithmetic Variants - Wrapping (%)
Wrap around on overflow. Lexed, not yet read by the parser. There is no `/%`:
a zero divisor has no wrapped answer.

- `+%` - PlusPercent: Wrapping addition
- `-%` - MinusPercent: Wrapping subtraction / unary wrapping negation
- `*%` - StarPercent: Wrapping multiplication

### Arithmetic Variants - Saturating (|)
Stop at the end of the range on overflow. Lexed, not yet read by the parser.
There is no `/|`, for the same reason as `/%`.

- `+|` - PlusBar: Saturating addition
- `-|` - MinusBar: Saturating subtraction / unary saturating negation
- `*|` - StarBar: Saturating multiplication

### Assignment Operators
Compound assignment in `set`, as bare arithmetic: `set total += amount`.

- `+=` - PlusEquals
- `-=` - MinusEquals
- `*=` - StarEquals
- `/=` - SlashEquals

### Range
- `..` - DotDot: Reserved, not yet used in parser. A float's point is a
  single `.`, so `1.5` is unaffected.

### Comparison Operators
- `.<` - DotLess: Less than
- `.>` - DotGreater: Greater than
- `<=` - LessEquals: Less than or equal
- `>=` - GreaterEquals: Greater than or equal
- `==` - EqualsEquals: Equality
- `!=` - ExclamationEquals: Not equal

### Other
- `:-` - ColonDash: Reserved, not yet used in parser
- `->` - Arrow: Key-value separator in map types and literals, the same in
  both: `%{string -> u32}`, `%{"a" -> 1}`. A map is a finite function, and a
  key is a value rather than a name, so neither `:` nor `=` belongs there.

## Three-Character Sigils

### Assignment Variants - Optional (?)
Compound assignment in `set`, as optional arithmetic.

- `+?=` - PlusQuestionEquals
- `-?=` - MinusQuestionEquals
- `*?=` - StarQuestionEquals
- `/?=` - SlashQuestionEquals

### Assignment Variants - Checked (!)
Compound assignment in `set`, as checked arithmetic.
The lexer takes the longest sigil, so `+!=` is one sigil rather than `+` and
`!=`; `a != b` is unaffected.

- `+!=` - PlusExclamationEquals
- `-!=` - MinusExclamationEquals
- `*!=` - StarExclamationEquals
- `/!=` - SlashExclamationEquals

### Assignment Variants - Wrapping (%)
Compound assignment in `set`, as wrapping arithmetic. Lexed, not yet read by
the parser.

- `+%=` - PlusPercentEquals
- `-%=` - MinusPercentEquals
- `*%=` - StarPercentEquals

### Assignment Variants - Saturating (|)
Compound assignment in `set`, as saturating arithmetic. Lexed, not yet read by
the parser.

- `+|=` - PlusBarEquals
- `-|=` - MinusBarEquals
- `*|=` - StarBarEquals

## Available Characters

Characters not currently assigned as sigil start characters:

```datalove
& \ ^ `
```

Note: `_` is considered a word character (identifier start).

## Spacing

What a sigil operator attaches to is decided by how it was written: one
against both its neighbours or against neither goes between them, one against
only what follows it is a prefix operator, and one against only what precedes
it is a postfix operator. See
[Section 2.4 of the spec](botspec.md#24-spacing).
