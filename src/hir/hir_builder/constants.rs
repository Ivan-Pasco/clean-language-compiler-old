//! File constants and their folding, `build:` settings, section order and
//! constant state initializers.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{BinaryOperator, Expression, Program, Statement, Type, UnaryOperator, Value};
use crate::error::CompilerError;

impl HirBuilder {
    /// Work out the file's top-level `constant:` values. Each is fixed at
    /// build time: its value uses only literals, operators and the constants
    /// above it (SEM029 otherwise). A constant holds an `integer`, `number`,
    /// `string` or `boolean`. A read of the constant is replaced by its value.
    pub(super) fn collect_file_constants(
        &mut self,
        program: &Program,
    ) -> Result<(), CompilerError> {
        let sections = program.statements.iter().filter_map(|s| match s {
            Statement::ConstantApplyBlock {
                constants,
                location,
            } => Some((constants, location)),
            _ => None,
        });
        for (constants, location) in sections {
            for constant in constants {
                let location = location.clone();
                let not_fixed = |detail: String| {
                    CompilerError::semantic_error_with_code(
                        format!(
                            "Constant '{}' must be fixed at build time: {}",
                            constant.name, detail
                        ),
                        Some(
                            "A constant's value uses only literals, operators and the constants \
                             above it. Use a state variable or a function for a value known \
                             only when the program runs."
                                .to_string(),
                        ),
                        location.clone(),
                        "SEM029",
                    )
                };
                if self.file_constants.contains_key(&constant.name) {
                    return Err(CompilerError::semantic_error_with_code(
                        format!("Constant '{}' is declared twice", constant.name),
                        None,
                        location,
                        "SEM003",
                    ));
                }
                let value = match self.constant_value(&constant.value) {
                    Ok(value) => value,
                    Err(detail) => return Err(not_fixed(detail)),
                };
                let value = match (&constant.type_, value) {
                    (Type::Integer, v @ Value::Integer(_))
                    | (Type::Number, v @ Value::Number(_))
                    | (Type::String, v @ Value::String(_))
                    | (Type::Boolean, v @ Value::Boolean(_)) => v,
                    (Type::Number, Value::Integer(n)) => Value::Number(n as f64),
                    (Type::Integer | Type::Number | Type::String | Type::Boolean, other) => {
                        return Err(CompilerError::semantic_error_with_code(
                            format!(
                                "Constant '{}' is declared {} but its value is {}",
                                constant.name,
                                constant.type_,
                                Self::constant_value_type(&other)
                            ),
                            None,
                            location,
                            "SEM001",
                        ));
                    }
                    (other, _) => {
                        return Err(not_fixed(format!(
                            "a constant holds an integer, number, string or boolean, not {other}"
                        )))
                    }
                };
                self.file_constants.insert(constant.name.clone(), value);
            }
        }
        Ok(())
    }

    pub(super) fn constant_value_type(value: &Value) -> &'static str {
        match value {
            Value::Integer(_) | Value::UnsignedInteger(_) => "an integer",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Boolean(_) => "a boolean",
            _ => "not a single value",
        }
    }

    /// The build-time value of a constant's expression, or why it has none.
    pub(super) fn constant_value(&self, expression: &Expression) -> Result<Value, String> {
        match expression {
            Expression::Literal(
                value @ (Value::Integer(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Boolean(_)),
            ) => Ok(value.clone()),
            Expression::Variable(name) => self
                .file_constants
                .get(name)
                .cloned()
                .ok_or_else(|| format!("'{name}' is not a constant declared above it")),
            Expression::Unary(UnaryOperator::Negate, operand) => {
                match self.constant_value(operand)? {
                    Value::Integer(n) => n
                        .checked_neg()
                        .map(Value::Integer)
                        .ok_or_else(|| "the value does not fit in an integer".to_string()),
                    Value::Number(n) => Ok(Value::Number(-n)),
                    _ => Err("`-` needs a number".to_string()),
                }
            }
            Expression::Unary(UnaryOperator::Not, operand) => match self.constant_value(operand)? {
                Value::Boolean(b) => Ok(Value::Boolean(!b)),
                _ => Err("`not` needs a boolean".to_string()),
            },
            Expression::Binary(left, operator, right, ..) => {
                let left = self.constant_value(left)?;
                let right = self.constant_value(right)?;
                Self::fold_constant(left, operator, right)
            }
            _ => Err("it is computed when the program runs".to_string()),
        }
    }

    pub(super) fn fold_constant(
        left: Value,
        operator: &BinaryOperator,
        right: Value,
    ) -> Result<Value, String> {
        use BinaryOperator as Op;
        let overflow = || "the value does not fit in an integer".to_string();
        Ok(match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => match operator {
                Op::Add => Value::Integer(a.checked_add(b).ok_or_else(overflow)?),
                Op::Subtract => Value::Integer(a.checked_sub(b).ok_or_else(overflow)?),
                Op::Multiply => Value::Integer(a.checked_mul(b).ok_or_else(overflow)?),
                Op::Divide | Op::Modulo if b == 0 => return Err("it divides by zero".to_string()),
                Op::Divide => Value::Integer(a.checked_div(b).ok_or_else(overflow)?),
                Op::Modulo => Value::Integer(a.checked_rem(b).ok_or_else(overflow)?),
                Op::Power => {
                    let exponent = u32::try_from(b)
                        .map_err(|_| "an integer power needs a whole exponent of 0 or more")?;
                    Value::Integer(a.checked_pow(exponent).ok_or_else(overflow)?)
                }
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                Op::Less => Value::Boolean(a < b),
                Op::Greater => Value::Boolean(a > b),
                Op::LessEqual => Value::Boolean(a <= b),
                Op::GreaterEqual => Value::Boolean(a >= b),
                _ => return Err("the operator does not apply to integers".to_string()),
            },
            (Value::Integer(a), Value::Number(b)) => {
                return Self::fold_constant(Value::Number(a as f64), operator, Value::Number(b))
            }
            (Value::Number(a), Value::Integer(b)) => {
                return Self::fold_constant(Value::Number(a), operator, Value::Number(b as f64))
            }
            (Value::Number(a), Value::Number(b)) => match operator {
                Op::Add => Value::Number(a + b),
                Op::Subtract => Value::Number(a - b),
                Op::Multiply => Value::Number(a * b),
                Op::Divide => Value::Number(a / b),
                Op::Modulo => Value::Number(a % b),
                Op::Power => Value::Number(a.powf(b)),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                Op::Less => Value::Boolean(a < b),
                Op::Greater => Value::Boolean(a > b),
                Op::LessEqual => Value::Boolean(a <= b),
                Op::GreaterEqual => Value::Boolean(a >= b),
                _ => return Err("the operator does not apply to numbers".to_string()),
            },
            (Value::String(a), Value::String(b)) => match operator {
                Op::Add => Value::String(a + &b),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                _ => return Err("the operator does not apply to text".to_string()),
            },
            (Value::Boolean(a), Value::Boolean(b)) => match operator {
                Op::And => Value::Boolean(a && b),
                Op::Or => Value::Boolean(a || b),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                _ => return Err("the operator does not apply to booleans".to_string()),
            },
            _ => return Err("the operator does not apply to these values".to_string()),
        })
    }

    /// SEM003: `name` is declared again in the file that has a constant of
    /// that name. A read of a constant is its value, so the name has one
    /// meaning in the whole file.
    pub(super) fn check_not_constant_name(
        &self,
        name: &str,
        what: &str,
        location: Option<SourceLocation>,
    ) -> Result<(), CompilerError> {
        if !self.file_constants.contains_key(name) {
            return Ok(());
        }
        Err(CompilerError::semantic_error_with_code(
            format!("{what} '{name}' has the name of a constant of this file"),
            Some("Choose another name; the constant keeps its name in the whole file.".to_string()),
            location,
            "SEM003",
        ))
    }

    /// Read the file's `build:` block: whether `stripChecks = true` removes
    /// the `after` and `always` contract checks (decision 2.8, CON-12).
    /// `build:` appears at most once, before `start:`.
    pub(super) fn resolve_build_setting(&self, program: &Program) -> Result<bool, CompilerError> {
        let mut builds = program.statements.iter().filter_map(|s| match s {
            Statement::BuildBlock {
                strip_checks,
                location,
            } => Some((*strip_checks, location)),
            _ => None,
        });
        let first = builds.next();
        if let Some((_, location)) = builds.next() {
            return Err(CompilerError::syntax_error_with_code(
                "A file has at most one `build:` block",
                Some("Merge the settings into the first `build:` block.".to_string()),
                location.clone(),
                "SYN007",
            ));
        }
        let Some((strip_checks, build_location)) = first else {
            return Ok(false);
        };

        if let (Some(start), Some(build)) = (
            program
                .start_function
                .as_ref()
                .and_then(|f| f.location.as_ref()),
            build_location.as_ref(),
        ) {
            if build.file == start.file && build.line > start.line {
                return Err(CompilerError::syntax_error_with_code(
                    "`build:` must appear before `start:`",
                    Some("Move the `build:` block above `start:`.".to_string()),
                    build_location.clone(),
                    "SYN007",
                ));
            }
        }
        Ok(strip_checks)
    }

    /// Validate that the five core program sections appear in the required order:
    /// import → start → state → class → functions.
    ///
    /// Auxiliary items (watch, screen, framework, apply, private) are exempt from
    /// this ordering rule, as defined by foundation/spec/grammar.ebnf §6 "TOP-LEVEL DECLARATIONS".
    ///
    /// Returns `Err` with a descriptive `CompilerError` if a core section appears
    /// before a section that is supposed to precede it.
    pub(super) fn validate_section_order(program: &Program) -> Result<(), CompilerError> {
        /// Numeric rank for the five ordered sections.  Auxiliary sections
        /// return `None` and are skipped during the scan.
        fn section_rank(stmt: &Statement) -> Option<(u8, &'static str, Option<SourceLocation>)> {
            match stmt {
                Statement::Import { location, .. } => Some((0, "import", location.clone())),
                // Auxiliary — exempt from ordering.
                Statement::ScreenBlockStmt { .. } | Statement::FrameworkBlock { .. } => None,
                _ => None,
            }
        }

        let mut highest_rank_seen: i8 = -1;
        let mut highest_name_seen: &'static str = "";

        for stmt in &program.statements {
            if let Some((rank, name, loc)) = section_rank(stmt) {
                if (rank as i8) < highest_rank_seen {
                    // This section appears after a section with a higher rank — violation.
                    let order_str = "import → start → state → class → functions";
                    return Err(CompilerError::syntax_error(
                        format!(
                            "'{name}' section must appear before '{highest_name_seen}' section \
                             (spec requires: {order_str})"
                        ),
                        Some(format!(
                            "Move the '{name}:' block so it appears before '{highest_name_seen}:'"
                        )),
                        loc,
                    ));
                }
                if (rank as i8) > highest_rank_seen {
                    highest_rank_seen = rank as i8;
                    highest_name_seen = name;
                }
            }
        }

        Ok(())
    }

    /// A state initializer the WASM global section can hold directly: a
    /// numeric, boolean or string literal (strings point into the data section).
    pub(super) fn is_constant_state_initializer(init: &Expression) -> bool {
        matches!(init, Expression::Literal(value) if Self::is_constant_state_value(value))
    }

    /// A literal value a WASM global can be initialized with directly.
    pub(crate) fn is_constant_state_value(value: &Value) -> bool {
        matches!(
            value,
            Value::Integer(_) | Value::Number(_) | Value::Boolean(_) | Value::String(_)
        )
    }
}
