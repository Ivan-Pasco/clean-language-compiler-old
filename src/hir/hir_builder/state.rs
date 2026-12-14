//! `state:` blocks, computed values and `watch:` blocks.

use super::*;
use crate::error::CompilerError;

impl HirBuilder {
    /// Convert AST state block to HIR state block
    pub(super) fn build_state_block(
        &mut self,
        state_block: &crate::ast::StateBlock,
    ) -> Result<HirStateBlock, CompilerError> {
        let declarations = state_block
            .declarations
            .iter()
            .map(|decl| self.build_state_declaration(decl))
            .collect::<Result<Vec<_>, _>>()?;

        let computed = state_block
            .computed
            .iter()
            .map(|comp| self.build_computed_declaration(comp))
            .collect::<Result<Vec<_>, _>>()?;

        // The state's `always:` invariants (decision 3.4)
        let rules = if let Some(rules_block) = &state_block.rules {
            rules_block
                .rules
                .iter()
                .map(|rule| -> Result<_, CompilerError> {
                    Ok(crate::ast::SourcedCondition {
                        condition: self.build_expression(&rule.condition)?,
                        text: rule.text.clone(),
                        line: rule.line,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };

        let scope = match state_block.scope {
            crate::ast::StateScope::App => HirStateScope::App,
            crate::ast::StateScope::Screen => HirStateScope::Screen,
        };

        Ok(HirStateBlock {
            declarations,
            computed,
            rules,
            scope,
            location: state_block.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST state declaration to HIR state declaration
    pub(super) fn build_state_declaration(
        &mut self,
        decl: &crate::ast::StateDeclaration,
    ) -> Result<HirStateDeclaration, CompilerError> {
        self.check_not_constant_name(&decl.name, "State variable", decl.location.clone())?;
        let state_type = self.build_type(&decl.type_)?;
        let initializer = self.build_expression(&decl.initializer)?;

        Ok(HirStateDeclaration {
            name: decl.name.clone(),
            state_type,
            initializer,
            is_private: decl.is_private,
            list_behavior: list_behavior_of(&decl.type_),
            location: decl.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST computed declaration to HIR computed declaration
    pub(super) fn build_computed_declaration(
        &mut self,
        comp: &crate::ast::ComputedDeclaration,
    ) -> Result<HirComputedDeclaration, CompilerError> {
        let computed_type = self.build_type(&comp.type_)?;
        let body = self.build_block(&comp.body)?;

        Ok(HirComputedDeclaration {
            name: comp.name.clone(),
            computed_type,
            body,
            location: comp.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST watch block to HIR watch block
    pub(super) fn build_watch_block(
        &mut self,
        watch: &crate::ast::WatchBlock,
    ) -> Result<HirWatchBlock, CompilerError> {
        let body = self.build_block(&watch.body)?;

        Ok(HirWatchBlock {
            targets: watch.targets.clone(),
            body,
            location: watch.location.clone().unwrap_or_default(),
        })
    }

    // =========================================================================
    // String-accumulator-loop rewrite (CMP-SSR-MALLOC-OOM-PAGE-RENDER)
    //
    // Detects:
    //     string acc = ""
    //     while <cond>             // or `for` over a range
    //         …
    //         acc = acc + <expr>   // exactly one self-append, anywhere in body
    //         …
    //
    // and rewrites it to:
    //
    //     integer __sb_N = string_builder_new()
    //     while <cond>
    //         …
    //         __sb_N = string_builder_append(__sb_N, <expr>)
    //         …
    //     string acc = string_builder_finalize(__sb_N)
    //
    // Disqualifiers (any one falls back to the slow path):
    //   - The initializer isn't a literal "" empty string.
    //   - `acc` is read anywhere in the loop body other than as the LHS of the
    //     unique self-append (e.g. `print(acc)`, `acc.length()`, `other = acc`).
    //   - `acc` is written anywhere else in the body.
    //   - The body contains an early `return` (would observe partial state).
    //   - The body contains a `LaterAssignment` or `Background` (suspension
    //     points could observe `acc`).
    //   - The body contains a `break` (would leave the builder unfinalized
    //     in a way that exposes `acc` mid-flight).
    //   - `acc = expr + acc` (prepend) — design is append-only.
    //
    // The rewrite is bottom-up because `build_block` runs this pass at the
    // tail of every recursive call, so nested accumulator loops are
    // rewritten before their enclosing ones.
    // =========================================================================
}
