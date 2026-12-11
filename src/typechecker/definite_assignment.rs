//! SCOPE006: a variable declared without a value is read where some path
//! has not set it (decision 1.5, gap STM-01).
//!
//! `string label` declares a variable with no value. The checker follows
//! every path from the declaration: a read is allowed only where every path
//! to it has assigned the variable. An `if` sets a variable when both
//! branches set it (a branch that ends in `return`, `break`, `continue` or
//! `error(...)` does not reach the code after it); a loop body may run zero
//! times, so what it sets counts inside the body only.

use super::tast::*;
use crate::error::CompilerError;
use crate::resolver::SymbolId;
use std::collections::{HashMap, HashSet};

/// Every SCOPE006 read in `program`.
pub fn check(program: &TastProgram) -> Vec<CompilerError> {
    let mut checker = Checker::default();
    let bodies = program
        .functions
        .iter()
        .chain(program.start_function.iter())
        .chain(
            program
                .classes
                .iter()
                .flat_map(|c| c.methods.iter().chain(c.constructors.iter())),
        )
        .map(|f| &f.body)
        .chain(program.tests.iter().map(|t| &t.body))
        .chain(program.watch_blocks.iter().map(|w| &w.body))
        .chain(
            program
                .state
                .iter()
                .flat_map(|s| s.computed.iter().map(|c| &c.body)),
        );
    for body in bodies {
        checker.unset.clear();
        let mut set = Assigned::Some(HashSet::new());
        checker.block(body, &mut set);
    }
    checker.errors
}

/// The variables set on every path to a point; `All` where no path reaches
/// it (after `return`).
#[derive(Clone, Debug)]
enum Assigned {
    All,
    Some(HashSet<SymbolId>),
}

impl Assigned {
    fn contains(&self, id: &SymbolId) -> bool {
        match self {
            Assigned::All => true,
            Assigned::Some(set) => set.contains(id),
        }
    }

    fn insert(&mut self, id: SymbolId) {
        if let Assigned::Some(set) = self {
            set.insert(id);
        }
    }

    /// The variables set on both paths.
    fn meet(&self, other: &Assigned) -> Assigned {
        match (self, other) {
            (Assigned::All, x) | (x, Assigned::All) => x.clone(),
            (Assigned::Some(a), Assigned::Some(b)) => {
                Assigned::Some(a.intersection(b).copied().collect())
            }
        }
    }
}

#[derive(Default)]
struct Checker {
    /// Variables declared without a value, by symbol, with their names.
    unset: HashMap<SymbolId, String>,
    /// Variables already reported (one report each).
    reported: HashSet<SymbolId>,
    errors: Vec<CompilerError>,
    /// The states at the `break`s of the loops being checked, innermost last.
    breaks: Vec<Assigned>,
}

impl Checker {
    fn block(&mut self, block: &TastBlock, set: &mut Assigned) {
        for statement in &block.statements {
            self.statement(statement, set);
        }
    }

    fn statement(&mut self, statement: &TastStatement, set: &mut Assigned) {
        match statement {
            TastStatement::VariableDeclaration {
                symbol_id,
                name,
                initializer,
                ..
            } => match initializer {
                Some(value) => {
                    self.expression(value, set);
                    set.insert(*symbol_id);
                }
                None => {
                    // Compiler-made names (`__...`) are set by the code that
                    // made them.
                    if name.starts_with("__") {
                        set.insert(*symbol_id);
                    } else {
                        self.unset.insert(*symbol_id, name.clone());
                        if let Assigned::Some(s) = set {
                            s.remove(symbol_id);
                        }
                    }
                }
            },
            TastStatement::Assignment { target, value, .. } => {
                self.expression(value, set);
                match &target.kind {
                    TastExpressionKind::Variable { symbol_id, .. } => set.insert(*symbol_id),
                    // `x[i] = v`, `x.f = v` read `x`.
                    _ => self.expression(target, set),
                }
            }
            TastStatement::LaterAssignment {
                symbol_id,
                expression,
                ..
            } => {
                self.expression(expression, set);
                set.insert(*symbol_id);
            }
            TastStatement::Expression { expression, .. } => {
                self.expression(expression, set);
                if is_error_call(expression) {
                    *set = Assigned::All;
                }
            }
            TastStatement::Print { expression, .. } => self.expression(expression, set),
            TastStatement::Background {
                expression,
                handler,
                ..
            } => {
                self.expression(expression, set);
                // The handler runs in the task: what it sets is not set here.
                if let Some(handler) = handler {
                    self.block(handler, &mut set.clone());
                }
            }
            TastStatement::Require { condition, .. } | TastStatement::Ensure { condition, .. } => {
                self.expression(condition, set)
            }
            TastStatement::Return { value, .. } => {
                if let Some(value) = value {
                    self.expression(value, set);
                }
                *set = Assigned::All;
            }
            TastStatement::Break { .. } => {
                if let Some(breaks) = self.breaks.last_mut() {
                    *breaks = breaks.meet(set);
                }
                *set = Assigned::All;
            }
            TastStatement::Continue { .. } => *set = Assigned::All,
            TastStatement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expression(condition, set);
                let mut then_set = set.clone();
                self.block(then_block, &mut then_set);
                let mut else_set = set.clone();
                if let Some(block) = else_block {
                    self.block(block, &mut else_set);
                }
                *set = then_set.meet(&else_set);
            }
            TastStatement::While {
                condition, body, ..
            } => {
                self.expression(condition, set);
                let forever = matches!(
                    condition.kind,
                    TastExpressionKind::Literal {
                        value: TastLiteral::Boolean(true)
                    }
                );
                self.breaks.push(Assigned::All);
                let mut body_set = set.clone();
                self.block(body, &mut body_set);
                let at_breaks = self.breaks.pop().unwrap_or(Assigned::All);
                // `while true` ends only at a `break`; any other loop may
                // also end before its first pass.
                if forever {
                    *set = at_breaks;
                }
            }
            TastStatement::For { iterable, body, .. } => {
                self.expression(iterable, set);
                self.breaks.push(Assigned::All);
                let mut body_set = set.clone();
                self.block(body, &mut body_set);
                self.breaks.pop();
            }
        }
    }

    fn expression(&mut self, expression: &TastExpression, set: &Assigned) {
        let mut reads = Vec::new();
        super::instance_calls::walk_expr(expression, &mut |e| {
            if let TastExpressionKind::Variable { symbol_id, .. } = &e.kind {
                reads.push((*symbol_id, e.location.clone()));
            }
            true
        });
        for (symbol_id, location) in reads {
            let Some(name) = self.unset.get(&symbol_id) else {
                continue;
            };
            if set.contains(&symbol_id) || !self.reported.insert(symbol_id) {
                continue;
            }
            self.errors.push(CompilerError::Validation {
                context: Box::new(
                    crate::error::ErrorContext::new(
                        format!("`{name}` may be read here before it is set"),
                        Some(format!(
                            "`{name}` is declared without a value: give the declaration a \
                             value, or set `{name}` on every path before this read"
                        )),
                        crate::error::ErrorType::Validation,
                        Some(location),
                    )
                    .with_severity(crate::error::ErrorSeverity::Error)
                    .with_error_code("SCOPE006"),
                ),
            });
        }
    }
}

/// `error(...)` as a statement: it raises, so no path goes on after it.
fn is_error_call(expression: &TastExpression) -> bool {
    matches!(
        &expression.kind,
        TastExpressionKind::FunctionCall { function, .. }
            if matches!(
                &function.kind,
                TastExpressionKind::Variable { name, .. }
                    if matches!(name.as_str(), "error" | "__err_raise" | "__err_raise_value")
            )
    )
}
