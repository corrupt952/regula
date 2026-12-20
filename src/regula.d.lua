---@meta

---@alias regula.Severity
---| "info"
---| "warning"
---| "error"

---@alias regula.Autocorrect
---| "none"
---| "safe"
---| "unsafe"

---@alias regula.Group
---| "naming"
---| "files"
---| "style"
---| "idioms"
---| "lint"
---| "safety"
---| "concurrency"
---| "testing"
---| "architecture"
---| "metrics"
---| "suppression"

---@alias regula.TypeKind
---| "class"
---| "struct"
---| "enum"
---| "protocol"
---| "actor"

---@alias regula.TokenKind
---| "ident"
---| "raw_ident"
---| "number"
---| "string"
---| "line_comment"
---| "doc_line_comment"
---| "block_comment"
---| "doc_block_comment"
---| "attribute"
---| "pound"
---| "punct"
---| "operator"
---| "regex"

---@class regula.Token
---@field index integer 1-based position in `file.tokens`, or for a token of an interpolation in that interpolation's `tokens`
---@field kind regula.TokenKind
---@field text string
---@field start integer byte offset of the first byte, from 0
---@field finish integer byte offset after the last byte
---@field first_on_line boolean
---@field comment boolean
---@field line integer 1-based line, read on demand
---@field column integer 1-based column in characters, read on demand

---@class regula.Param
---@field label string? the argument label as written before the name, "_" included; nil when one name is written, which a function, init, macro or enum case also uses as its label and a subscript does not
---@field name string? the parameter name used inside the body; nil, with label, for an enum case's unnamed associated value
---@field type_annotation string? the type after the colon, with its attributes and `inout`, without a variadic `...`
---@field default_start integer? byte offset of the default value after `=`
---@field default_finish integer? byte offset after the default value
---@field start integer
---@field finish integer
---@field variadic boolean the type is followed by `...`
---@field inout boolean the type is marked `inout`
---@field element integer? for an enum case, the position of the case element the associated value belongs to, as in the declaration's `names`; nil for every other declaration

---@class regula.Decl
---@field index integer 1-based position in `file.decls`
---@field kind string the declaration keyword, such as "func" or "struct"
---@field context string
---@field name string?
---@field names string[]
---@field modifiers string[]
---@field attributes string[] attribute names
---@field start integer
---@field finish integer
---@field line integer
---@field column integer
---@field keyword_start integer
---@field keyword_finish integer
---@field name_start integer?
---@field name_finish integer?
---@field body_start integer?
---@field body_finish integer?
---@field value_start integer?
---@field value_finish integer?
---@field parent integer? index into `file.decls`
---@field children integer[] indexes into `file.decls`
---@field inherits string?
---@field type_annotation string?
---@field computed boolean
---@field static boolean
---@field private boolean
---@field params regula.Param[]? the parameters of a func, init, subscript or macro, or the associated values of every element of an enum case, in source order, built on first read; nil for every other declaration

---@class regula.Range
---@field start integer
---@field finish integer

---@class regula.Edit
---@field start integer
---@field finish integer? defaults to `start`
---@field text string? defaults to the empty string

---@class regula.Report
---@field start integer?
---@field finish integer? defaults to `start`
---@field node regula.Range? a declaration or token whose `start` and `finish` fill in the range
---@field message string
---@field fix regula.Edit|regula.Edit[]?

---@class regula.File
---@field path string path relative to the root
---@field has_errors boolean
---@field text string
---@field tokens regula.Token[]
---@field decls regula.Decl[]
---@field roots integer[] indexes of the top-level declarations in `decls`
local File = {}

---@param report regula.Report
function File:report(report) end

---@return regula.Token[] the comment tokens in source order. Until a norm reads `file.tokens` on the file it builds only these, with `line` and `column` already set; after that they are the tables in `file.tokens`
function File:comments() end

---@return regula.Token[]
function File:code_tokens() end

---@param start integer
---@param finish integer
---@return regula.Token[]
function File:tokens_between(start, finish) end

---@param start integer
---@param finish integer
---@return regula.Token[]
function File:code_tokens_between(start, finish) end

---@param offset integer byte offset from 0, such as the position `file.text:find` returns minus one
---@return regula.Token? the token of `file.tokens` whose bytes hold `offset`, comments included, or nil in the space between tokens and outside the text; a string literal is one token, so an offset inside `\( … )` returns the whole string, and `file:interpolations()` reads what is inside. Until a norm reads `file.tokens` on the file it builds only this one token, with `line` and `column` already set; after that it is the table in `file.tokens`
function File:token_at(offset) end

---@param path string a dotted path such as "Timer.scheduledTimer"
---@param needs_call boolean? only uses followed by "("
---@return regula.Range[]
function File:dotted_uses(path, needs_call) end

---@param decl regula.Decl
---@return regula.Decl[]
function File:children(decl) end

---@param decl regula.Decl
---@return regula.Decl?
function File:parent(decl) end

---@param decl regula.Decl
---@param name string
---@return boolean
function File:has_attribute(decl, name) end

---@param decl regula.Decl
---@param name string
---@return boolean
function File:has_modifier(decl, name) end

---@param name string a type name as written in a type annotation: `Store`, `Store?`, `Store!`, `Box<Int>`, `Outer.Inner` or `Module.Type`; generic arguments and the Optional marks are dropped, and anything else (`any P`, `some P`, `[T]`, a function type, a tuple, `P & Q`, `inout T`, a metatype such as `T.Type`) answers nil
---@return regula.TypeKind? the kind of the type that name declares in the run's Swift files and the SDK (Swift interfaces and Objective-C headers), following typealiases of the run; nil when nothing declares it or when the declarations of that name disagree. A generic parameter or a type declared inside a function body is looked up by its name like any other. The first call stops the check of that file; regula runs the check again for that file once every file's declarations are read, and only that second run's reports count
function File:type_kind(name) end

---@param offset integer a byte offset from 0
---@return integer the offset from 0 where the line holding `offset` starts; `\n`, `\r\n` and a lone `\r` each end a line
function File:line_start(offset) end

---@param offset integer a byte offset from 0
---@return integer the offset from 0 just past the line break that ends the line holding `offset`, or the length of the text on the last line
function File:line_end(offset) end

---@class regula.IfCondition
---@field kind string "os", "arch", "targetEnvironment", "hasFeature", "hasAttribute", "_runtime", "_endian", "_pointerBitWidth", "canImport", "swift", "compiler", "flag", "literal", "not", "and", "or", "paren", "missing" or "invalid"
---@field argument string? the argument of a platform or feature check, such as "macOS"
---@field module string? the module of canImport
---@field version_label string? "_version" or "_underlyingVersion" when canImport names a version
---@field version string? the version of canImport, swift or compiler
---@field comparison string? ">=" or "<" for swift and compiler
---@field name string? the name of a flag such as "DEBUG"
---@field value boolean? the value of a literal
---@field operand regula.IfCondition? what not negates
---@field left regula.IfCondition? the left side of and or or
---@field right regula.IfCondition? the right side of and or or
---@field inner regula.IfCondition? what parentheses hold
---@field text string? the text of a condition regula cannot read

---@class regula.IfClause
---@field kind string "if", "elseif" or "else"
---@field start integer byte offset of the clause's directive
---@field finish integer byte offset after the clause's last element
---@field block_start integer byte offset of the `#if` that opens the block, shared by its clauses
---@field condition regula.IfCondition? absent for "else"

---@return regula.IfClause[] every `#if`, `#elseif` and `#else` clause in source order
function File:if_clauses() end

---@class regula.Interpolation
---@field start integer byte offset of the backslash of `\(` or `\#(`
---@field finish integer byte offset after the closing parenthesis
---@field parent integer? index into `file:interpolations()` of the interpolation whose string literal holds this one
---@field tokens regula.Token[] the tokens between the parentheses, comments included; a string literal among them is one token, and its own interpolations are entries of their own

---@return regula.Interpolation[] every string interpolation the parser read, nested ones included, in source order, built on first call
function File:interpolations() end

---@class regula.Arg
---@field label string? the argument label as written, "_" included; nil when unlabeled
---@field label_start integer? byte offset of the label
---@field label_finish integer? byte offset after the label
---@field expr regula.Expr? the argument expression; nil only on malformed syntax or pattern arguments
---@field trailing boolean true for a trailing closure (unlabeled or labeled), false inside parentheses or brackets
---@field start integer byte offset of the argument, at the label when present
---@field finish integer byte offset after the argument

---@class regula.DictEntry
---@field key regula.Expr
---@field value regula.Expr
---@field start integer
---@field finish integer

---@class regula.Expr
---@field index integer 1-based position in `file:exprs()`
---@field parent integer? 1-based index into `file:exprs()` of the enclosing expression; nil for a top-level expression of a statement, declaration or closure body
---@field kind string "call", "member", "try", "binary", "ternary", "cast", "arrow", "sequence", "operator", "ref", "paren", "tuple", "closure", "subscript", "await", "unsafe", "consume", "copy", "borrow", "each", "repeat", "inout", "prefix", "postfix", "optional_chain", "force_unwrap", "generic", "array", "dictionary", "literal", "super", "discard", "keypath", "macro", "selector", "type", "if", "switch" or "postfix_if_config"
---@field start integer byte offset of the first byte, from 0
---@field finish integer byte offset after the last byte
---@field callee regula.Expr? the called expression of "call"
---@field args regula.Arg[]? the arguments of "call", "subscript" or "macro", including trailing closures in source order
---@field base regula.Expr? the receiver of "member" (nil for an implicit member such as `.foo`) or "subscript"
---@field member string? the member name of "member", as written
---@field member_start integer? byte offset of the member name of "member"
---@field member_finish integer? byte offset after the member name of "member"
---@field modifier string? for "try": "try", "try?" or "try!"
---@field expr regula.Expr? the inner expression of "try", "await", "unsafe", "consume", "copy", "borrow", "each", "repeat", "inout", "prefix", "postfix", "optional_chain", "force_unwrap", "generic", "paren", "cast" or "postfix_if_config"
---@field operator string? the operator text of "binary", "cast" ("as", "as?", "as!" or "is"), "arrow", "prefix", "postfix" or "operator"
---@field operator_start integer? byte offset of the operator
---@field operator_finish integer? byte offset after the operator
---@field left regula.Expr? the left operand of "binary" or "arrow"
---@field right regula.Expr? the right operand of "binary" or "arrow"
---@field condition regula.Expr? the condition of "ternary"
---@field then_expr regula.Expr? the true branch of "ternary"
---@field else_expr regula.Expr? the false branch of "ternary"
---@field type_annotation string? the written type of "cast" or "type"
---@field name string? the identifier of "ref" or macro name of "macro"
---@field literal_kind string? for "literal": "integer", "float", "string", "regex", "nil", "boolean", "magic" or "object"
---@field elements (regula.Expr|regula.Arg)[]? the elements of "array" or "sequence" (`regula.Expr[]`), or of "tuple" (`regula.Arg[]`)
---@field entries regula.DictEntry[]? the key-value entries of "dictionary"

---@param kind string? filter to expressions of this kind (such as "call", "member", "try" or "binary"); nil returns every expression
---@return regula.Expr[] expressions in source pre-order, built lazily on first call. Sequence expressions with Swift's standard operators are folded according to Swift's precedence and associativity (with leading `try`, `await` and `unsafe` extended across the sequence, and across the right-hand side of assignments and the false branch of ternaries); a single custom operator folds to "binary", while mixed custom/unknown operators or non-associative conflicts stay as "sequence"
function File:exprs(kind) end

---@class regula.Examples
---@field valid string[]? sources that report nothing
---@field invalid string[]? sources that report, optionally with `^^^ message` lines under the code
---@field fixed string[][]? pairs of { before, after }
---@field path string? the path the examples are checked as

---@alias regula.OptionType
---| "integer" a whole number, 0 or more
---| "boolean" true or false
---| "string" a string
---| "strings" a list of strings

---@class regula.Norm
---@field id string lower-case letters, digits and hyphens
---@field description string?
---@field known_problems string[]? what the norm is known to miss or report wrongly, shown with its description
---@field severity regula.Severity? defaults to "warning"
---@field autocorrect regula.Autocorrect? defaults to "none"
---@field url string? the address of this norm's documentation, shown beside its findings
---@field references string[]? addresses of the sources the norm rests on, such as a style guide or a library's documentation, shown with its description
---@field group regula.Group? the group whose [groups.NAME] settings apply to this norm; none by default
---@field include string[]? glob patterns the norm applies to by default
---@field options (string[]|table<string, regula.OptionType>)? the option names the norm accepts, as { "word" } for untyped names or { word = "string" } to check the value in regula.toml; both forms can be mixed
---@field setup (fun(options: table<string, any>): any)? called once per run, thread and settings of the norm (a path override that changes the options has its own), with the norm's options, before the first file; what it returns is passed to check as the third argument, so a norm builds from its options and project resources (`regula.read_json`, `regula.read_plist`) there instead of in every check. Nothing here may depend on a Swift file
---@field check fun(file: regula.File, options: table<string, any>, state: any)
---@field examples regula.Examples?

---@class regula
regula = {}

---@param norm regula.Norm
function regula.norm(norm) end

---@param pattern string
---@param text string
---@return boolean
function regula.match(pattern, text) end

---@param pattern string
---@param text string
---@return table<integer, string>? captures, with the whole match at index 0
function regula.find(pattern, text) end

---Reads and parses a JSON file (such as `Localizable.xcstrings`) relative to the project root (`root` in `regula.toml`).
---Callable from both `setup` and `check`. The parsed file is cached once per run across threads, `setup` and `check`,
---and each call returns an independent Lua value so mutating a returned table never affects other calls.
---JSON objects map to Lua tables, arrays to 1-based tables, numbers to integers or floats, booleans to booleans, strings to strings, and `null` to `nil`.
---Returns `nil` when the file does not exist.
---Raises an error for empty, absolute, `..`, or symlink-escaping paths, directories, files exceeding 16 MiB, or invalid UTF-8 / JSON.
---@param path string path relative to the project root
---@return any?
function regula.read_json(path) end

---Reads and parses an Apple Property List file (XML 1.0 or OpenStep ASCII, such as `Info.plist`) relative to the project root (`root` in `regula.toml`).
---Callable from both `setup` and `check`. The parsed file is cached once per run across threads, `setup` and `check`,
---and each call returns an independent Lua value so mutating a returned table never affects other calls.
---`<dict>` maps to a Lua table, `<array>` to a 1-based table, `<string>` to a string, `<integer>` to an integer, `<real>` to a float,
---`<true/>`/`<false/>` to a boolean, `<date>` to an ISO 8601 string, and `<data>` to a raw byte string.
---Returns `nil` when the file does not exist.
---Raises an error for empty, absolute, `..`, or symlink-escaping paths, directories, files exceeding 16 MiB, binary plists (`bplist`), or malformed plists.
---@param path string path relative to the project root
---@return any?
function regula.read_plist(path) end
