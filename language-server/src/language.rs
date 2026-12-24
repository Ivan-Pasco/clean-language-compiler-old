/*
 * Clean Language Server - Language Facts
 *
 * What completion and hover say about the language itself.
 *
 * Built-in functions and namespaces are read from the compiler's own symbol
 * table, so they cannot drift from what compiles. The compiler has no public
 * table for value methods and type names, so those are listed here; the tests
 * at the end of this file compile every entry with the compiler.
 */

use clean_language_compiler::hir::HirType;
use clean_language_compiler::migrate::rules::removed_builtin;
use clean_language_compiler::resolver::{
    is_builtin_constant, GlobalSymbolTable, Symbol, SymbolKind,
};
use clean_language_compiler::typechecker::method_table::methods_of;
use std::sync::OnceLock;

/// A built-in function, or a built-in value such as `math.pi`.
pub struct BuiltinFunction {
    /// The name inside its namespace (`sqrt`), or the whole name of a global
    /// function (`print`).
    pub name: String,
    /// The name as written in a program (`math.sqrt`, `print`).
    pub qualified: String,
    pub parameters: Vec<String>,
    pub return_type: String,
    /// Read without parentheses (`math.pi`).
    pub is_value: bool,
}

impl BuiltinFunction {
    /// The declaration as Clean writes one: return type first.
    pub fn signature(&self) -> String {
        if self.is_value {
            format!("{} {}", self.return_type, self.qualified)
        } else {
            format!(
                "{} {}({})",
                self.return_type,
                self.qualified,
                self.parameters.join(", ")
            )
        }
    }

    /// The text to insert after the namespace's dot (or for a global
    /// function), with one snippet placeholder per parameter.
    pub fn snippet(&self) -> String {
        if self.is_value {
            return self.name.clone();
        }
        let arguments: Vec<String> = self
            .parameters
            .iter()
            .enumerate()
            .map(|(index, parameter)| format!("${{{}:{}}}", index + 1, parameter))
            .collect();
        format!("{}({})", self.name, arguments.join(", "))
    }
}

/// A built-in namespace (`math`) with the functions the language still has.
pub struct BuiltinNamespace {
    pub name: String,
    pub functions: Vec<BuiltinFunction>,
}

impl BuiltinNamespace {
    pub fn function(&self, name: &str) -> Option<&BuiltinFunction> {
        self.functions.iter().find(|function| function.name == name)
    }
}

/// The built-ins of the compiler's symbol table, sorted by name.
pub struct Builtins {
    /// Functions called by their plain name (`print`).
    pub functions: Vec<BuiltinFunction>,
    /// Namespaces that have at least one function.
    pub namespaces: Vec<BuiltinNamespace>,
}

impl Builtins {
    pub fn function(&self, name: &str) -> Option<&BuiltinFunction> {
        self.functions.iter().find(|function| function.name == name)
    }

    pub fn namespace(&self, name: &str) -> Option<&BuiltinNamespace> {
        self.namespaces
            .iter()
            .find(|namespace| namespace.name == name)
    }
}

/// The built-in functions and namespaces, read once from the compiler.
///
/// Names starting with `_` are bridge imports a program never calls, and
/// `removed_builtin` names are kept by the compiler only so `cln migrate` can
/// read old programs: both are left out, as in the MCP `list_builtins` tool.
pub fn builtins() -> &'static Builtins {
    static BUILTINS: OnceLock<Builtins> = OnceLock::new();
    BUILTINS.get_or_init(|| {
        let table = GlobalSymbolTable::new();
        let symbols = table.all_symbols();
        let is_offered = |name: &str| !name.starts_with('_') && !removed_builtin(name);

        let mut functions = Vec::new();
        let mut namespaces: Vec<BuiltinNamespace> = Vec::new();
        for (id, symbol) in symbols {
            if !table.is_builtin(*id) {
                continue;
            }
            match &symbol.kind {
                SymbolKind::Function { .. }
                    if !symbol.name.contains('.') && is_offered(&symbol.name) =>
                {
                    functions.extend(builtin_function(symbol, ""));
                }
                SymbolKind::Namespace { functions: members } => {
                    // A member the table names without the namespace
                    // (`input_text`) is not a name a program writes.
                    let prefix = format!("{}.", symbol.name);
                    let mut members: Vec<BuiltinFunction> = members
                        .iter()
                        .filter_map(|member| symbols.get(member))
                        .filter(|member| is_offered(&member.name))
                        .filter_map(|member| builtin_function(member, &prefix))
                        .collect();
                    members.dedup_by(|a, b| a.name == b.name);
                    namespaces.push(BuiltinNamespace {
                        name: symbol.name.clone(),
                        functions: members,
                    });
                }
                _ => {}
            }
        }
        // A namespace whose functions were all removed has nothing to offer.
        namespaces.retain(|namespace| !namespace.functions.is_empty());
        for namespace in &mut namespaces {
            namespace.functions.sort_by(|a, b| a.name.cmp(&b.name));
        }
        functions.sort_by(|a, b| a.name.cmp(&b.name));
        namespaces.sort_by(|a, b| a.name.cmp(&b.name));
        Builtins {
            functions,
            namespaces,
        }
    })
}

/// A function or method symbol as a built-in; `prefix` is its namespace with
/// the dot (`math.`), empty for a global function.
fn builtin_function(symbol: &Symbol, prefix: &str) -> Option<BuiltinFunction> {
    let (parameters, return_type) = match &symbol.kind {
        SymbolKind::Function {
            parameters,
            return_type,
        } => (
            parameters,
            return_type
                .as_ref()
                .map(type_name)
                .unwrap_or_else(|| "void".to_string()),
        ),
        SymbolKind::Method {
            parameters,
            return_type,
            ..
        } => (parameters, type_name(return_type)),
        _ => return None,
    };
    let name = symbol.name.strip_prefix(prefix)?.to_string();
    Some(BuiltinFunction {
        name,
        qualified: symbol.name.clone(),
        parameters: parameters.iter().map(type_name).collect(),
        return_type,
        is_value: is_builtin_constant(&symbol.name),
    })
}

/// A compiler type as it is written in a program.
fn type_name(hir_type: &HirType) -> String {
    match hir_type {
        HirType::Integer => "integer".to_string(),
        HirType::Number => "number".to_string(),
        HirType::String => "string".to_string(),
        HirType::Bytes => "bytes".to_string(),
        HirType::Boolean => "boolean".to_string(),
        HirType::Void => "void".to_string(),
        HirType::Integer8 => "integer:8".to_string(),
        HirType::Integer8u => "integer:8u".to_string(),
        HirType::Integer16 => "integer:16".to_string(),
        HirType::Integer16u => "integer:16u".to_string(),
        HirType::Integer32 => "integer:32".to_string(),
        HirType::Integer32u => "integer:32u".to_string(),
        HirType::Integer64 => "integer:64".to_string(),
        HirType::Integer64u => "integer:64u".to_string(),
        HirType::Number32 => "number:32".to_string(),
        HirType::Number64 => "number:64".to_string(),
        HirType::List(element) => format!("list<{}>", type_name(element)),
        HirType::Matrix(element) => format!("matrix<{}>", type_name(element)),
        HirType::Pairs(key, value) => format!("pairs<{}, {}>", type_name(key), type_name(value)),
        HirType::Named { name, .. } => name.clone(),
        HirType::Inferred { .. } => "unknown".to_string(),
        HirType::Any => "any".to_string(),
        HirType::Handler => "handler".to_string(),
        HirType::Optional(inner) => format!("{}?", type_name(inner)),
    }
}

/// What a built-in does, for the ones whose signature does not say it.
/// Every name here is in the compiler's table (test
/// `described_builtins_exist`).
const BUILTIN_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "print",
        "Prints one value of any type and ends the line. Several lines are written with a `print:` block.",
    ),
    (
        "error",
        "Raises a failure with this message and ends the function. The caller handles it with `onError`; unhandled, it ends the program.",
    ),
];

pub fn builtin_description(qualified: &str) -> Option<&'static str> {
    BUILTIN_DESCRIPTIONS
        .iter()
        .find(|(name, _)| *name == qualified)
        .map(|(_, description)| *description)
}

/// A method of a built-in value type.
pub struct Method {
    pub name: &'static str,
    /// The call as a snippet. A placeholder holds an example value, except
    /// `item`, which stands for a value of the element type.
    pub snippet: &'static str,
    /// The return type; `T` is the element (or value) type of the receiver.
    pub returns: &'static str,
    pub description: &'static str,
}

/// A built-in type: what completion inserts, what hover says, and the methods
/// its values answer.
pub struct TypeInfo {
    /// The word of the type (`list`).
    pub name: &'static str,
    /// The type as a snippet (`list<${1:string}>`).
    pub snippet: &'static str,
    pub description: &'static str,
    /// Statements that show the type in use.
    pub example: &'static str,
}

impl TypeInfo {
    /// The methods its values answer, from the compiler's method table
    /// (#230), with the descriptions of `METHOD_DESCRIPTIONS`.
    pub fn methods(&self) -> &'static [Method] {
        static METHODS: OnceLock<std::collections::HashMap<&'static str, Vec<Method>>> =
            OnceLock::new();
        let all = METHODS.get_or_init(|| {
            TYPES
                .iter()
                .map(|info| (info.name, methods_from_compiler(info.name)))
                .collect()
        });
        all.get(self.name).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn method(&self, name: &str) -> Option<&'static Method> {
        self.methods().iter().find(|method| method.name == name)
    }
}

/// The offered methods of `type_word` from the compiler, as completion and
/// hover show them. The table lives as long as the server, so its text is
/// kept for good (`Box::leak`, once per method).
fn methods_from_compiler(type_word: &str) -> Vec<Method> {
    let keep = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    methods_of(type_word)
        .into_iter()
        .map(|info| {
            // The parameters a call passes: the required ones, and for a
            // method whose only parameter is optional (`items.remove(index)`)
            // that one, since the short form is for `.line` / `.pile` lists.
            let shown = info.required.max(info.parameters.len().min(1));
            let arguments: Vec<String> = info
                .parameters
                .iter()
                .take(shown)
                .enumerate()
                .map(|(index, parameter)| {
                    // `text.matches(...)` takes a pattern name (SEM010).
                    let example = if type_word == "string" && info.name == "matches" {
                        "\"email\""
                    } else {
                        example_value(parameter)
                    };
                    format!("${{{}:{}}}", index + 1, example)
                })
                .collect();
            Method {
                name: info.name,
                snippet: keep(format!("{}({})", info.name, arguments.join(", "))),
                returns: keep(info.return_type),
                description: METHOD_DESCRIPTIONS
                    .iter()
                    .find(|(word, name, _)| *word == type_word && *name == info.name)
                    .map(|(_, _, description)| *description)
                    .unwrap_or(""),
            }
        })
        .collect()
}

/// The example a snippet placeholder holds for a parameter of type
/// `parameter`; `item` and `value` stand for a value of the
/// receiver's element and value type.
fn example_value(parameter: &str) -> &'static str {
    match parameter {
        "integer" => "0",
        "number" => "0.0",
        "string" => "\"text\"",
        "boolean" => "true",
        "K" => "\"key\"",
        "V" => "value",
        _ => "item",
    }
}

/// What a built-in method does, by type and name. The names, parameters
/// and types come from the compiler (`method_table::methods_of`); the test
/// `described_methods_exist` checks every entry names one (#230).
const METHOD_DESCRIPTIONS: &[(&str, &str, &str)] = &[
    ("string", "length", "Number of characters"),
    ("string", "isEmpty", "True if the length is zero"),
    ("string", "isBlank", "True if empty or only whitespace"),
    ("string", "charAt", "Character at a position (0-based); a position outside the text stops the program"),
    ("string", "charCodeAt", "Code point of the character at a position; a position outside the text stops the program"),
    ("string", "substring", "The characters from start up to (not including) end"),
    ("string", "indexOf", "First position of the search text, or -1"),
    ("string", "lastIndexOf", "Last position of the search text, or -1"),
    ("string", "contains", "True if the search text is found"),
    ("string", "startsWith", "True if the text begins with the prefix"),
    ("string", "endsWith", "True if the text ends with the suffix"),
    ("string", "replace", "Replace every occurrence of old with new"),
    ("string", "split", "Split into a list on the delimiter"),
    ("string", "toUpperCase", "All letters uppercase"),
    ("string", "toLowerCase", "All letters lowercase"),
    ("string", "trim", "Remove leading and trailing whitespace"),
    ("string", "trimStart", "Remove leading whitespace"),
    ("string", "trimEnd", "Remove trailing whitespace"),
    ("string", "padStart", "Pad the beginning to reach a length"),
    ("string", "padEnd", "Pad the end to reach a length"),
    ("string", "matches", "True if the whole text matches a named pattern (\"email\", \"url\", \"uuid\", \"date\", ...)"),
    ("string", "encodeUrl", "The text percent-encoded for a URL part"),
    ("string", "decodeUrl", "The %XX escapes turned back into text"),
    ("string", "toInteger", "The text as a whole number; text that is not one raises a failure (handle with onError)"),
    ("string", "toNumber", "The text as a number; text that is not one raises a failure (handle with onError)"),
    ("string", "toBoolean", "The text as a boolean"),
    ("string", "toBytes", "The UTF-8 bytes of the text"),
    ("integer", "toString", "The number as text"),
    ("integer", "toNumber", "The same value as a number"),
    ("integer", "toBoolean", "False for zero, true otherwise"),
    ("number", "toString", "The number as text"),
    ("number", "toInteger", "The number as a whole number"),
    ("number", "toBoolean", "False for zero, true otherwise"),
    ("boolean", "toString", "\"true\" or \"false\""),
    ("bytes", "length", "Number of bytes"),
    ("bytes", "slice", "The bytes from start up to (not including) end"),
    ("bytes", "toList", "The bytes as a list of integers"),
    ("bytes", "toText", "The bytes read as UTF-8 text; bytes that are not UTF-8 raise a failure (handle with onError)"),
    ("any", "typeName", "The name of the type the value holds"),
    ("any", "asString", "The value as a string; another type raises a failure (handle with onError)"),
    ("any", "asInteger", "The value as an integer; another type raises a failure (handle with onError)"),
    ("any", "asNumber", "The value as a number; another type raises a failure (handle with onError)"),
    ("any", "asBoolean", "The value as a boolean; another type raises a failure (handle with onError)"),
    ("any", "asBytes", "The value as bytes; another type raises a failure (handle with onError)"),
    ("any", "asList", "The value as a list; another type raises a failure (handle with onError)"),
    ("any", "asPairs", "The value as pairs; another type raises a failure (handle with onError)"),
    ("list", "length", "Number of elements"),
    ("list", "isEmpty", "True if the length is zero"),
    ("list", "add", "Add an item to the end"),
    ("list", "insert", "Insert an item at a position"),
    ("list", "remove", "Remove and return the element at a position"),
    ("list", "removeLast", "Remove and return the last element"),
    ("list", "first", "First element"),
    ("list", "last", "Last element"),
    ("list", "contains", "True if the item is in the list"),
    ("list", "indexOf", "First position of the item, or -1"),
    ("list", "lastIndexOf", "Last position of the item, or -1"),
    ("list", "slice", "New list with the elements from start up to (not including) end"),
    ("list", "reverse", "New list in reverse order"),
    ("list", "sort", "New list sorted ascending"),
    ("list", "join", "The strings of a list<string> joined with a separator"),
    ("list", "toString", "The list as text"),
    ("matrix", "rows", "Number of rows"),
    ("matrix", "columns", "Number of columns"),
    ("matrix", "transpose", "Rows become columns"),
    ("matrix", "determinant", "The determinant of a square matrix"),
    ("matrix", "inverse", "The inverse of a square matrix"),
    ("matrix", "toString", "The matrix as text"),
    ("pairs", "length", "Number of entries"),
    ("pairs", "has", "True if the key has a value"),
    ("pairs", "remove", "Remove the entry of a key"),
    ("pairs", "toString", "The pairs as text"),
];

/// The built-in types.
pub const TYPES: &[TypeInfo] = &[
    TypeInfo {
        name: "integer",
        snippet: "integer",
        description: "Whole number, 64-bit signed. Overflow stops the program.",
        example: "integer count = 42\ninteger negative = -10\nprint(count + negative)",
    },
    TypeInfo {
        name: "number",
        snippet: "number",
        description: "Floating-point number, 64-bit. Rounding and other math are `math.` functions.",
        example: "number price = 3.75\nnumber rounded = math.round(price)\nprint(rounded)",
    },
    TypeInfo {
        name: "string",
        snippet: "string",
        description: "UTF-8 text. `{name}` in a literal inserts a value; `+` joins text with text.",
        example: "string name = \"Alice\"\nstring greeting = \"Hello, {name}\"\nprint(greeting)",
    },
    TypeInfo {
        name: "boolean",
        snippet: "boolean",
        description: "`true` or `false`.",
        example: "boolean isValid = true\nif not isValid\n\tprint(\"invalid\")",
    },
    TypeInfo {
        name: "bytes",
        snippet: "bytes",
        description: "Binary data. There is no literal, and text and bytes never mix.",
        example: "bytes data = \"Hi\".toBytes()\ninteger first = data[0]\nprint(first)",
    },
    TypeInfo {
        name: "void",
        snippet: "void",
        description: "Return type of a function that returns nothing.",
        example: "start:\n\tgreet(\"Ada\")\n\nfunctions:\n\tvoid greet(string name)\n\t\tprint(\"Hello, {name}\")",
    },
    TypeInfo {
        name: "any",
        snippet: "any",
        description: "A value whose type is known only at run time (JSON, plugin results). Convert it before use.",
        example: "any data = json.textToData(\"[1, 2]\") onError none\nlist<any> items = data.asList() onError []\nprint(items.length())",
    },
    TypeInfo {
        name: "list",
        snippet: "list<${1:string}>",
        description: "Ordered elements of one type, read and written with `items[i]`. A suffix sets a behavior: `list<T>.line` (first in, first out), `list<T>.pile` (last in, first out), `list<T>.unique` (no duplicates).",
        example: "list<integer> numbers = [1, 2, 3]\nnumbers.add(4)\ninteger first = numbers[0]\nlist<string>.line queue = []\nqueue.add(\"a\")\nstring next = queue.remove()\nprint(first)\nprint(next)",
    },
    TypeInfo {
        name: "matrix",
        snippet: "matrix<${1:number}>",
        description: "Rows and columns of integers or numbers. `+`, `-` and `*` work on whole matrices.",
        example: "matrix<number> grid = [[1.0, 2.0], [3.0, 4.0]]\nprint(grid.rows())",
    },
    TypeInfo {
        name: "pairs",
        snippet: "pairs<string, ${1:integer}>",
        description: "Values by string key, read and written with `entries[key]`.",
        example: "pairs<string, integer> ages = {ana: 30}\nages[\"bo\"] = 41\ninteger age = ages[\"ana\"]\nprint(age)",
    },
];

pub fn type_info(name: &str) -> Option<&'static TypeInfo> {
    TYPES.iter().find(|info| info.name == name)
}

pub fn is_identifier_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A snippet as plain text: every `${n:text}` placeholder becomes
/// `fill(text)` and `$n` tab stops are dropped.
pub fn expand_snippet(snippet: &str, fill: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = snippet;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let placeholder = after.strip_prefix('{').and_then(|body| {
            let (inside, following) = body.split_once('}')?;
            let (_, text) = inside.split_once(':')?;
            Some((text, following))
        });
        match placeholder {
            Some((text, following)) => {
                out.push_str(&fill(text));
                rest = following;
            }
            None => {
                let digits = after.chars().take_while(char::is_ascii_digit).count();
                if digits == 0 {
                    out.push('$');
                }
                rest = &after[digits..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The error codes and messages the compiler reports for `source`, checked
/// through the same entry point as the editor diagnostics.
#[cfg(test)]
pub fn compile_errors(source: &str) -> Vec<String> {
    let file = std::env::temp_dir()
        .join("clean-language-server-tests")
        .join("probe.cln");
    clean_language_compiler::diagnose_source(source, &file.to_string_lossy())
        .errors
        .iter()
        .map(|error| {
            let code = error
                .context()
                .and_then(|context| context.error_code.clone())
                .unwrap_or_else(|| "NOCODE".to_string());
            format!("{code}: {error}")
        })
        .collect()
}

/// `statements` as the body of a `start:` block.
#[cfg(test)]
pub fn in_start(statements: &str) -> String {
    let mut program = String::from("start:\n");
    for line in statements.lines() {
        program.push('\t');
        program.push_str(line);
        program.push('\n');
    }
    program
}

#[cfg(test)]
mod tests {
    use super::*;
    use clean_language_compiler::resolver::BUILTIN_CONSTANTS;

    /// A declaration of `value` of the type, and the type `T` stands for in
    /// its methods' return types.
    fn sample(type_name: &str) -> (&'static str, &'static str) {
        match type_name {
            "integer" => ("integer value = 42", ""),
            "number" => ("number value = 3.5", ""),
            "string" => ("string value = \"12\"", ""),
            "boolean" => ("boolean value = true", ""),
            "bytes" => ("bytes value = \"Hi\".toBytes()", ""),
            "any" => ("any value = 1", ""),
            "list" => ("list<string> value = [\"b\", \"a\"]", "string"),
            "matrix" => ("matrix<number> value = [[1.0, 2.0], [3.0, 4.0]]", "number"),
            "pairs" => ("pairs<string, integer> value = {a: 1}", "integer"),
            other => panic!("no sample value for type `{other}`: add one to this test"),
        }
    }

    fn fill_method_placeholder(text: &str) -> String {
        if text == "item" {
            "\"x\"".to_string()
        } else {
            text.to_string()
        }
    }

    #[test]
    fn compile_errors_reports_what_the_compiler_rejects() {
        assert!(compile_errors(&in_start("print(1)")).is_empty());
        let errors = compile_errors(&in_start("string value = \"a\"\nprint(value.hashCode())"));
        assert!(
            errors.iter().any(|error| error.starts_with("SEM022")),
            "expected SEM022 for an unknown method, got {errors:?}"
        );
    }

    #[test]
    fn every_listed_method_compiles_with_its_return_type() {
        let mut checked = 0;
        for info in TYPES {
            if info.methods().is_empty() {
                continue;
            }
            let (declaration, element) = sample(info.name);
            for method in info.methods() {
                let call = expand_snippet(method.snippet, &fill_method_placeholder);
                let returns = method.returns.replace('T', element);
                let statement = if returns == "void" {
                    format!("value.{call}")
                } else {
                    format!("{returns} result = value.{call}")
                };
                let program = in_start(&format!("{declaration}\n{statement}"));
                let errors = compile_errors(&program);
                assert!(
                    errors.is_empty(),
                    "{}.{} does not compile:\n{program}\n{errors:?}",
                    info.name,
                    method.name
                );
                checked += 1;
            }
        }
        assert!(checked > 60, "only {checked} methods were checked");
    }

    #[test]
    fn method_snippets_call_the_method_they_name() {
        for info in TYPES {
            for method in info.methods() {
                assert!(
                    method.snippet.starts_with(&format!("{}(", method.name)),
                    "{}.{} inserts {:?}",
                    info.name,
                    method.name,
                    method.snippet
                );
            }
        }
    }

    /// A function whose body declares `value` with the type as written.
    fn declaration_program(written: &str) -> String {
        format!(
            "start:\n\tprobe()\n\nfunctions:\n\tvoid probe()\n\t\t{written} value\n\t\tprint(1)\n"
        )
    }

    #[test]
    fn every_type_snippet_compiles_as_a_type() {
        for info in TYPES {
            let written = expand_snippet(info.snippet, &|text| text.to_string());
            let program = if info.name == "void" {
                format!("start:\n\tprobe()\n\nfunctions:\n\t{written} probe()\n\t\tprint(1)\n")
            } else {
                declaration_program(&written)
            };
            let errors = compile_errors(&program);
            assert!(
                errors.is_empty(),
                "type `{written}` does not compile:\n{program}\n{errors:?}"
            );
        }
        for unknown in ["matrx<number>", "text", "pairs<integer, integer>"] {
            assert!(
                !compile_errors(&declaration_program(unknown)).is_empty(),
                "the check accepts `{unknown}`, which is not a type"
            );
        }
    }

    #[test]
    fn every_type_example_compiles() {
        for info in TYPES {
            let program = if info.example.starts_with("start:") {
                info.example.to_string()
            } else {
                in_start(info.example)
            };
            let errors = compile_errors(&program);
            assert!(
                errors.is_empty(),
                "the example of `{}` does not compile:\n{program}\n{errors:?}",
                info.name
            );
        }
    }

    #[test]
    fn builtins_come_from_the_compiler_table() {
        let builtins = builtins();
        assert!(builtins.function("print").is_some());
        assert!(builtins.function("error").is_some());
        let math = builtins.namespace("math").expect("math namespace");
        assert!(math.function("sqrt").is_some());
        assert_eq!(
            math.function("sqrt").map(BuiltinFunction::signature),
            Some("number math.sqrt(number)".to_string())
        );

        // Removed names the table still knows are not offered.
        for removed in ["println", "printl", "input"] {
            assert!(
                builtins.function(removed).is_none(),
                "`{removed}` is offered"
            );
        }
        assert!(math.function("pow").is_none());
        for name in builtins
            .functions
            .iter()
            .map(|function| &function.qualified)
            .chain(
                builtins
                    .namespaces
                    .iter()
                    .flat_map(|namespace| &namespace.functions)
                    .map(|function| &function.qualified),
            )
        {
            assert!(!name.starts_with('_'), "bridge import `{name}` is offered");
            assert!(!removed_builtin(name), "removed `{name}` is offered");
        }
    }

    /// A value of a parameter type, as written in a call.
    fn sample_argument(parameter: &str) -> String {
        match parameter {
            "integer" => "1",
            "number" => "1.5",
            // A text that is also a path inside the default `data` folder,
            // which the `file.` functions require of a literal path.
            "string" => "\"data/x\"",
            "boolean" => "true",
            "any" => "1",
            "bytes" => "\"x\".toBytes()",
            "list<integer>" => "[1]",
            "list<string>" => "[\"a\"]",
            other => panic!("no sample argument for a `{other}` parameter: add one to this test"),
        }
        .to_string()
    }

    fn sample_call(function: &BuiltinFunction) -> String {
        let call = expand_snippet(&function.snippet(), &sample_argument);
        match function.qualified.split_once('.') {
            Some((namespace, _)) => format!("{namespace}.{call}"),
            None => call,
        }
    }

    /// Every namespace function that is offered compiles as offered: with
    /// its parameter types and its return type.
    #[test]
    fn every_namespace_function_compiles() {
        // `process.run` takes a command the package manifest lists
        // (decision 06), so the probe's folder gets a manifest listing one.
        let folder = std::env::temp_dir().join("clean-language-server-tests");
        std::fs::create_dir_all(&folder).expect("probe folder");
        std::fs::write(
            folder.join("main.cln"),
            "package: Probe\n\tentry: probe.cln\n\tcommands:\n\t\tprobe: \"probe\"\n",
        )
        .expect("probe manifest");
        let mut checked = 0;
        for namespace in &builtins().namespaces {
            for function in &namespace.functions {
                let mut call = sample_call(function);
                if namespace.name == "process" {
                    // The first text argument is the command's name.
                    call = call.replacen("\"data/x\"", "\"probe\"", 1);
                }
                let statement = if function.return_type == "void" {
                    call
                } else {
                    format!("{} result = {call}", function.return_type)
                };
                let errors = compile_errors(&in_start(&statement));
                assert!(
                    errors.is_empty(),
                    "`{statement}` does not compile: {errors:?}"
                );
                checked += 1;
            }
        }
        assert!(checked > 40, "only {checked} functions were checked");
    }

    /// The core functions the table once lacked (#229) come from it now.
    #[test]
    fn core_namespace_functions_come_from_the_table() {
        let builtins = builtins();
        for (namespace, function) in [
            ("env", "get"),
            ("time", "now"),
            ("time", "unixSeconds"),
            ("string", "fromCharCode"),
            ("input", "text"),
            ("input", "integer"),
            ("input", "number"),
            ("input", "yesNo"),
        ] {
            assert!(
                builtins
                    .namespace(namespace)
                    .is_some_and(|ns| ns.function(function).is_some()),
                "`{namespace}.{function}` is missing"
            );
        }
        let input = builtins.namespace("input").expect("input namespace");
        assert!(
            input.function("string").is_none(),
            "`input.string` was removed"
        );
    }

    #[test]
    fn global_builtins_compile() {
        let builtins = builtins();
        assert!(!builtins.functions.is_empty());
        for function in &builtins.functions {
            let call = sample_call(function);
            let errors = compile_errors(&in_start(&call));
            assert!(errors.is_empty(), "`{call}` does not compile: {errors:?}");
        }
    }

    /// A member is a value exactly when the compiler says so for `ns.name()`.
    #[test]
    fn namespace_values_match_the_compiler() {
        let mut values = Vec::new();
        for namespace in &builtins().namespaces {
            for function in &namespace.functions {
                if !function.parameters.is_empty() {
                    assert!(!function.is_value, "{} takes arguments", function.qualified);
                    continue;
                }
                let errors = compile_errors(&in_start(&format!("{}()", function.qualified)));
                let compiler_says_value = errors.iter().any(|error| error.contains("is a value"));
                assert_eq!(
                    function.is_value, compiler_says_value,
                    "`{}`: listed as a value = {}, compiler: {errors:?}",
                    function.qualified, function.is_value
                );
                if function.is_value {
                    values.push(function.qualified.as_str());
                }
            }
        }
        values.sort_unstable();
        let mut expected = BUILTIN_CONSTANTS.to_vec();
        expected.sort_unstable();
        assert_eq!(values, expected, "a listed value is not in the compiler");
    }

    /// Every method description names a method the compiler offers, and
    /// every offered method has one (#230).
    #[test]
    fn described_methods_exist() {
        for (word, name, _) in METHOD_DESCRIPTIONS {
            let info = type_info(word).unwrap_or_else(|| panic!("no type {word}"));
            assert!(
                info.method(name).is_some(),
                "`{word}.{name}` is not offered by the compiler"
            );
        }
        for info in TYPES {
            for method in info.methods() {
                assert!(
                    !method.description.is_empty(),
                    "`{}.{}` has no description in METHOD_DESCRIPTIONS",
                    info.name,
                    method.name
                );
            }
        }
    }

    #[test]
    fn described_builtins_exist() {
        let builtins = builtins();
        for (name, _) in BUILTIN_DESCRIPTIONS {
            let known = match name.split_once('.') {
                Some((namespace, function)) => builtins
                    .namespace(namespace)
                    .is_some_and(|namespace| namespace.function(function).is_some()),
                None => builtins.function(name).is_some(),
            };
            assert!(known, "`{name}` is described but is not a built-in");
        }
    }

    #[test]
    fn expand_snippet_fills_placeholders() {
        let expanded = expand_snippet("if ${1:condition}\n\t${2:body}$0", &|text| {
            format!("<{text}>")
        });
        assert_eq!(expanded, "if <condition>\n\t<body>");
    }
}
