//! The methods of the built-in types, as data (#230).
//!
//! One table says which methods each built-in type answers, with the
//! parameter types, how many of them must be passed, and the result type.
//! The type checker reads it to check a method call
//! (`TypeInference::builtin_method_signature`, `infer_bytes_method`,
//! `check_any_method_call`), and tools read it through [`methods_of`]: the
//! language server for completion and hover, the MCP `list_types` tool. A
//! method is added in one place, here, and every reader sees it.
//!
//! The methods are those of `foundation/docs/language/stdlib/core.md` and
//! `types/type-system.md` (`any` and `bytes`).

use crate::typechecker::tast::ConcreteType;

/// The kind of value a method is called on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receiver {
    /// `integer` (plain, 64-bit) and every sized integer that is 64-bit.
    Integer,
    /// A sized integer other than 64-bit (`integer:8`, `integer:32u`, ...).
    IntegerSized,
    Number,
    Boolean,
    String,
    Bytes,
    List,
    Matrix,
    Pairs,
    Any,
}

/// A parameter or result type, written against the receiver: `Element` is
/// the item type of a list or matrix, `Key` / `Value` those of pairs,
/// `Itself` the receiver's own type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    /// The integer type of lengths and positions (`ConcreteType::Integer`).
    Integer,
    /// A plain 64-bit `integer` result (`ConcreteType::INTEGER`).
    Integer64,
    Number,
    String,
    Boolean,
    Bytes,
    Any,
    /// No value (`void`).
    Nothing,
    Element,
    Key,
    Value,
    Itself,
    ListOfString,
    ListOfInteger64,
    ListOfAny,
    MatrixOfNumber,
    PairsOfStringAny,
}

/// One method of a built-in type.
#[derive(Debug, Clone, Copy)]
pub struct MethodEntry {
    pub receiver: Receiver,
    pub name: &'static str,
    pub params: &'static [Ty],
    /// The first `required` parameters must be passed; the rest are optional.
    pub required: usize,
    pub returns: Ty,
    /// Only on a `list<string>` (`words.join(sep)`, decision MTH-02).
    pub text_list_only: bool,
    /// Shown to programmers (completion, `list_types`). An old spelling the
    /// docs make `FUNC001` (`.push()`, `.size()`, `A.cols()`, ...) or an
    /// identity conversion stays in the table, so code the compiler or a
    /// plugin generates still types, but is not offered.
    pub offered: bool,
}

const fn m(
    receiver: Receiver,
    name: &'static str,
    params: &'static [Ty],
    required: usize,
    returns: Ty,
) -> MethodEntry {
    MethodEntry {
        receiver,
        name,
        params,
        required,
        returns,
        text_list_only: false,
        offered: true,
    }
}

/// An entry that is not offered (see [`MethodEntry::offered`]).
const fn old(
    receiver: Receiver,
    name: &'static str,
    params: &'static [Ty],
    required: usize,
    returns: Ty,
) -> MethodEntry {
    MethodEntry {
        offered: false,
        ..m(receiver, name, params, required, returns)
    }
}

use Receiver as R;
use Ty as T;

/// Every method of every built-in type.
pub const BUILTIN_METHODS: &[MethodEntry] = &[
    // integer: the conversions. `math.abs(n)` and rounding are `math.`
    // functions: numbers have no math methods (decision MTH-07).
    m(R::Integer, "toString", &[], 0, T::String),
    // `.toInteger()` gives a plain `integer` (64-bit): from `integer:32` it
    // widens, from `integer:64u` it must fit.
    old(R::Integer, "toInteger", &[], 0, T::Integer64),
    m(R::Integer, "toNumber", &[], 0, T::Number),
    m(R::Integer, "toBoolean", &[], 0, T::Boolean),
    m(R::IntegerSized, "toInteger", &[], 0, T::Integer64),
    // number
    m(R::Number, "toString", &[], 0, T::String),
    old(R::Number, "toNumber", &[], 0, T::Number),
    m(R::Number, "toInteger", &[], 0, T::Integer64),
    m(R::Number, "toBoolean", &[], 0, T::Boolean),
    // boolean
    m(R::Boolean, "toString", &[], 0, T::String),
    // matrix (`inverse` and `determinant` compute with numbers, so the
    // inverse is always a `matrix<number>`)
    m(R::Matrix, "rows", &[], 0, T::Integer),
    old(R::Matrix, "cols", &[], 0, T::Integer),
    m(R::Matrix, "columns", &[], 0, T::Integer),
    m(R::Matrix, "transpose", &[], 0, T::Itself),
    m(R::Matrix, "determinant", &[], 0, T::Number),
    m(R::Matrix, "inverse", &[], 0, T::MatrixOfNumber),
    m(R::Matrix, "toString", &[], 0, T::String),
    // string
    old(R::String, "toString", &[], 0, T::String),
    m(R::String, "toUpperCase", &[], 0, T::String),
    m(R::String, "toLowerCase", &[], 0, T::String),
    m(R::String, "trim", &[], 0, T::String),
    m(R::String, "trimStart", &[], 0, T::String),
    m(R::String, "trimEnd", &[], 0, T::String),
    m(R::String, "encodeUrl", &[], 0, T::String),
    m(R::String, "decodeUrl", &[], 0, T::String),
    m(R::String, "length", &[], 0, T::Integer),
    old(R::String, "size", &[], 0, T::Integer),
    m(R::String, "toInteger", &[], 0, T::Integer64),
    m(R::String, "toNumber", &[], 0, T::Number),
    m(R::String, "toBoolean", &[], 0, T::Boolean),
    m(R::String, "isEmpty", &[], 0, T::Boolean),
    old(R::String, "isNotEmpty", &[], 0, T::Boolean),
    m(R::String, "isBlank", &[], 0, T::Boolean),
    m(R::String, "toBytes", &[], 0, T::Bytes),
    m(
        R::String,
        "substring",
        &[T::Integer, T::Integer],
        2,
        T::String,
    ),
    m(R::String, "charAt", &[T::Integer], 1, T::String),
    m(R::String, "charCodeAt", &[T::Integer], 1, T::Integer),
    m(
        R::String,
        "indexOf",
        &[T::String, T::Integer],
        1,
        T::Integer,
    ),
    m(
        R::String,
        "lastIndexOf",
        &[T::String, T::Integer],
        1,
        T::Integer,
    ),
    m(R::String, "contains", &[T::String], 1, T::Boolean),
    m(R::String, "startsWith", &[T::String], 1, T::Boolean),
    m(R::String, "endsWith", &[T::String], 1, T::Boolean),
    m(R::String, "replace", &[T::String, T::String], 2, T::String),
    old(
        R::String,
        "replaceAll",
        &[T::String, T::String],
        2,
        T::String,
    ),
    old(R::String, "concat", &[T::String], 1, T::String),
    m(R::String, "split", &[T::String], 1, T::ListOfString),
    m(
        R::String,
        "padStart",
        &[T::Integer, T::String],
        2,
        T::String,
    ),
    m(R::String, "padEnd", &[T::Integer, T::String], 2, T::String),
    old(R::String, "repeat", &[T::Integer], 1, T::String),
    m(R::String, "matches", &[T::String], 1, T::Boolean),
    // bytes (type-system.md "The bytes type", decision TYP-02)
    m(R::Bytes, "length", &[], 0, T::Integer64),
    m(
        R::Bytes,
        "slice",
        &[T::Integer64, T::Integer64],
        2,
        T::Bytes,
    ),
    m(R::Bytes, "toList", &[], 0, T::ListOfInteger64),
    m(R::Bytes, "toText", &[], 0, T::String),
    // list
    m(R::List, "length", &[], 0, T::Integer),
    old(R::List, "size", &[], 0, T::Integer),
    m(R::List, "add", &[T::Element], 1, T::Nothing),
    old(R::List, "push", &[T::Element], 1, T::Nothing),
    m(R::List, "insert", &[T::Integer, T::Element], 2, T::Nothing),
    old(R::List, "set", &[T::Integer, T::Element], 2, T::Nothing),
    old(R::List, "get", &[T::Integer], 1, T::Element),
    // `remove()` without an index takes the element the list's behavior
    // (`.line`, `.pile`) designates.
    m(R::List, "remove", &[T::Integer], 0, T::Element),
    old(R::List, "pop", &[], 0, T::Element),
    m(R::List, "removeLast", &[], 0, T::Element),
    // `.line` / `.pile` lists only, and a tool cannot tell the behavior
    // from the type word, so it is not offered.
    old(R::List, "peek", &[], 0, T::Element),
    m(R::List, "first", &[], 0, T::Element),
    m(R::List, "last", &[], 0, T::Element),
    m(R::List, "contains", &[T::Element], 1, T::Boolean),
    m(R::List, "indexOf", &[T::Element], 1, T::Integer),
    m(R::List, "lastIndexOf", &[T::Element], 1, T::Integer),
    m(R::List, "isEmpty", &[], 0, T::Boolean),
    old(R::List, "isNotEmpty", &[], 0, T::Boolean),
    m(R::List, "toString", &[], 0, T::String),
    m(R::List, "reverse", &[], 0, T::Itself),
    m(R::List, "sort", &[], 0, T::Itself),
    m(R::List, "slice", &[T::Integer, T::Integer], 2, T::Itself),
    old(R::List, "concat", &[T::Itself], 1, T::Itself),
    MethodEntry {
        text_list_only: true,
        ..m(R::List, "join", &[T::String], 1, T::String)
    },
    // pairs
    old(R::Pairs, "get", &[T::Key], 1, T::Value),
    m(R::Pairs, "has", &[T::Key], 1, T::Boolean),
    old(R::Pairs, "set", &[T::Key, T::Value], 2, T::Nothing),
    m(R::Pairs, "remove", &[T::Key], 1, T::Nothing),
    m(R::Pairs, "length", &[], 0, T::Integer),
    old(R::Pairs, "len", &[], 0, T::Integer),
    old(R::Pairs, "size", &[], 0, T::Integer),
    m(R::Pairs, "toString", &[], 0, T::String),
    // any: each one dispatches on the type the value holds at run time
    // (type-system.md "The `any` type", TYP-14 / TYP-17).
    m(R::Any, "typeName", &[], 0, T::String),
    m(R::Any, "asInteger", &[], 0, T::Integer64),
    m(R::Any, "asNumber", &[], 0, T::Number),
    m(R::Any, "asString", &[], 0, T::String),
    m(R::Any, "asBytes", &[], 0, T::Bytes),
    m(R::Any, "asBoolean", &[], 0, T::Boolean),
    m(R::Any, "asList", &[], 0, T::ListOfAny),
    m(R::Any, "asPairs", &[], 0, T::PairsOfStringAny),
    old(R::Any, "toString", &[], 0, T::String),
    old(R::Any, "toInteger", &[], 0, T::Integer64),
    old(R::Any, "toNumber", &[], 0, T::Number),
    old(R::Any, "toBoolean", &[], 0, T::Boolean),
    old(R::Any, "length", &[], 0, T::Any),
    old(R::Any, "get", &[T::Any], 1, T::Any),
    old(R::Any, "isDefined", &[], 0, T::Boolean),
    old(R::Any, "isNotDefined", &[], 0, T::Boolean),
    old(R::Any, "isEmpty", &[], 0, T::Boolean),
    old(R::Any, "isNotEmpty", &[], 0, T::Boolean),
];

/// The receiver kind of a value of type `receiver`, when it is a built-in
/// type with methods.
pub fn receiver_kind(receiver: &ConcreteType) -> Option<Receiver> {
    if receiver.is_integer64() {
        return Some(R::Integer);
    }
    Some(match receiver {
        ConcreteType::Integer => R::Integer,
        ConcreteType::IntegerSized { .. } => R::IntegerSized,
        ConcreteType::Number => R::Number,
        ConcreteType::Boolean => R::Boolean,
        ConcreteType::String => R::String,
        ConcreteType::Bytes => R::Bytes,
        ConcreteType::Array(_) => R::List,
        ConcreteType::Matrix(_) => R::Matrix,
        ConcreteType::Pairs(_, _) => R::Pairs,
        ConcreteType::Any => R::Any,
        _ => return None,
    })
}

/// The entry for `receiver.method(...)`, if the type has that method.
pub fn find(receiver: &ConcreteType, method: &str) -> Option<&'static MethodEntry> {
    let kind = receiver_kind(receiver)?;
    let text_list =
        matches!(receiver, ConcreteType::Array(e) if matches!(**e, ConcreteType::String));
    BUILTIN_METHODS
        .iter()
        .find(|e| e.receiver == kind && e.name == method && (!e.text_list_only || text_list))
}

/// The entries of one receiver kind, in table order.
pub fn entries(kind: Receiver) -> impl Iterator<Item = &'static MethodEntry> {
    BUILTIN_METHODS.iter().filter(move |e| e.receiver == kind)
}

impl Ty {
    /// The type this stands for on a value of type `receiver`.
    pub fn resolve(self, receiver: &ConcreteType) -> ConcreteType {
        use ConcreteType as C;
        let element = || match receiver {
            C::Array(e) | C::Matrix(e) => (**e).clone(),
            _ => C::Unknown,
        };
        match self {
            T::Integer => C::Integer,
            T::Integer64 => C::INTEGER,
            T::Number => C::Number,
            T::String => C::String,
            T::Boolean => C::Boolean,
            T::Bytes => C::Bytes,
            T::Any => C::Any,
            T::Nothing => C::Undefined,
            T::Element => element(),
            T::Key => match receiver {
                C::Pairs(k, _) => (**k).clone(),
                _ => C::Unknown,
            },
            T::Value => match receiver {
                C::Pairs(_, v) => (**v).clone(),
                _ => C::Unknown,
            },
            T::Itself => receiver.clone(),
            T::ListOfString => C::Array(Box::new(C::String)),
            T::ListOfInteger64 => C::Array(Box::new(C::INTEGER)),
            T::ListOfAny => C::Array(Box::new(C::Any)),
            T::MatrixOfNumber => C::Matrix(Box::new(C::Number)),
            T::PairsOfStringAny => C::Pairs(Box::new(C::String), Box::new(C::Any)),
        }
    }
}

/// A method as tools show it, with types as a program writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInfo {
    pub name: &'static str,
    pub parameters: Vec<String>,
    /// How many of `parameters` must be passed.
    pub required: usize,
    pub return_type: String,
}

/// The built-in types that have methods, as a program writes them.
pub const TYPES_WITH_METHODS: &[&str] = &[
    "integer", "number", "boolean", "string", "bytes", "list", "matrix", "pairs", "any",
];

/// The methods of the built-in type `type_word` (`string`, `list`, ...),
/// sorted by name; empty for a type without methods. Element types are
/// written `T` (list, matrix) and `K` / `V` (pairs).
pub fn methods_of(type_word: &str) -> Vec<MethodInfo> {
    let generic = |name: &str| ConcreteType::Generic {
        name: name.to_string(),
        bounds: Vec::new(),
    };
    let (kind, receiver) = match type_word {
        "integer" => (R::Integer, ConcreteType::INTEGER),
        "number" => (R::Number, ConcreteType::Number),
        "boolean" => (R::Boolean, ConcreteType::Boolean),
        "string" => (R::String, ConcreteType::String),
        "bytes" => (R::Bytes, ConcreteType::Bytes),
        "list" => (R::List, ConcreteType::Array(Box::new(generic("T")))),
        "matrix" => (R::Matrix, ConcreteType::Matrix(Box::new(generic("T")))),
        "pairs" => (
            R::Pairs,
            ConcreteType::Pairs(Box::new(generic("K")), Box::new(generic("V"))),
        ),
        "any" => (R::Any, ConcreteType::Any),
        _ => return Vec::new(),
    };
    let mut methods: Vec<MethodInfo> = entries(kind)
        .filter(|e| e.offered)
        .map(|e| MethodInfo {
            name: e.name,
            parameters: e
                .params
                .iter()
                .map(|p| clean_type_name(&p.resolve(&receiver)))
                .collect(),
            required: e.required,
            return_type: clean_type_name(&e.returns.resolve(&receiver)),
        })
        .collect();
    methods.sort_by(|a, b| a.name.cmp(b.name));
    methods
}

/// A type as a program writes it (`list<string>`, `integer`, `void`).
pub fn clean_type_name(t: &ConcreteType) -> String {
    use ConcreteType as C;
    match t {
        C::Integer => "integer".to_string(),
        t if t.is_integer64() => "integer".to_string(),
        C::Number => "number".to_string(),
        C::String => "string".to_string(),
        C::Boolean => "boolean".to_string(),
        C::Bytes => "bytes".to_string(),
        C::Any => "any".to_string(),
        C::Undefined | C::Null => "void".to_string(),
        C::Array(e) => format!("list<{}>", clean_type_name(e)),
        C::Matrix(e) => format!("matrix<{}>", clean_type_name(e)),
        C::Pairs(k, v) => format!("pairs<{}, {}>", clean_type_name(k), clean_type_name(v)),
        C::Generic { name, .. } => name.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_method_is_listed_once_per_receiver() {
        for (i, a) in BUILTIN_METHODS.iter().enumerate() {
            for b in &BUILTIN_METHODS[i + 1..] {
                assert!(
                    !(a.receiver == b.receiver && a.name == b.name),
                    "{:?}.{} is listed twice",
                    a.receiver,
                    a.name
                );
            }
            assert!(a.required <= a.params.len(), "{}", a.name);
        }
    }

    #[test]
    fn methods_of_writes_types_as_a_program_does() {
        let list = methods_of("list");
        let add = list.iter().find(|m| m.name == "add").unwrap();
        assert_eq!(add.parameters, vec!["T".to_string()]);
        assert_eq!(add.return_type, "void");
        let first = list.iter().find(|m| m.name == "first").unwrap();
        assert_eq!(first.return_type, "T");
        assert!(
            list.iter().all(|m| m.name != "push"),
            "old spellings are not offered"
        );
        let split = methods_of("string")
            .into_iter()
            .find(|m| m.name == "split")
            .unwrap();
        assert_eq!(split.return_type, "list<string>");
        let has = methods_of("pairs")
            .into_iter()
            .find(|m| m.name == "has")
            .unwrap();
        assert_eq!(has.parameters, vec!["K".to_string()]);
        assert_eq!(has.return_type, "boolean");
        for word in TYPES_WITH_METHODS {
            assert!(!methods_of(word).is_empty(), "{word}");
        }
        assert!(methods_of("void").is_empty());
    }
}
