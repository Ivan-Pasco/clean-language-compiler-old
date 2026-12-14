//! Checking a whole program: its declarations in order, state variables,
//! `tests:` and `watch:` blocks.

use super::TypeInference;
use crate::error::CompilerError;
use crate::resolver::{ResolvedHirProgram, ResolvedHirWatchBlock, SymbolKind};
use crate::typechecker::tast::{
    ConcreteType, TastBlock, TastExpressionKind, TastProgram, TastStatement, TastWatchBlock,
};

impl<'a> TypeInference<'a> {
    /// Register state variables from symbol table in type environment
    pub(super) fn register_state_variables(&mut self) {
        // Scan all symbols in the global scope and register state variables
        let all_symbols: Vec<_> = self.symbol_table.accessible_symbols();
        for symbol_id in all_symbols {
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                if let crate::resolver::SymbolKind::StateVariable { var_type, .. } = &symbol.kind {
                    let concrete_type = self.hir_type_to_concrete(var_type);
                    self.type_env.insert(symbol_id, concrete_type);
                    tracing::trace!(
                        "Registered state variable '{}' (SymbolId {:?}) with type",
                        symbol.name,
                        symbol_id
                    );
                }
            }
        }
    }

    /// Infer types for the entire program
    pub(super) fn infer_program(&mut self, program: &ResolvedHirProgram) -> TastProgram {
        let mut tast_functions = Vec::new();
        let mut tast_classes = Vec::new();

        // First pass: Register all function and class signatures
        for function in &program.functions {
            self.register_function_signature(function);
        }

        // Register start function signature if it exists
        if let Some(start_fn) = &program.start_function {
            self.register_function_signature(start_fn);
        }

        for class in &program.classes {
            self.register_class_signature(class);
        }

        for function in &program.functions {
            if !self.type_parameters_of(&function.parameters).is_empty() {
                self.generic_functions
                    .insert(function.symbol_id, function.clone());
            }
        }

        // Second pass: Infer function bodies. A generic function is checked
        // once with its type parameters opaque; its instances are what runs.
        for function in &program.functions {
            if self.generic_functions.contains_key(&function.symbol_id) {
                self.check_generic_function(function);
                continue;
            }
            match self.infer_function(function) {
                Ok(tast_function) => {
                    tast_functions.push(tast_function);
                }
                Err(error) => {
                    tracing::trace!(
                        "ERROR: Failed to infer function '{}' (SymbolId {:?}): {:?}",
                        function.name,
                        function.symbol_id,
                        error
                    );
                    self.errors.push(error);
                }
            }
        }

        // Third pass: Infer class method bodies
        for class in &program.classes {
            match self.infer_class(class) {
                Ok(tast_class) => {
                    tast_classes.push(tast_class);
                }
                Err(error) => {
                    tracing::trace!(
                        "ERROR: Failed to infer class '{}' (SymbolId {:?}): {:?}",
                        class.name,
                        class.symbol_id,
                        error
                    );
                    self.errors.push(error);
                }
            }
        }

        // Handle start function
        let tast_start_function = if let Some(start_fn) = &program.start_function {
            match self.infer_function(start_fn) {
                Ok(func) => Some(func),
                Err(error) => {
                    self.errors.push(error);
                    None
                }
            }
        } else {
            None
        };

        // Type-check state block if present
        let tast_state = if let Some(ref state_block) = program.state {
            match self.infer_state_block(state_block) {
                Ok(tast_state) => Some(tast_state),
                Err(error) => {
                    self.errors.push(error);
                    None
                }
            }
        } else {
            None
        };

        // Convert external functions (WASM imports)
        let tast_externals: Vec<crate::typechecker::tast::TastExternalFunction> = program
            .externals
            .iter()
            .map(|ext| crate::typechecker::tast::TastExternalFunction {
                name: ext.name.clone(),
                parameters: ext
                    .parameters
                    .iter()
                    .enumerate()
                    .map(|(idx, p)| crate::typechecker::tast::TastParameter {
                        symbol_id: crate::resolver::SymbolId(10000 + idx),
                        name: p.name.clone(),
                        param_type: self.hir_type_to_concrete(&p.param_type),
                        default_value: None,
                        is_variadic: false,
                        location: p.location.clone(),
                    })
                    .collect(),
                return_type: self.hir_type_to_concrete(&ext.return_type),
                module: ext.module.clone(),
                location: ext.location.clone(),
            })
            .collect();

        // Type-check top-level watch blocks.
        //
        // Each watch block's body is treated as a void statement sequence — it
        // does not need to return a value.  We validate that the body statements
        // are type-correct and propagate any errors into the error list so that
        // compilation continues and subsequent errors are also reported.
        let mut tast_watch_blocks: Vec<TastWatchBlock> = Vec::new();
        for watch in &program.watch_blocks {
            match self.infer_watch_block(watch) {
                Ok(tast_watch) => tast_watch_blocks.push(tast_watch),
                Err(error) => {
                    tracing::trace!(
                        targets = ?watch.targets,
                        "ERROR: Failed to infer watch block: {:?}",
                        error
                    );
                    self.errors.push(error);
                }
            }
        }

        // Type-check top-level test blocks.
        //
        // Each test body is a single Return statement that evaluates (lhs == rhs).
        // The body is inferred using the standard block inference path.
        let mut tast_tests: Vec<crate::typechecker::tast::TastTest> = Vec::new();
        for test in &program.tests {
            // A test body returns why it failed, `""` when it passed
            // (TST-06). `current_return_type` still holds the last
            // constructor or method inferred above (a class type, or the
            // method's return type), so set it for each test and clear it
            // afterwards.
            self.current_return_type = Some(ConcreteType::String);
            let inferred = self.infer_block(&test.body);
            self.current_return_type = None;
            match inferred {
                Ok(tast_body) => {
                    self.check_test_expected_type(&tast_body);
                    tast_tests.push(crate::typechecker::tast::TastTest {
                        name: test.name.clone(),
                        body: tast_body,
                        is_endpoint: test.is_endpoint,
                        is_background: false,
                        location: test.location.clone(),
                    });
                }
                Err(error) => {
                    tracing::trace!(
                        name = %test.name,
                        "ERROR: Failed to infer test block: {:?}",
                        error
                    );
                    self.errors.push(error);
                }
            }
        }

        // The instances of the generic functions the program calls.
        tast_functions.extend(self.check_generic_instances());

        TastProgram {
            functions: tast_functions,
            classes: tast_classes,
            start_function: tast_start_function,
            tests: tast_tests,
            state: tast_state,
            watch_blocks: tast_watch_blocks,
            type_env: self.type_env.clone(),
            location: program.location.clone(),
            // NOTE: Pass symbol table through to MIR for dynamic SymbolId resolution
            symbol_table: std::sync::Arc::new(program.symbol_table.clone()),
            externals: tast_externals,
            // Forward the resolver's per-class capability vtable descriptors
            // through to MIR so it can synthesize class-id dispatch tables.
            vtable_descriptors: program.vtable_descriptors.clone(),
        }
    }

    /// SEM001: the expected value of a test has the type of the tested
    /// expression (12-testing.md, Test Syntax Rules 4). The HIR builder
    /// lowers `expr == expected` to `__test_ok = expr == expected`; `==` itself
    /// compares any two types, so the test checks the two sides here. Only
    /// the plain kinds (numbers, strings, booleans) are compared: a number
    /// type matches any other number type.
    pub(super) fn check_test_expected_type(&mut self, body: &TastBlock) {
        fn kind(ty: &ConcreteType) -> Option<&'static str> {
            match ty {
                ConcreteType::Integer
                | ConcreteType::Number
                | ConcreteType::IntegerSized { .. }
                | ConcreteType::NumberSized { .. } => Some("a number"),
                ConcreteType::String => Some("a string"),
                ConcreteType::Boolean => Some("a boolean"),
                _ => None,
            }
        }

        for statement in &body.statements {
            // `if not __test_equal(tested == expected)` (HIR test lowering).
            let TastStatement::If { condition, .. } = statement else {
                continue;
            };
            let TastExpressionKind::UnaryOperation { operand, .. } = &condition.kind else {
                continue;
            };
            let TastExpressionKind::FunctionCall {
                function,
                arguments,
                ..
            } = &operand.kind
            else {
                continue;
            };
            let is_test_comparison = matches!(
                &function.kind,
                TastExpressionKind::Variable { name, .. } if name == crate::ast::TEST_EQUAL
            );
            let [comparison] = arguments.as_slice() else {
                continue;
            };
            let TastExpressionKind::BinaryOperation {
                operator: crate::typechecker::tast::BinaryOperator::Equal,
                left,
                right,
            } = &comparison.kind
            else {
                continue;
            };
            if !is_test_comparison {
                continue;
            }
            if let (Some(tested), Some(expected)) = (kind(&left.expr_type), kind(&right.expr_type))
            {
                if tested != expected {
                    self.errors.push(CompilerError::type_error(
                        format!(
                            "The expected value of a test must have the type of the tested expression: the expression is {} ({}), the expected value is {} ({})",
                            left.expr_type, tested, right.expr_type, expected
                        ),
                        Some(
                            "Write the expected value with the type the expression returns"
                                .to_string(),
                        ),
                        Some(right.location.clone()),
                    ));
                }
            }
        }
    }

    /// Type-check a watch block's body.
    ///
    /// Watch blocks do not have an expected return type — their body is purely
    /// for side effects.  This function infers each statement in the body and
    /// reports type errors, but does not require a `return` statement.
    pub(super) fn infer_watch_block(
        &mut self,
        watch: &ResolvedHirWatchBlock,
    ) -> Result<TastWatchBlock, CompilerError> {
        // SCOPE004: Watch block target must reference a state variable.
        // spec/semantic-rules.md SCOPE004: "Watch block target identifiers must reference
        // variables declared in a `state:` block."
        for (target_name, &symbol_id) in watch.targets.iter().zip(watch.target_symbol_ids.iter()) {
            match self.symbol_table.get_symbol(symbol_id) {
                None => {
                    self.errors.push(CompilerError::Validation {
                        context: Box::new(
                            crate::error::ErrorContext::new(
                                format!("Watch target '{}' is not defined", target_name),
                                Some(
                                    "Watch targets must reference declared state variables"
                                        .to_string(),
                                ),
                                crate::error::ErrorType::Validation,
                                Some(watch.location.clone()),
                            )
                            .with_severity(crate::error::ErrorSeverity::Error)
                            .with_error_code("SCOPE004"),
                        ),
                    });
                }
                Some(symbol) => {
                    if !matches!(symbol.kind, SymbolKind::StateVariable { .. }) {
                        self.errors.push(CompilerError::Validation {
                            context: Box::new(
                                crate::error::ErrorContext::new(
                                    format!(
                                        "Watch target '{}' does not reference a state variable",
                                        target_name
                                    ),
                                    Some(
                                        "Only variables declared in a state: block can be watched"
                                            .to_string(),
                                    ),
                                    crate::error::ErrorType::Validation,
                                    Some(watch.location.clone()),
                                )
                                .with_severity(crate::error::ErrorSeverity::Error)
                                .with_error_code("SCOPE004"),
                            ),
                        });
                    }
                }
            }
        }

        let tast_body = self.infer_block(&watch.body)?;

        Ok(TastWatchBlock {
            targets: watch.targets.clone(),
            body: tast_body,
            location: watch.location.clone(),
        })
    }
}
