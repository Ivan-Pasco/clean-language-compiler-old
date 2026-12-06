//! MIR Optimization Passes
//!
//! This module implements optimization passes for MIR code, including:
//! - Dead code elimination
//! - Constant folding and propagation
//! - Control flow simplification

use crate::error::CompilerError;
use crate::mir::mir_types::{
    BasicBlockId, MirBinaryOp, MirConstant, MirFunction, MirOperand, MirOperation, MirProgram,
    MirTerminator, MirUnaryOp, ValueId,
};
use crate::mir::MirConfig;
use std::collections::{HashMap, HashSet};

/// MIR optimizer that applies optimization passes
#[derive(Debug)]
pub struct MirOptimizer {
    /// Configuration for optimization passes
    config: MirConfig,

    /// Available optimization passes
    passes: Vec<Box<dyn OptimizationPass>>,
}

/// Trait for optimization passes
pub trait OptimizationPass: std::fmt::Debug {
    /// Apply this optimization pass to a function
    fn optimize_function(&mut self, function: &mut MirFunction)
        -> Result<PassStats, CompilerError>;

    /// Apply this optimization pass to the entire program
    fn optimize_program(&mut self, program: &mut MirProgram) -> Result<PassStats, CompilerError> {
        let mut total_stats = PassStats::default();

        for function in program.functions.values_mut() {
            let stats = self.optimize_function(function)?;
            total_stats.merge(stats);
        }

        Ok(total_stats)
    }

    /// Check if this pass is enabled in the given configuration
    fn is_enabled(&self, config: &MirConfig) -> bool;
}

/// Statistics for a single optimization pass
#[derive(Debug, Default, Clone)]
pub struct PassStats {
    pub instructions_eliminated: usize,
    pub blocks_eliminated: usize,
    pub constants_folded: usize,
}

impl PassStats {
    /// Merge another PassStats into this one
    pub fn merge(&mut self, other: PassStats) {
        self.instructions_eliminated += other.instructions_eliminated;
        self.blocks_eliminated += other.blocks_eliminated;
        self.constants_folded += other.constants_folded;
    }
}

impl MirOptimizer {
    /// Create a new MIR optimizer with default passes
    pub fn new() -> Self {
        let passes: Vec<Box<dyn OptimizationPass>> = vec![
            Box::new(ConstantFoldingPass::new()),
            Box::new(DeadCodeEliminationPass::new()),
            Box::new(ControlFlowSimplificationPass::new()),
        ];

        Self {
            config: MirConfig::default(),
            passes,
        }
    }

    /// Create a new MIR optimizer with custom configuration
    pub fn with_config(config: &MirConfig) -> Self {
        let mut optimizer = Self::new();
        optimizer.config = config.clone();
        optimizer
    }

    /// Optimize a MIR program, re-running the enabled passes until nothing
    /// changes or the per-level iteration limit is reached.
    pub fn optimize(&mut self, mut program: MirProgram) -> Result<MirProgram, Vec<CompilerError>> {
        let max_iterations = match self.config.opt_level {
            0 => 0,
            1 => 1,
            2 => 3,
            3 => 5,
            _ => 3,
        };

        for _iteration in 0..max_iterations {
            let mut changed = false;

            for pass in &mut self.passes {
                if !pass.is_enabled(&self.config) {
                    continue;
                }

                let stats = pass.optimize_program(&mut program).map_err(|e| vec![e])?;
                if stats.instructions_eliminated > 0
                    || stats.blocks_eliminated > 0
                    || stats.constants_folded > 0
                {
                    changed = true;
                }
            }

            // If no changes were made, we've reached convergence
            if !changed {
                break;
            }
        }

        Ok(program)
    }
}

/// Constant folding optimization pass
#[derive(Debug)]
pub struct ConstantFoldingPass {
    /// Constants discovered during analysis
    constant_values: HashMap<ValueId, MirConstant>,
    /// Values that have multiple definitions (cannot be treated as constants)
    multi_def_values: HashSet<ValueId>,
}

impl Default for ConstantFoldingPass {
    fn default() -> Self {
        Self::new()
    }
}

impl ConstantFoldingPass {
    pub fn new() -> Self {
        Self {
            constant_values: HashMap::new(),
            multi_def_values: HashSet::new(),
        }
    }

    /// Find all values that are assigned in multiple places (loop variables, phi values)
    /// These cannot be safely constant-folded.
    fn find_multi_def_values(&mut self, function: &MirFunction) {
        let mut def_counts: HashMap<ValueId, usize> = HashMap::new();

        // Count definitions for each value across all blocks
        for block in function.blocks.values() {
            for instruction in &block.instructions {
                if let Some(dest) = instruction.dest {
                    *def_counts.entry(dest).or_insert(0) += 1;
                }
            }
        }

        // Mark values with multiple definitions
        self.multi_def_values.clear();
        for (value_id, count) in def_counts {
            if count > 1 {
                self.multi_def_values.insert(value_id);
            }
        }
    }

    /// Try to fold a binary operation with constant operands.
    ///
    /// The folded result must be exactly what the unoptimized WASM computes:
    /// `MirConstant::Integer` is an `i32` at runtime (`i32.add`, `i32.div_s`, ...
    /// with two's-complement wrapping), `MirConstant::Integer64` is an `i64`, and
    /// floats compare with IEEE-754 equality (`f64.eq`). Operations that raise
    /// or trap at runtime (integer division or remainder by zero, `MIN / -1`,
    /// an overflowing `+`, `-`, `*`) are left unfolded so that still happens.
    fn try_fold_binary_op(
        &self,
        op: &MirBinaryOp,
        left: &MirConstant,
        right: &MirConstant,
    ) -> Option<MirConstant> {
        match (left, right) {
            (MirConstant::Integer(a), MirConstant::Integer(b)) => {
                // Integer payloads are narrowed to i32 by `load_constant`.
                let (a, b) = (*a as i32, *b as i32);
                let int = |v: i32| Some(MirConstant::Integer(i64::from(v)));
                match op {
                    MirBinaryOp::Add => int(a.wrapping_add(b)),
                    MirBinaryOp::Sub => int(a.wrapping_sub(b)),
                    MirBinaryOp::Mul => int(a.wrapping_mul(b)),
                    // An overflow raises at run time: left unfolded.
                    MirBinaryOp::CheckedAdd => a.checked_add(b).and_then(int),
                    MirBinaryOp::CheckedSub => a.checked_sub(b).and_then(int),
                    MirBinaryOp::CheckedMul => a.checked_mul(b).and_then(int),
                    // `i32.div_s` traps on b == 0 and on MIN / -1.
                    MirBinaryOp::Div => a.checked_div(b).and_then(int),
                    // `i32.rem_s` traps on b == 0; MIN % -1 is 0.
                    MirBinaryOp::Rem if b != 0 => int(a.wrapping_rem(b)),
                    MirBinaryOp::Eq => Some(MirConstant::Boolean(a == b)),
                    MirBinaryOp::Ne => Some(MirConstant::Boolean(a != b)),
                    MirBinaryOp::Lt => Some(MirConstant::Boolean(a < b)),
                    MirBinaryOp::Le => Some(MirConstant::Boolean(a <= b)),
                    MirBinaryOp::Gt => Some(MirConstant::Boolean(a > b)),
                    MirBinaryOp::Ge => Some(MirConstant::Boolean(a >= b)),
                    _ => None,
                }
            }
            (MirConstant::Integer64(a), MirConstant::Integer64(b)) => {
                let (a, b) = (*a, *b);
                let int = |v: i64| Some(MirConstant::Integer64(v));
                match op {
                    MirBinaryOp::Add => int(a.wrapping_add(b)),
                    MirBinaryOp::Sub => int(a.wrapping_sub(b)),
                    MirBinaryOp::Mul => int(a.wrapping_mul(b)),
                    MirBinaryOp::CheckedAdd => a.checked_add(b).and_then(int),
                    MirBinaryOp::CheckedSub => a.checked_sub(b).and_then(int),
                    MirBinaryOp::CheckedMul => a.checked_mul(b).and_then(int),
                    MirBinaryOp::Div => a.checked_div(b).and_then(int),
                    MirBinaryOp::Rem if b != 0 => int(a.wrapping_rem(b)),
                    MirBinaryOp::Eq => Some(MirConstant::Boolean(a == b)),
                    MirBinaryOp::Ne => Some(MirConstant::Boolean(a != b)),
                    MirBinaryOp::Lt => Some(MirConstant::Boolean(a < b)),
                    MirBinaryOp::Le => Some(MirConstant::Boolean(a <= b)),
                    MirBinaryOp::Gt => Some(MirConstant::Boolean(a > b)),
                    MirBinaryOp::Ge => Some(MirConstant::Boolean(a >= b)),
                    _ => None,
                }
            }
            (MirConstant::Float(a), MirConstant::Float(b)) => match op {
                MirBinaryOp::Add | MirBinaryOp::CheckedAdd => Some(MirConstant::Float(a + b)),
                MirBinaryOp::Sub | MirBinaryOp::CheckedSub => Some(MirConstant::Float(a - b)),
                MirBinaryOp::Mul | MirBinaryOp::CheckedMul => Some(MirConstant::Float(a * b)),
                MirBinaryOp::Div if *b != 0.0 => Some(MirConstant::Float(a / b)),
                MirBinaryOp::Eq => Some(MirConstant::Boolean(a == b)),
                MirBinaryOp::Ne => Some(MirConstant::Boolean(a != b)),
                MirBinaryOp::Lt => Some(MirConstant::Boolean(a < b)),
                MirBinaryOp::Le => Some(MirConstant::Boolean(a <= b)),
                MirBinaryOp::Gt => Some(MirConstant::Boolean(a > b)),
                MirBinaryOp::Ge => Some(MirConstant::Boolean(a >= b)),
                _ => None,
            },
            (MirConstant::Boolean(a), MirConstant::Boolean(b)) => match op {
                MirBinaryOp::And => Some(MirConstant::Boolean(*a && *b)),
                MirBinaryOp::Or => Some(MirConstant::Boolean(*a || *b)),
                MirBinaryOp::Eq => Some(MirConstant::Boolean(a == b)),
                MirBinaryOp::Ne => Some(MirConstant::Boolean(a != b)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Try to fold a unary operation with constant operand (same runtime-exact
    /// rules as `try_fold_binary_op`).
    fn try_fold_unary_op(&self, op: &MirUnaryOp, operand: &MirConstant) -> Option<MirConstant> {
        match (op, operand) {
            // `-MIN` raises "integer overflow" at run time: left unfolded.
            (MirUnaryOp::Neg, MirConstant::Integer(i)) => (*i as i32)
                .checked_neg()
                .map(|n| MirConstant::Integer(i64::from(n))),
            (MirUnaryOp::Neg, MirConstant::Float(f)) => Some(MirConstant::Float(-f)),
            (MirUnaryOp::Not, MirConstant::Boolean(b)) => Some(MirConstant::Boolean(!b)),
            _ => None,
        }
    }
}

impl OptimizationPass for ConstantFoldingPass {
    fn optimize_function(
        &mut self,
        function: &mut MirFunction,
    ) -> Result<PassStats, CompilerError> {
        let mut stats = PassStats::default();
        self.constant_values.clear();

        // NOTE: First, find all values that have multiple definitions
        // (e.g., loop variables). These cannot be safely constant-folded because
        // their value changes at runtime.
        self.find_multi_def_values(function);

        // Arithmetic on `integer:32u` / `integer:64u` values is unsigned;
        // the folding rules below are signed, so it is left to run time.
        let unsigned_values: std::collections::HashSet<ValueId> = function
            .locals
            .iter()
            .filter(|(_, local)| {
                matches!(
                    local.local_type,
                    crate::mir::MirType::U32 | crate::mir::MirType::U64
                )
            })
            .map(|(id, _)| *id)
            .collect();
        let involves_unsigned = |dest: Option<ValueId>, operands: &[&MirOperand]| {
            dest.is_some_and(|d| unsigned_values.contains(&d))
                || operands
                    .iter()
                    .any(|o| matches!(o, MirOperand::Value(id) if unsigned_values.contains(id)))
        };

        // Track constants through the function
        for block in function.blocks.values_mut() {
            for instruction in block.instructions.iter_mut() {
                match &mut instruction.operation {
                    MirOperation::Copy {
                        source: MirOperand::Constant(constant),
                    } => {
                        // Track this constant value, but only if it's a single-def value
                        if let Some(dest) = instruction.dest {
                            // CRITICAL: Don't track constants for values with multiple definitions
                            if !self.multi_def_values.contains(&dest) {
                                self.constant_values.insert(dest, constant.clone());
                            }
                        }
                    }

                    MirOperation::BinaryOp { left, right, .. }
                        if involves_unsigned(instruction.dest, &[left, right]) => {}
                    MirOperation::UnaryOp { operand, .. }
                        if involves_unsigned(instruction.dest, &[operand]) => {}
                    MirOperation::BinaryOp { op, left, right } => {
                        // Try to resolve operands to constants
                        // CRITICAL: Only look up constants for single-def values
                        let left_const = match left {
                            MirOperand::Constant(c) => Some(c.clone()),
                            MirOperand::Value(id) if !self.multi_def_values.contains(id) => {
                                self.constant_values.get(id).cloned()
                            }
                            _ => None,
                        };

                        let right_const = match right {
                            MirOperand::Constant(c) => Some(c.clone()),
                            MirOperand::Value(id) if !self.multi_def_values.contains(id) => {
                                self.constant_values.get(id).cloned()
                            }
                            _ => None,
                        };

                        // Try to fold if both operands are constants
                        if let (Some(left_val), Some(right_val)) = (left_const, right_const) {
                            if let Some(result) = self.try_fold_binary_op(op, &left_val, &right_val)
                            {
                                // Replace with constant assignment
                                instruction.operation = MirOperation::Copy {
                                    source: MirOperand::Constant(result.clone()),
                                };

                                // Track the result constant (if it's a single-def)
                                if let Some(dest) = instruction.dest {
                                    if !self.multi_def_values.contains(&dest) {
                                        self.constant_values.insert(dest, result);
                                    }
                                }

                                stats.constants_folded += 1;
                            }
                        }
                    }

                    MirOperation::UnaryOp { op, operand } => {
                        // Try to resolve operand to constant
                        // CRITICAL: Only look up constants for single-def values
                        let operand_const = match operand {
                            MirOperand::Constant(c) => Some(c.clone()),
                            MirOperand::Value(id) if !self.multi_def_values.contains(id) => {
                                self.constant_values.get(id).cloned()
                            }
                            _ => None,
                        };

                        // Try to fold if operand is constant
                        if let Some(operand_val) = operand_const {
                            if let Some(result) = self.try_fold_unary_op(op, &operand_val) {
                                // Replace with constant assignment
                                instruction.operation = MirOperation::Copy {
                                    source: MirOperand::Constant(result.clone()),
                                };

                                // Track the result constant (if it's a single-def)
                                if let Some(dest) = instruction.dest {
                                    if !self.multi_def_values.contains(&dest) {
                                        self.constant_values.insert(dest, result);
                                    }
                                }

                                stats.constants_folded += 1;
                            }
                        }
                    }

                    _ => {}
                }
            }
        }

        Ok(stats)
    }

    fn is_enabled(&self, config: &MirConfig) -> bool {
        config.constant_folding
    }
}

/// Dead code elimination optimization pass
#[derive(Debug)]
pub struct DeadCodeEliminationPass {
    /// Values that are used (live)
    live_values: HashSet<ValueId>,
}

impl Default for DeadCodeEliminationPass {
    fn default() -> Self {
        Self::new()
    }
}

impl DeadCodeEliminationPass {
    pub fn new() -> Self {
        Self {
            live_values: HashSet::new(),
        }
    }

    /// Mark a value as live and recursively mark its dependencies.
    ///
    /// The MIR is NOT in SSA form — a single ValueId can be the destination
    /// of multiple instructions (e.g. `c = json.get(...)` re-assigned in a
    /// loop body, plus the initial `string c = ...` declaration). Every
    /// defining instruction's operands must be marked live, not just the
    /// first one encountered. Stopping at the first match (the old
    /// `break`) silently dropped operand-liveness from every subsequent
    /// re-definition; downstream the codegen would emit a `local.get` on a
    /// local that was never written to, surfacing as garbage `c` values
    /// (CMP-SSR-MALLOC-OOM-PAGE-RENDER).
    fn mark_live(&mut self, value_id: ValueId, function: &MirFunction) {
        if self.live_values.contains(&value_id) {
            return; // Already marked
        }

        self.live_values.insert(value_id);

        // Find every instruction that defines this value and mark its operands as live.
        for block in function.blocks.values() {
            for instruction in &block.instructions {
                if instruction.dest == Some(value_id) {
                    self.mark_operands_live(&instruction.operation, function);
                }
            }
        }
    }

    /// Mark operands of an operation as live
    fn mark_operands_live(&mut self, operation: &MirOperation, function: &MirFunction) {
        match operation {
            MirOperation::Copy { source } => {
                self.mark_operand_live(source, function);
            }
            MirOperation::BinaryOp { left, right, .. } => {
                self.mark_operand_live(left, function);
                self.mark_operand_live(right, function);
            }
            MirOperation::UnaryOp { operand, .. } => {
                self.mark_operand_live(operand, function);
            }
            MirOperation::Cast { value, .. } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::Call {
                function: func,
                arguments,
            } => {
                self.mark_operand_live(func, function);
                for arg in arguments {
                    self.mark_operand_live(arg, function);
                }
            }
            MirOperation::CallVirtual { arguments, .. } => {
                for arg in arguments {
                    self.mark_operand_live(arg, function);
                }
            }
            MirOperation::CallCapability {
                receiver,
                arguments,
                ..
            } => {
                self.mark_operand_live(receiver, function);
                for arg in arguments {
                    self.mark_operand_live(arg, function);
                }
            }
            MirOperation::Load { source } => {
                self.mark_operand_live(source, function);
            }
            MirOperation::GetElementPtr { base, indices, .. } => {
                self.mark_operand_live(base, function);
                for index in indices {
                    self.mark_operand_live(index, function);
                }
            }
            MirOperation::Alloca { size, .. } => {
                self.mark_operand_live(size, function);
            }
            MirOperation::Phi { incoming } => {
                for (_block, operand) in incoming {
                    self.mark_operand_live(operand, function);
                }
            }
            MirOperation::AsyncAssign { source } => {
                self.mark_operand_live(source, function);
            }
            MirOperation::BoxAny { value, .. } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::ErrorCheck { .. } => {}
            MirOperation::AnyToString { value } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::UnboxAnyToI32 { value } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::UnboxAnyToI64 { value } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::UnboxAnyToF64 { value } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::UnboxAnyToBoolean { value } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::OptionalConvert { value, .. } => {
                self.mark_operand_live(value, function);
            }
            MirOperation::Store { destination, value } => {
                self.mark_operand_live(destination, function);
                self.mark_operand_live(value, function);
            }
            MirOperation::Select {
                condition,
                true_value,
                false_value,
            } => {
                self.mark_operand_live(condition, function);
                self.mark_operand_live(true_value, function);
                self.mark_operand_live(false_value, function);
            }
            MirOperation::AnyGetField { object, key } => {
                self.mark_operand_live(object, function);
                self.mark_operand_live(key, function);
            }
            MirOperation::AnyGetIndex { array, index } => {
                self.mark_operand_live(array, function);
                self.mark_operand_live(index, function);
            }
            MirOperation::GlobalLoad { .. } => {
                // GlobalLoad reads from a WASM global - no operands to mark live
            }
            MirOperation::GlobalStore { value, .. } => {
                // Mark the value being stored to the global as live
                self.mark_operand_live(value, function);
            }
            MirOperation::LogicalShortCircuit {
                lhs,
                rhs_instructions,
                rhs_value,
                ..
            } => {
                // Both the lhs and the rhs value are live; rhs_instructions
                // produce the rhs_value via Copy/Call chains whose own
                // operands must also remain live. Recurse the same way
                // the per-instruction walker does for ordinary blocks.
                self.mark_operand_live(lhs, function);
                self.mark_operand_live(rhs_value, function);
                for instr in rhs_instructions {
                    self.mark_operands_live(&instr.operation, function);
                    if let Some(dest) = instr.dest {
                        self.mark_live(dest, function);
                    }
                }
            }
        }
    }

    /// Mark a single operand as live
    fn mark_operand_live(&mut self, operand: &MirOperand, function: &MirFunction) {
        if let MirOperand::Value(value_id) = operand {
            self.mark_live(*value_id, function);
        }
    }
}

impl OptimizationPass for DeadCodeEliminationPass {
    fn optimize_function(
        &mut self,
        function: &mut MirFunction,
    ) -> Result<PassStats, CompilerError> {
        let mut stats = PassStats::default();
        self.live_values.clear();

        // Step 1: Mark all side-effect instructions and their dependencies as live
        for block in function.blocks.values() {
            // Terminators are always live
            match &block.terminator {
                MirTerminator::Return {
                    value: Some(operand),
                } => {
                    self.mark_operand_live(operand, function);
                }
                MirTerminator::Branch { condition, .. } => {
                    self.mark_operand_live(condition, function);
                }
                _ => {}
            }

            // Instructions with side effects are live, with everything they read.
            for instruction in &block.instructions {
                if has_side_effects(&instruction.operation) {
                    if let Some(dest_id) = instruction.dest {
                        self.mark_live(dest_id, function);
                    }
                    self.mark_operands_live(&instruction.operation, function);
                }
            }
        }

        // Step 2: Remove dead instructions
        for block in function.blocks.values_mut() {
            let original_len = block.instructions.len();

            block.instructions.retain(|instruction| {
                match instruction.dest {
                    Some(dest_id) => self.live_values.contains(&dest_id),
                    None => true, // Instructions without destinations are kept (side effects)
                }
            });

            stats.instructions_eliminated += original_len - block.instructions.len();
        }

        Ok(stats)
    }

    fn is_enabled(&self, config: &MirConfig) -> bool {
        config.dead_code_elimination
    }
}

/// Whether executing `operation` can have an effect beyond producing its
/// destination value, so it must stay even when that value is unused: memory
/// and global writes, every kind of call (including dynamic capability
/// dispatch), the `!` check (it halts on none even when its value is not
/// used), a division that may divide by zero, a list element address that may
/// be out of range, an `any` read as a primitive, source arithmetic that may overflow, and a short-circuit `and`/`or` whose right-hand side contains one
/// of those.
fn has_side_effects(operation: &MirOperation) -> bool {
    match operation {
        MirOperation::Store { .. }
        | MirOperation::GlobalStore { .. }
        | MirOperation::Call { .. }
        | MirOperation::CallCapability { .. }
        | MirOperation::CallVirtual { .. }
        | MirOperation::ErrorCheck { .. }
        | MirOperation::UnaryOp {
            op: MirUnaryOp::Required,
            ..
        } => true,
        // The address of a list element stops the program ("index <i> is
        // outside a list ...", RUN022) when the index is outside the list.
        MirOperation::GetElementPtr { is_array: true, .. } => true,
        // Reading an `any` as a primitive raises when it holds another kind of
        // value or one that does not fit (the same operations
        // `add_instruction` follows with an `onError` check).
        MirOperation::UnboxAnyToI32 { .. }
        | MirOperation::UnboxAnyToI64 { .. }
        | MirOperation::UnboxAnyToF64 { .. }
        | MirOperation::UnboxAnyToBoolean { .. }
        | MirOperation::OptionalConvert {
            conversion: crate::mir::mir_types::OptionalConversion::FromAny { .. },
            ..
        } => true,
        // Source `+`, `-`, `*` and `-x` raise "integer overflow" on integers.
        MirOperation::BinaryOp {
            op: MirBinaryOp::CheckedAdd | MirBinaryOp::CheckedSub | MirBinaryOp::CheckedMul,
            left,
            right,
        } => !matches!(
            (left, right),
            (MirOperand::Constant(_), MirOperand::Constant(_))
        ),
        MirOperation::UnaryOp {
            op: MirUnaryOp::Neg,
            operand,
        } => !matches!(operand, MirOperand::Constant(_)),
        // An integer division by zero stops the program ("division by zero").
        MirOperation::BinaryOp {
            op: MirBinaryOp::Div | MirBinaryOp::Rem,
            right,
            ..
        } => {
            !matches!(
                right,
                MirOperand::Constant(MirConstant::Integer(n) | MirConstant::Integer64(n)) if *n != 0
            ) && !matches!(right, MirOperand::Constant(MirConstant::Float(_)))
        }
        MirOperation::LogicalShortCircuit {
            rhs_instructions, ..
        } => rhs_instructions
            .iter()
            .any(|instruction| has_side_effects(&instruction.operation)),
        _ => false,
    }
}

/// Control flow simplification pass
#[derive(Debug)]
pub struct ControlFlowSimplificationPass;

impl Default for ControlFlowSimplificationPass {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlFlowSimplificationPass {
    pub fn new() -> Self {
        Self
    }
}

impl OptimizationPass for ControlFlowSimplificationPass {
    fn optimize_function(
        &mut self,
        function: &mut MirFunction,
    ) -> Result<PassStats, CompilerError> {
        let mut stats = PassStats::default();

        // Dead block removal: collect all blocks reachable from the entry block
        // via a DFS through successor edges, then delete everything unreachable.
        let reachable = Self::reachable_blocks(function);

        let unreachable: Vec<BasicBlockId> = function
            .blocks
            .keys()
            .filter(|id| !reachable.contains(id))
            .copied()
            .collect();

        for id in &unreachable {
            function.blocks.remove(id);
            stats.blocks_eliminated += 1;
        }

        Ok(stats)
    }

    fn is_enabled(&self, config: &MirConfig) -> bool {
        config.optimize && config.opt_level >= 1
    }
}

impl ControlFlowSimplificationPass {
    /// DFS from the entry block; derives successors from each block's terminator
    /// (the terminator is the only record of control-flow edges in MIR).
    fn reachable_blocks(function: &MirFunction) -> HashSet<BasicBlockId> {
        let mut visited = HashSet::new();
        let mut stack = vec![function.entry_block];
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if let Some(block) = function.blocks.get(&id) {
                match &block.terminator {
                    MirTerminator::Jump { target } => {
                        if !visited.contains(target) {
                            stack.push(*target);
                        }
                    }
                    MirTerminator::Branch {
                        true_block,
                        false_block,
                        ..
                    } => {
                        if !visited.contains(true_block) {
                            stack.push(*true_block);
                        }
                        if !visited.contains(false_block) {
                            stack.push(*false_block);
                        }
                    }
                    MirTerminator::Return { .. }
                    | MirTerminator::Unreachable
                    | MirTerminator::Trap => {}
                }
            }
        }
        visited
    }
}

impl Default for MirOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::SourceLocation;
    use crate::mir::mir_types::{
        BasicBlockId, MirBasicBlock, MirConstant, MirFunction, MirFunctionAttributes, MirOperand,
        MirTerminator, MirType,
    };
    use crate::resolver::SymbolId;
    use std::collections::HashMap;

    fn dummy_loc() -> SourceLocation {
        SourceLocation::new(1, 1, "test")
    }

    fn make_block(id: BasicBlockId, terminator: MirTerminator) -> MirBasicBlock {
        MirBasicBlock {
            id,
            label: None,
            instructions: vec![],
            terminator,
            location: dummy_loc(),
        }
    }

    fn make_function(
        entry: BasicBlockId,
        blocks: HashMap<BasicBlockId, MirBasicBlock>,
    ) -> MirFunction {
        let block_count = blocks.len();
        MirFunction {
            symbol_id: SymbolId(0),
            name: "test".to_string(),
            parameters: vec![],
            return_type: MirType::Void,
            blocks,
            entry_block: entry,
            locals: HashMap::new(),
            next_value_id: 0,
            next_block_id: block_count,
            if_merges: Default::default(),
            attributes: MirFunctionAttributes {
                entry_point: false,
                exported: false,
            },
            location: dummy_loc(),
        }
    }

    // Regression: before the fix, reachable_blocks read block.successors (always empty),
    // so only the entry block survived and every other block was deleted.
    #[test]
    fn test_dead_block_removal_keeps_reachable_blocks() {
        let b0 = BasicBlockId(0); // entry — branches to b1 / b2
        let b1 = BasicBlockId(1); // reachable via true branch → jumps to b3
        let b2 = BasicBlockId(2); // reachable via false branch → returns
        let b3 = BasicBlockId(3); // reachable via b1 → returns
        let b4 = BasicBlockId(4); // unreachable

        let mut blocks = HashMap::new();
        blocks.insert(
            b0,
            make_block(
                b0,
                MirTerminator::Branch {
                    condition: MirOperand::Constant(MirConstant::Boolean(true)),
                    true_block: b1,
                    false_block: b2,
                },
            ),
        );
        blocks.insert(b1, make_block(b1, MirTerminator::Jump { target: b3 }));
        blocks.insert(b2, make_block(b2, MirTerminator::Return { value: None }));
        blocks.insert(b3, make_block(b3, MirTerminator::Return { value: None }));
        blocks.insert(b4, make_block(b4, MirTerminator::Return { value: None }));

        let mut function = make_function(b0, blocks);
        let mut pass = ControlFlowSimplificationPass::new();
        let stats = pass.optimize_function(&mut function).unwrap();

        assert_eq!(stats.blocks_eliminated, 1, "only b4 is unreachable");
        assert!(function.blocks.contains_key(&b0), "entry must survive");
        assert!(
            function.blocks.contains_key(&b1),
            "true branch must survive"
        );
        assert!(
            function.blocks.contains_key(&b2),
            "false branch must survive"
        );
        assert!(
            function.blocks.contains_key(&b3),
            "successor of b1 must survive"
        );
        assert!(
            !function.blocks.contains_key(&b4),
            "unreachable block must be removed"
        );
    }

    #[test]
    fn test_all_reachable_no_blocks_removed() {
        let b0 = BasicBlockId(0);
        let b1 = BasicBlockId(1);

        let mut blocks = HashMap::new();
        blocks.insert(b0, make_block(b0, MirTerminator::Jump { target: b1 }));
        blocks.insert(b1, make_block(b1, MirTerminator::Return { value: None }));

        let mut function = make_function(b0, blocks);
        let mut pass = ControlFlowSimplificationPass::new();
        let stats = pass.optimize_function(&mut function).unwrap();

        assert_eq!(stats.blocks_eliminated, 0);
        assert_eq!(function.blocks.len(), 2);
    }
}
