//! CLASS010: a contract condition has no side effects.
//!
//! A contract (`before:` / `after:` line, `require` / `ensure`, a class's or
//! a state's `always:` line) states a truth about the program; checking it
//! must not change the program, and stripping it (`stripChecks`) must not
//! change what the program does (decision 2.8, CON-08). A condition that
//! performs I/O — printing, input, files, network, database, the request or
//! session — or changes state — writes a state variable or a field, or
//! changes a list or pairs held in one — directly or through the functions
//! and methods it calls, is an error.

use super::instance_calls::{walk_expr, walk_stmt};
use super::tast::*;
use crate::error::CompilerError;
use crate::resolver::{GlobalSymbolTable, SymbolId, SymbolKind};
use std::collections::{HashMap, HashSet};

/// Namespaces whose functions reach outside the program.
const IO_NAMESPACES: &[&str] = &[
    "file", "fs", "http", "db", "console", "session", "server", "req", "auth", "env", "input",
];

/// Built-in functions that read or write the console.
const IO_FUNCTIONS: &[&str] = &[
    "print",
    "printl",
    "println",
    "input",
    "input_integer",
    "input_number",
    "input_string",
    "input_yesNo",
];

/// Methods that change the list or pairs they are called on.
const MUTATING_METHODS: &[&str] = &[
    "add",
    "push",
    "pop",
    "insert",
    "remove",
    "removeAt",
    "removeLast",
    "clear",
    "set",
    "sort",
    "reverse",
    "__setFlags",
];

/// Every CLASS010 contract condition in `program`.
pub fn check(program: &TastProgram) -> Vec<CompilerError> {
    let analysis = Analysis::new(program);
    let mut errors = Vec::new();
    let mut report = |condition: &TastExpression| {
        if let Some(effect) = analysis.effect_of_expression(condition, &mut HashSet::new()) {
            errors.push(class010(&effect, &condition.location));
        }
    };

    for function in analysis.functions.values() {
        for statement in &function.body.statements {
            if let TastStatement::Require { condition, .. }
            | TastStatement::Ensure { condition, .. } = statement
            {
                report(condition);
            }
        }
    }
    for class in &program.classes {
        for invariant in &class.invariants {
            report(&invariant.condition);
        }
    }
    if let Some(state) = &program.state {
        for rule in &state.rules {
            report(&rule.condition);
        }
    }
    errors
}

fn class010(effect: &str, location: &crate::ast::SourceLocation) -> CompilerError {
    CompilerError::Validation {
        context: Box::new(
            crate::error::ErrorContext::new(
                format!("A contract cannot have side effects: this condition {effect}"),
                Some(
                    "A contract only states what is true. Compute the value before the \
                     function, or check it with `if` and `error(...)` in the code."
                        .to_string(),
                ),
                crate::error::ErrorType::Validation,
                Some(location.clone()),
            )
            .with_severity(crate::error::ErrorSeverity::Error)
            .with_error_code("CLASS010"),
        ),
    }
}

struct Analysis<'a> {
    /// Every function, method and constructor by its symbol.
    functions: HashMap<SymbolId, &'a TastFunction>,
    symbol_table: &'a GlobalSymbolTable,
    state_names: HashSet<&'a str>,
}

impl<'a> Analysis<'a> {
    fn new(program: &'a TastProgram) -> Self {
        let functions = program
            .functions
            .iter()
            .chain(program.start_function.iter())
            .chain(
                program
                    .classes
                    .iter()
                    .flat_map(|c| c.methods.iter().chain(c.constructors.iter())),
            )
            .map(|f| (f.symbol_id, f))
            .collect();
        let state_names = program
            .state
            .iter()
            .flat_map(|s| s.declarations.iter().map(|d| d.name.as_str()))
            .collect();
        Self {
            functions,
            symbol_table: &program.symbol_table,
            state_names,
        }
    }

    /// A description of the first side effect of `expression`, if any.
    fn effect_of_expression(
        &self,
        expression: &TastExpression,
        visiting: &mut HashSet<SymbolId>,
    ) -> Option<String> {
        let mut effect = None;
        walk_expr(expression, &mut |e| {
            if effect.is_none() {
                effect = self.direct_effect(e, visiting);
            }
            true
        });
        effect
    }

    /// The side effect of the call or access `e` itself (not of its parts).
    fn direct_effect(
        &self,
        e: &TastExpression,
        visiting: &mut HashSet<SymbolId>,
    ) -> Option<String> {
        match &e.kind {
            TastExpressionKind::FunctionCall { function, .. } => {
                let TastExpressionKind::Variable { name, symbol_id } = &function.kind else {
                    return None;
                };
                if Self::is_io_name(name) {
                    return Some(format!("calls `{name}`, which performs I/O"));
                }
                self.callee_effect(*symbol_id, name, visiting)
            }
            TastExpressionKind::MethodCall {
                receiver,
                method_name,
                method_symbol,
                ..
            } => {
                if let TastExpressionKind::Variable { name, .. } = &receiver.kind {
                    if IO_NAMESPACES.contains(&name.as_str()) {
                        return Some(format!("calls `{name}.{method_name}`, which performs I/O"));
                    }
                }
                if MUTATING_METHODS.contains(&method_name.as_str()) && self.is_held(receiver) {
                    return Some(format!("calls `{method_name}`, which changes a value"));
                }
                self.callee_effect(*method_symbol, method_name, visiting)
            }
            TastExpressionKind::StaticMethodCall {
                class_name,
                method_name,
                method_symbol,
                ..
            } => {
                if IO_NAMESPACES.contains(&class_name.as_str()) {
                    return Some(format!(
                        "calls `{class_name}.{method_name}`, which performs I/O"
                    ));
                }
                self.callee_effect(*method_symbol, method_name, visiting)
            }
            _ => None,
        }
    }

    fn is_io_name(name: &str) -> bool {
        IO_FUNCTIONS.contains(&name)
            || name.starts_with('_')
            || name
                .split_once('.')
                .is_some_and(|(namespace, _)| IO_NAMESPACES.contains(&namespace))
    }

    /// Whether `e` names a value that outlives the call: a field, a state
    /// variable, or something reached through one.
    fn is_held(&self, e: &TastExpression) -> bool {
        match &e.kind {
            TastExpressionKind::PropertyAccess { .. } => true,
            TastExpressionKind::ArrayAccess { array, .. } => self.is_held(array),
            TastExpressionKind::Variable { name, symbol_id } => {
                name == "this"
                    || self.state_names.contains(name.as_str())
                    || self.symbol_table.get_symbol(*symbol_id).is_some_and(|s| {
                        matches!(
                            s.kind,
                            SymbolKind::StateVariable { .. } | SymbolKind::Field { .. }
                        )
                    })
            }
            _ => false,
        }
    }

    /// The side effect of running the function or method `symbol`.
    fn callee_effect(
        &self,
        symbol: SymbolId,
        name: &str,
        visiting: &mut HashSet<SymbolId>,
    ) -> Option<String> {
        let function = self.functions.get(&symbol)?;
        if !visiting.insert(symbol) {
            return None;
        }
        let inner = self.effect_of_body(&function.body, visiting);
        inner.map(|effect| format!("calls `{name}`, which {}", Self::strip_calls(&effect)))
    }

    /// `calls f, which performs I/O` → `performs I/O` (the innermost reason).
    fn strip_calls(effect: &str) -> &str {
        match effect.rsplit_once(", which ") {
            Some((_, reason)) => reason,
            None => effect,
        }
    }

    /// The first side effect of running `body`.
    fn effect_of_body(&self, body: &TastBlock, visiting: &mut HashSet<SymbolId>) -> Option<String> {
        for statement in &body.statements {
            if let Some(effect) = self.statement_effect(statement, visiting) {
                return Some(effect);
            }
        }
        None
    }

    fn statement_effect(
        &self,
        statement: &TastStatement,
        visiting: &mut HashSet<SymbolId>,
    ) -> Option<String> {
        match statement {
            TastStatement::Print { .. } => return Some("prints".to_string()),
            TastStatement::Assignment { target, .. } if self.is_held(target) => {
                return Some("changes a field or state".to_string())
            }
            TastStatement::Background { .. } | TastStatement::LaterAssignment { .. } => {
                return Some("starts a task".to_string())
            }
            _ => {}
        }
        let mut effect = None;
        walk_stmt(statement, &mut |e| {
            if effect.is_none() {
                effect = self.direct_effect(e, visiting);
            }
            true
        });
        if effect.is_none() {
            effect = self.nested_statement_effect(statement, visiting);
        }
        effect
    }

    /// Prints and writes inside the blocks of `statement`.
    fn nested_statement_effect(
        &self,
        statement: &TastStatement,
        visiting: &mut HashSet<SymbolId>,
    ) -> Option<String> {
        match statement {
            TastStatement::If {
                then_block,
                else_block,
                ..
            } => self.effect_of_body(then_block, visiting).or_else(|| {
                else_block
                    .as_ref()
                    .and_then(|b| self.effect_of_body(b, visiting))
            }),
            TastStatement::For { body, .. } | TastStatement::While { body, .. } => {
                self.effect_of_body(body, visiting)
            }
            _ => None,
        }
    }
}
