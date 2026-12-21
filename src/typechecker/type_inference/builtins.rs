//! The built-in functions, namespaces and methods the checker knows, and
//! the argument checks of built-in method calls.

use super::{BuiltinMethod, TypeInference};
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::typechecker::tast::{AssignRole, ConcreteType, TastExpression};

impl<'a> TypeInference<'a> {
    /// Initialize built-in types and add them to type environment
    pub(super) fn initialize_builtins(&mut self) {
        // Specifically add known builtin functions to type environment
        // We know these functions exist from PassthroughResolver::load_builtin_functions

        // Find print function by name in global scope and add to type environment
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("print", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String], // print accepts any type but we'll use string
                    return_type: Box::new(ConcreteType::Null), // print returns void
                    is_background: false,
                },
            );
        }

        // Find println function
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("println", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Null),
                    is_background: false,
                },
            );
        }

        // Find printl function
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("printl", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Null),
                    is_background: false,
                },
            );
        }

        // Find input function
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("input", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        // Find inputInteger function
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("inputInteger", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Integer),
                    is_background: false,
                },
            );
        }

        // Find inputNumber function
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("inputNumber", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        // Add namespace symbols to type environment
        // This allows namespace identifiers to be recognized as valid symbols
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Namespace, // Add new namespace type
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("http", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        // Add compare namespace to type environment
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("compare", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        // Add conditional namespace to type environment
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("conditional", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        // Add logical namespace to type environment
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("logical", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(symbol_id, ConcreteType::Namespace);
        }

        // Dynamically register ALL namespace symbols (including plugin-provided ones
        // like req, db, ui) so they are recognized as valid identifiers
        for (&symbol_id, symbol_info) in self.symbol_table.all_symbols() {
            if matches!(
                symbol_info.kind,
                crate::resolver::symbol_table::SymbolKind::Namespace { .. }
            ) {
                self.type_env
                    .entry(symbol_id)
                    .or_insert(ConcreteType::Namespace);
            }
        }

        // Add math namespace functions to type environment
        // These correspond to the namespace functions registered in symbol_table.rs

        // Math namespace functions
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_max", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number, ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_min", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number, ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_abs", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_sqrt", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_trunc", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_pi", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_sin", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_cos", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_tan", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_log", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_pow", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number, ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_floor", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_ceil", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("math_round", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Number],
                    return_type: Box::new(ConcreteType::Number),
                    is_background: false,
                },
            );
        }

        // String namespace functions
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string_length", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Integer),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string_substring", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![
                        ConcreteType::String,
                        ConcreteType::Integer,
                        ConcreteType::Integer,
                    ],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string_toUpperCase", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string_toLowerCase", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("string_contains", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String, ConcreteType::String],
                    return_type: Box::new(ConcreteType::Boolean),
                    is_background: false,
                },
            );
        }

        // List namespace functions

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("list_size", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::Array(Box::new(ConcreteType::Number))],
                    return_type: Box::new(ConcreteType::Integer),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("list_push", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![
                        ConcreteType::Array(Box::new(ConcreteType::Number)),
                        ConcreteType::Number,
                    ],
                    return_type: Box::new(ConcreteType::Undefined),
                    is_background: false,
                },
            );
        }

        // HTTP namespace functions
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("http_get", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("http_post", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String, ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("http_put", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String, ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("http_delete", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        // File namespace functions
        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file_read", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::String),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file_write", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String, ConcreteType::String],
                    return_type: Box::new(ConcreteType::Boolean),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file_append", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String, ConcreteType::String],
                    return_type: Box::new(ConcreteType::Boolean),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file_exists", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Boolean),
                    is_background: false,
                },
            );
        }

        if let Some(symbol_id) = self
            .symbol_table
            .lookup_symbol_in_scope("file_delete", crate::resolver::ScopeId(0))
        {
            self.type_env.insert(
                symbol_id,
                ConcreteType::Function {
                    parameters: vec![ConcreteType::String],
                    return_type: Box::new(ConcreteType::Boolean),
                    is_background: false,
                },
            );
        }

        // Generic registration: Register all builtin functions from symbol table
        // This automatically handles namespace functions and other builtins
        let builtin_symbols: Vec<_> = self.symbol_table.accessible_symbols();
        for symbol_id in builtin_symbols {
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                if self.symbol_table.is_builtin(symbol_id) {
                    match &symbol.kind {
                        // Skip if already registered (to preserve manual overrides above)
                        crate::resolver::SymbolKind::Function {
                            parameters,
                            return_type,
                        } if !self.type_env.contains_key(&symbol_id) => {
                            let concrete_params: Vec<ConcreteType> = parameters
                                .iter()
                                .map(|t| self.hir_type_to_concrete(t))
                                .collect();
                            let concrete_return = return_type
                                .as_ref()
                                .map(|t| Box::new(self.hir_type_to_concrete(t)))
                                .unwrap_or_else(|| Box::new(ConcreteType::Null));

                            self.type_env.insert(
                                symbol_id,
                                ConcreteType::Function {
                                    parameters: concrete_params,
                                    return_type: concrete_return,
                                    is_background: false,
                                },
                            );
                        }
                        _ => {
                            // Skip non-function builtins (classes, namespaces, etc.)
                        }
                    }
                }
            }
        }
    }

    /// Signature of a built-in method of a primitive, list or pairs value
    /// (stdlib-reference.md §3–§5): its parameter types, how many of them
    /// are required, and its return type.
    pub(super) fn builtin_method_signature(
        receiver: &ConcreteType,
        method: &str,
    ) -> Option<BuiltinMethod> {
        use ConcreteType as T;
        let sig = |params: Vec<ConcreteType>, required: usize, return_type: ConcreteType| {
            Some(BuiltinMethod {
                params,
                required,
                return_type,
            })
        };
        let none = |return_type: ConcreteType| sig(Vec::new(), 0, return_type);
        // Plain `integer` (64-bit) answers the methods of every integer.
        let receiver = if receiver.is_integer64() {
            &T::Integer
        } else {
            receiver
        };
        match (receiver, method) {
            (T::Integer, "toString") => none(T::String),
            // `.toInteger()` gives a plain `integer` (64-bit): from
            // `integer:32` it widens, from `integer:64u` it must fit.
            (T::Integer, "toInteger") => none(T::INTEGER),
            (T::IntegerSized { .. }, "toInteger") => none(T::INTEGER),
            (T::Integer, "toNumber") => none(T::Number),
            (T::Integer, "toBoolean") => none(T::Boolean),

            (T::Number, "toString") => none(T::String),
            (T::Number, "toNumber") => none(T::Number),
            // `math.abs(n)` and rounding (`math.round(n)`) are `math.`
            // functions, not methods: numbers have no math methods
            // (method-syntax decision MTH-07).
            (T::Number, "toInteger") => none(T::INTEGER),
            (T::Number, "toBoolean") => none(T::Boolean),

            (T::Boolean, "toString") => none(T::String),

            // Matrix methods (stdlib-reference.md "Matrix Methods"):
            // `inverse` and `determinant` are numeric, so the inverse is
            // always a `matrix<number>`.
            (T::Matrix(_), "rows" | "cols" | "columns") => none(T::Integer),
            (T::Matrix(_), "transpose") => none(receiver.clone()),
            (T::Matrix(_), "determinant") => none(T::Number),
            (T::Matrix(_), "inverse") => none(T::Matrix(Box::new(T::Number))),

            (
                T::String,
                "toString" | "toUpperCase" | "toLowerCase" | "trim" | "trimStart" | "trimEnd"
                | "encodeUrl" | "decodeUrl",
            ) => none(T::String),
            (T::String, "length" | "size") => none(T::Integer),
            (T::String, "toInteger") => none(T::INTEGER),
            (T::String, "toNumber") => none(T::Number),
            (T::String, "toBoolean" | "isEmpty" | "isNotEmpty" | "isBlank") => none(T::Boolean),
            (T::String, "substring") => sig(vec![T::Integer, T::Integer], 2, T::String),
            (T::String, "charAt") => sig(vec![T::Integer], 1, T::String),
            (T::String, "charCodeAt") => sig(vec![T::Integer], 1, T::Integer),
            (T::String, "indexOf" | "lastIndexOf") => {
                sig(vec![T::String, T::Integer], 1, T::Integer)
            }
            (T::String, "contains" | "startsWith" | "endsWith") => {
                sig(vec![T::String], 1, T::Boolean)
            }
            (T::String, "replace" | "replaceAll") => sig(vec![T::String, T::String], 2, T::String),
            (T::String, "concat") => sig(vec![T::String], 1, T::String),
            (T::String, "split") => sig(vec![T::String], 1, T::Array(Box::new(T::String))),
            (T::String, "padStart" | "padEnd") => sig(vec![T::Integer, T::String], 2, T::String),
            (T::String, "repeat") => sig(vec![T::Integer], 1, T::String),
            (T::String, "matches") => sig(vec![T::String], 1, T::Boolean),

            (T::Array(_), "length" | "size") => none(T::Integer),
            (T::Array(element), "add" | "push") => sig(vec![(**element).clone()], 1, T::Undefined),
            (T::Array(element), "insert") => {
                sig(vec![T::Integer, (**element).clone()], 2, T::Undefined)
            }
            (T::Array(element), "set") => {
                sig(vec![T::Integer, (**element).clone()], 2, T::Undefined)
            }
            (T::Array(element), "get") => sig(vec![T::Integer], 1, (**element).clone()),
            // `remove()` without an index takes the element the list's
            // behavior (`.line`, `.pile`) designates.
            (T::Array(element), "remove") => sig(vec![T::Integer], 0, (**element).clone()),
            (T::Array(element), "pop" | "removeLast" | "peek" | "first" | "last") => {
                none((**element).clone())
            }
            (T::Array(element), "contains") => sig(vec![(**element).clone()], 1, T::Boolean),
            (T::Array(element), "indexOf" | "lastIndexOf") => {
                sig(vec![(**element).clone()], 1, T::Integer)
            }
            (T::Array(_), "isEmpty" | "isNotEmpty") => none(T::Boolean),
            (T::Array(_), "toString") => none(T::String),
            (T::Array(_), "reverse" | "sort") => none(receiver.clone()),
            (T::Array(_), "slice") => sig(vec![T::Integer, T::Integer], 2, receiver.clone()),
            (T::Array(_), "concat") => sig(vec![receiver.clone()], 1, receiver.clone()),
            // `words.join(sep)`: a `list<string>` joined into one text
            // (decision MTH-02).
            (T::Array(element), "join") if matches!(**element, T::String) => {
                sig(vec![T::String], 1, T::String)
            }

            (T::Pairs(key, value), "get") => sig(vec![(**key).clone()], 1, (**value).clone()),
            (T::Pairs(key, _), "has") => sig(vec![(**key).clone()], 1, T::Boolean),
            (T::Pairs(key, value), "set") => {
                sig(vec![(**key).clone(), (**value).clone()], 2, T::Undefined)
            }
            (T::Pairs(key, _), "remove") => sig(vec![(**key).clone()], 1, T::Undefined),
            (T::Pairs(_, _), "length" | "len" | "size") => none(T::Integer),
            // The readable text of a collection (as `json.encode` writes it).
            (T::Pairs(_, _) | T::Matrix(_), "toString") => none(T::String),

            _ => None,
        }
    }

    /// The methods every integer, number, string and boolean answers: the
    /// conversions, plus `length()` and `isEmpty()` on text
    /// (syntax/method-syntax.md, stdlib/core.md). Nothing else: a value is
    /// tested for absence with `is none` / `isnt none`, so there is no
    /// `isDefined()`; `isNotEmpty()` is FUNC001 (STD-09); any other method is
    /// SEM022 (#232).
    pub(super) fn is_method_style_utility(receiver: &ConcreteType, method: &str) -> bool {
        let scalar = receiver.is_integer64()
            || matches!(
                receiver,
                ConcreteType::Integer
                    | ConcreteType::Number
                    | ConcreteType::String
                    | ConcreteType::Boolean
            );
        let conversion = matches!(method, "toString" | "toInteger" | "toNumber" | "toBoolean");
        let text_method =
            matches!(receiver, ConcreteType::String) && matches!(method, "isEmpty" | "length");
        scalar && (conversion || text_method)
    }

    /// The methods an `any` value has, with their argument count. Each one
    /// dispatches on the type the value holds at run time; any other method
    /// has no meaning for an unknown value (FUNC001).
    const ANY_METHODS: [(&'static str, usize); 18] = [
        ("typeName", 0),
        ("asInteger", 0),
        ("asNumber", 0),
        ("asString", 0),
        ("asBytes", 0),
        ("asBoolean", 0),
        ("asList", 0),
        ("asPairs", 0),
        ("toString", 0),
        ("toInteger", 0),
        ("toNumber", 0),
        ("toBoolean", 0),
        ("length", 0),
        ("get", 1),
        ("isDefined", 0),
        ("isNotDefined", 0),
        ("isEmpty", 0),
        ("isNotEmpty", 0),
    ];

    /// SEM022 / FUNC002 for a method called on an `any` value.
    pub(super) fn check_any_method_call(
        &mut self,
        method: &str,
        count: usize,
        location: &SourceLocation,
    ) {
        let Some((_, expected)) = Self::ANY_METHODS.iter().find(|(name, _)| *name == method) else {
            let names: Vec<&str> = Self::ANY_METHODS.iter().map(|(name, _)| *name).collect();
            self.errors.push(CompilerError::semantic_error_with_code(
                format!("Method '{}' not found on an `any` value", method),
                Some(format!(
                    "An `any` has {}. Assign the value to a typed variable first, \
                     e.g. `string text = value`, then call `text.{}()`",
                    names.join(", "),
                    method
                )),
                Some(location.clone()),
                "SEM022",
            ));
            return;
        };
        if count != *expected {
            self.errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "'any.{}' expects {} argument(s), got {}",
                    method, expected, count
                ),
                None,
                Some(location.clone()),
                "FUNC002",
            ));
        }
    }

    /// FUNC001 / FUNC002 / SEM001 for a method called on an integer, number,
    /// boolean, string, list or pairs value: the method must exist (in the
    /// signature table, or as a `type.method` built-in registered by the
    /// standard library), and its arguments must match the signature.
    pub(super) fn check_builtin_method_call(
        &mut self,
        receiver: &ConcreteType,
        method: &str,
        arguments: &mut [TastExpression],
        location: &SourceLocation,
    ) {
        let type_name = match receiver {
            ConcreteType::Integer => "integer",
            t if t.is_integer64() => "integer",
            ConcreteType::Number => "number",
            ConcreteType::Boolean => "boolean",
            ConcreteType::String => "string",
            ConcreteType::Array(_) => "list",
            ConcreteType::Pairs(_, _) => "pairs",
            ConcreteType::Matrix(element) => {
                // `determinant` and `inverse` compute with numbers.
                if matches!(method, "determinant" | "inverse")
                    && !(element.is_signed_integer() || matches!(**element, ConcreteType::Number))
                {
                    self.errors.push(CompilerError::semantic_error_with_code(
                        format!(
                            "'{}' needs a matrix of integer or number, not '{}'",
                            method, receiver
                        ),
                        None,
                        Some(location.clone()),
                        "SEM004",
                    ));
                }
                "matrix"
            }
            _ => return,
        };
        let Some(signature) = Self::builtin_method_signature(receiver, method) else {
            // `join` joins a `list<string>` only (`words.join(sep)`).
            let namespace_only = method == "join";
            let registered = !namespace_only
                && (Self::is_method_style_utility(receiver, method)
                    || self
                        .symbol_table
                        .lookup_symbol(&format!("{}.{}", type_name, method))
                        .is_some());
            if !registered {
                let qualified = format!("{}.{}", type_name, method);
                let math_function = (receiver.is_signed_integer()
                    || matches!(receiver, ConcreteType::Number))
                    && matches!(method, "abs" | "round" | "floor" | "ceil");
                let hint = if namespace_only {
                    "`join` joins a `list<string>`: `words.join(sep)`; convert the items to \
                     text first"
                        .to_string()
                } else if math_function {
                    // Numbers have no math methods (decision MTH-07).
                    format!("Use the math function: `math.{}(x)`", method)
                } else if method == "keepBetween" {
                    "Keep a value in a range with `math.max(low, math.min(x, high))`".to_string()
                } else {
                    crate::error::ErrorUtils::legacy_builtin_hint(&qualified).unwrap_or_else(|| {
                        format!(
                            "See the {} methods in the standard library reference",
                            type_name
                        )
                    })
                };
                // FUNC012 (FUN-10): `4.double()` with a top-level function
                // `double` is the same mistake on every receiver.
                let standalone = self.symbol_table.lookup_symbol(method).is_some_and(|id| {
                    !self.symbol_table.is_builtin(id)
                        && self.symbol_table.get_symbol(id).is_some_and(|s| {
                            matches!(
                                s.kind,
                                crate::resolver::symbol_table::SymbolKind::Function { .. }
                            )
                        })
                });
                if standalone {
                    self.errors
                        .push(CompilerError::method_call_on_standalone_function(
                            method,
                            location.clone(),
                        ));
                    return;
                }
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!("Method '{}' not found on a {} value", method, type_name),
                    Some(hint),
                    Some(location.clone()),
                    "SEM022",
                ));
            }
            return;
        };
        let count = arguments.len();
        if count < signature.required || count > signature.params.len() {
            let expected = if signature.required == signature.params.len() {
                signature.required.to_string()
            } else {
                format!("{} to {}", signature.required, signature.params.len())
            };
            self.errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "'{}.{}' expects {} argument(s), got {}",
                    type_name, method, expected, count
                ),
                None,
                Some(location.clone()),
                "FUNC002",
            ));
            return;
        }
        for (index, (param, arg)) in signature
            .params
            .iter()
            .zip(arguments.iter_mut())
            .enumerate()
        {
            let arg_location = Self::argument_location(arg, location);
            let role = AssignRole::Argument {
                function: method.to_string(),
                index: index + 1,
                parameter: None,
            };
            self.require_assignable_as(arg, param, &arg_location, role);
        }
    }

    /// FUNC001: the `list.` namespace has only the functions of
    /// stdlib-reference.md §5 (`list.concat`, `list.range`, `list.fill`,
    /// `list.join`); every other list operation is a method on the list
    /// (`items.add(x)`), which the help names.
    pub(super) fn list_namespace_error(function: &str, location: &SourceLocation) -> CompilerError {
        let method = match function {
            "size" => Some("length"),
            "push" => Some("add"),
            "pop" => Some("removeLast"),
            "length" | "add" | "remove" | "removeLast" | "peek" | "insert" | "get" | "set"
            | "contains" | "indexOf" | "lastIndexOf" | "isEmpty" | "isNotEmpty" | "first"
            | "last" | "reverse" | "sort" | "slice" => Some(function),
            _ => None,
        };
        let help = match method {
            Some(method) => format!(
                "Call it as a method on the list: `items.{method}(...)` instead of \
                 `list.{function}(items, ...)`"
            ),
            None => "The `list.` namespace has only `list.concat`, `list.range`, `list.fill` \
                     and `list.join`; other list operations are methods (`items.add(x)`)"
                .to_string(),
        };
        CompilerError::semantic_error_with_code(
            format!("Function 'list.{}' not found", function),
            Some(help),
            Some(location.clone()),
            "FUNC001",
        )
    }

    /// SEM001: `list.f(items, args…)` is the namespace form of
    /// `items.f(args…)`, so its arguments are checked against the list's
    /// element type the same way (`list.add(numbers, "x")` is an error).
    /// The argument count is checked with the return type.
    pub(super) fn check_list_namespace_arguments(
        &mut self,
        function: &str,
        arguments: &mut [TastExpression],
        location: &SourceLocation,
    ) {
        let Some((items, rest)) = arguments.split_first_mut() else {
            return;
        };
        if !matches!(items.expr_type, ConcreteType::Array(_)) {
            return;
        }
        let Some(signature) = Self::builtin_method_signature(&items.expr_type, function) else {
            return;
        };
        if rest.len() < signature.required || rest.len() > signature.params.len() {
            return;
        }
        for (index, (param, arg)) in signature.params.iter().zip(rest.iter_mut()).enumerate() {
            let arg_location = Self::argument_location(arg, location);
            // Argument 1 is the list itself.
            let role = AssignRole::Argument {
                function: format!("list.{}", function),
                index: index + 2,
                parameter: None,
            };
            self.require_assignable_as(arg, param, &arg_location, role);
        }
    }

    /// A compiler built-in namespace (`string.`, `math.`, `list.`, ...),
    /// whose functions are lowered by name.
    pub(super) fn is_builtin_namespace(name: &str) -> bool {
        [
            "string",
            "math",
            "list",
            "array",
            "compare",
            "file",
            "http",
            "json",
            "input",
            "validator",
        ]
        .iter()
        .any(|ns| name == *ns || name.starts_with(&format!("{}.", ns)))
    }
}
