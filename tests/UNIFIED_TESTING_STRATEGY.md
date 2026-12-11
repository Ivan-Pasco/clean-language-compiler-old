# 🧪 UNIFIED TESTING STRATEGY
**Clean Language Compiler - Production Grade Testing & QA Framework**

## 📋 **OVERVIEW**

This unified strategy combines proven QA methodology with modern intelligent agent integration to achieve 100% specification compliance and production-grade quality. This methodology has been **proven effective in achieving 100% success rates** across comprehensive test suites.

## 🎯 **CORE PRINCIPLES**

### **1. Existing Test Priority Rule** ⭐
- **ALWAYS search for existing tests FIRST** before creating new ones
- Use existing tests in `tests/cln/` to validate functionality (1054 `.cln` files in 31 category folders as of 0.33.189; see `tests/README.md`)
- Only create new tests when gaps are identified in coverage
- Leverage proven test infrastructure with intelligent enhancement

### **2. Specification-First Approach**
- **ALL testing MUST align with Clean Language Specification**
- Test files are the specification compliance benchmark
- **NEVER modify specification-compliant test files** - fix the compiler instead
- Implementation follows specification, not incorrect tests

### **3. Zero Tolerance Quality Standards**
- **100% Compilation Rate REQUIRED** - all .cln files must compile
- **100% Execution Rate REQUIRED** - all compiled programs must execute without errors
- **NO placeholders or todo!() implementations** - production-grade code only
- **NO regressions** - previously passing tests must continue to pass

### **4. Test Header Citation Convention**

Every `.cln` test should declare which spec rules it exercises in its header comment.
This is how `scripts/spec_coverage.py` measures spec-implementation citation coverage. The required
forms:

```
// Test: <category>/<name>
// Grammar: <production-name>[, <production-name>...]
// Semantic: <rule-code>[, <rule-code>...]
// Expected output:
//   <line 1>
//   <line 2>
```

**Citation rules:**
- `Grammar:` MUST cite production names from `foundation/spec/grammar/grammar.ebnf`
- `Semantic:` MUST cite rule codes from `foundation/docs/language/semantics.md` /
  `foundation/docs/platform/error-codes.md` (prefixes SYN, SEM, SCOPE, FUNC, CLASS, IDX,
  STATE, IMPORT, PLUGIN, COM, BLD, RUN). The registry grows, so do not copy
  ranges here: `cln explain <CODE>` checks one code, and `cln explain XYZ` or the
  MCP `list_error_codes` tool lists them all. Never invent new codes
  without developer approval (Principle 25).
- For regression markers that don't fit any existing code, cite the closest
  existing code and append the tracking marker in parens:

  ```
  // Semantic: SEM001 (tracking: SEM-COMPARE-01 — `is`/`is not` operator typing)
  // Semantic: FUNC001 (tracking: FUNC-BUILTIN) — builtin call-site arg boxing
  // Semantic: COM001 (tracking: CODEGEN001) — codegen regression marker
  // Semantic: RUN002 (tracking: RUNTIME002) — runtime trap marker
  ```

  The parenthesized tracking ID preserves the historical fingerprint while the
  canonical code keeps the citation valid for `scripts/spec_coverage.py`. Tracking IDs that recur
  enough to warrant a formalized spec code should be raised as a GitHub issue
  (label `compiler-old`) for developer approval rather than added unilaterally.

### **5. Every App Bug Becomes a Bugfix Test**

When a Studio-built app or any real app hits a compiler bug, the fix lands
together with a minimal test in `tests/cln/bugfixes/` that reproduces it. No
fix ships without one.

- Cut the app code down to the smallest `.cln` that still shows the bug. No
  plugins unless the bug needs them (the CI pin job has no plugins installed).
- Use the bugfix headers (`Test:`, `Grammar:`/`Semantic:`, `Fixed in: compiler
  X.Y.Z`, `Expected output:`). The `Fixed in: compiler` line opts the file into
  `scripts/check_regressions.py`.
- Wrong output or a crash: list the correct output under `// Expected output:`.
- The compiler accepted bad code, or reported an error badly: leave
  `// Expected output:` empty and add `// Expected error:` with the lines the
  failing compile must print (error code, `file.cln:LINE:`, hint text).
- Write the test first and see it fail on the released compiler.

`scripts/check_regressions.py` runs every opted-in file in the framework gate
(`.github/workflows/framework-gate.yml`) on each push to main and before every
release, and in the local pre-push hook.

## 🔍 **PROVEN ERROR CLASSIFICATION SYSTEM**

### **CRITICAL (🔴) - Blocks All Tests**
- Compiler compilation failures (non-exhaustive patterns)
- Core AST handling issues
- Missing fundamental language constructs

**Impact**: Prevents any tests from running
**Priority**: Fix immediately before other work
**Agent**: Debug Agent + Context7 MCP for Rust compiler expertise

### **HIGH (🟡) - Affects Many Tests**
- Missing language features (list literals, method calls)
- Undefined variables/functions in semantic analysis
- Code generation gaps for common patterns

**Impact**: 20-50 test failures per issue
**Priority**: Fix in order of test count impact
**Agent**: Debug Agent for implementation + QA Agent for systematic analysis

### **MEDIUM (🟢) - Affects Few Tests**
- Specific syntax edge cases
- Advanced feature implementations
- Performance optimizations

**Impact**: 1-10 test failures per issue
**Priority**: Fix after HIGH priority issues
**Agent**: Debug Agent for targeted fixes

## 🤖 **INTELLIGENT PROBLEM-SOLVING FRAMEWORK**

### **Level 1: Automated Agent Integration**

#### **QA Agent Usage**
- **Trigger**: Multiple test failures, systematic issues, regression detection
- **Capabilities**: Comprehensive quality assurance analysis, error categorization, progress tracking
- **Best For**: When 5+ tests fail with similar patterns, overall success rate analysis

#### **Debug Agent Usage**
- **Trigger**: Specific compilation errors, parser issues, semantic analysis problems
- **Capabilities**: Targeted debugging, step-by-step problem resolution, AST analysis
- **Best For**: Individual test failures, specific error messages, focused debugging

### **Level 2: Expert Knowledge Integration**

#### **Context7 MCP Usage**
For structural, Rust compiler, WebAssembly, and best practices issues:
- Rust compiler internals and architecture patterns
- WebAssembly generation and optimization techniques
- Advanced Rust programming patterns and best practices
- Compiler design patterns and implementations

#### **Internet Search Strategy**
When problems are complex or novel:
- Search for similar compiler issues and solutions
- Research Rust compiler patterns and WebAssembly generation
- Find best practices for parser/semantic analysis implementations
- Investigate performance optimization techniques

### **Level 3: Deep Thinking Protocol**
When problems are particularly challenging:
- **Think Hard**: Break down complex problems into smaller components
- Analyze root causes systematically using proven debugging procedures
- Consider multiple solution approaches with architectural implications
- Design robust, production-grade solutions with complete implementations

## 🔄 **COMPREHENSIVE TESTING WORKFLOW**

### **Phase 1: Initial Assessment**

```bash
# Run comprehensive test to establish baseline
./scripts/test.sh
```

**Expected Output Analysis**:
- Success rate percentage (e.g., "Success Rate: 53% (145/274)")
- Error pattern frequency identification
- Most common failure types categorization

### **Phase 2: Intelligent Error Analysis**

#### **2.1 Existing Test Analysis (PRIORITY)**
```bash
# Search for existing tests related to failing features
find tests/cln/ -name "*.cln" -exec grep -l "failing_feature" {} \;

# Analyze test coverage by category
ls tests/cln/core/          # Core language features (CRITICAL)
ls tests/cln/functions/ tests/cln/language/functions/   # Function-related tests (HIGH)
ls tests/cln/language/classes/ tests/cln/core/capabilities/   # Object-oriented features (HIGH)
ls tests/cln/core/collections/ tests/cln/stdlib/list/   # Lists, matrices, pairs (MEDIUM)
ls tests/cln/integration/   # Integration tests (VALIDATION)
ls tests/cln/bugfixes/      # Regression pins — check before writing a new one
```

#### **2.2 Error Classification & Agent Assignment**

For each unique error pattern:
1. **Count Frequency**: How many tests affected?
2. **Classify Impact**: CRITICAL/HIGH/MEDIUM priority
3. **Identify Root Cause**: Parser/semantic/codegen issue?
4. **Assign Appropriate Agent**: Based on error type and complexity
5. **File a GitHub issue**: `cln report` prints the `gh issue create` command (label `compiler-old`); do not add to TASKS.md, which is historical

**Error Pattern Examples with Agent Assignment**:
```
CRITICAL: "non-exhaustive patterns" (blocks compilation)
→ Debug Agent + Context7 MCP for Rust pattern matching

HIGH: "Undefined variable: math" (affects 25+ tests)
→ Debug Agent for semantic analysis + existing test search

HIGH: "List literals not yet implemented" (affects 20+ tests)
→ Debug Agent for implementation + find existing list tests

MEDIUM: "String interpolation not supported" (affects 5+ tests)
→ Debug Agent for targeted feature implementation
```

### **Phase 3: Systematic Test Execution with Intelligent Resolution**

#### **3.1 Progressive Test Execution**
```bash
# Execute tests in order of criticality with automatic failure handling:

# 1. Core functionality tests (CRITICAL)
for file in tests/cln/core/**/*.cln; do
    echo "Testing core: $file"
    if ! cargo run --bin cln -- compile "$file" -o "tests/output/$(basename "$file" .cln).wasm"; then
        echo "❌ CRITICAL FAILURE: $file"
        # Trigger Debug Agent for immediate analysis
        echo "→ Using Debug Agent for critical core failure analysis"
        break
    fi
done

# 2. Function tests (HIGH PRIORITY)
# 3. OOP tests (HIGH PRIORITY)
# 4. Integration tests (VALIDATION)
```

#### **3.2 Intelligent Problem Resolution Protocol**

**When Tests Fail**:
1. **Immediate Error Capture**:
   ```bash
   RUST_LOG=debug cargo run --bin cln -- compile failed_test.cln -o tests/output/debug.wasm 2>&1 | tee error_log.txt
   ```

2. **Automatic Agent Selection**:
   - **Parser Errors**: Debug Agent
   - **Semantic Errors**: Debug Agent + Context7 MCP
   - **Codegen Errors**: Debug Agent + Context7 MCP
   - **Systematic Failures (5+ similar)**: QA Agent

3. **Escalation Protocol**:
   - **Level 1**: Use assigned agent for initial analysis
   - **Level 2**: Add Context7 MCP for technical expertise
   - **Level 3**: Internet search for similar problems
   - **Level 4**: Deep thinking with architectural consideration

### **Phase 4: Implementation with Proven Fix Patterns**

#### **4.1 Production-Grade Implementation Standards**
```rust
// ❌ NEVER acceptable:
fn placeholder_function() -> Result<(), Error> {
    todo!("implement this")  // NO PLACEHOLDERS
}

// ✅ ALWAYS required:
fn production_function() -> Result<(), Error> {
    // Complete, tested, production-grade implementation
    match validate_input() {
        Ok(data) => process_data(data),
        Err(e) => Err(Error::ValidationFailed(e)),
    }
}
```

#### **4.2 Proven Fix Pattern Templates**

**AST Pattern Match Fixes**:
```rust
// Add all missing patterns with proper implementations
Type::IntegerSized(size) => self.generate_sized_integer_type(size),
Type::NumberSized(size) => self.generate_sized_number_type(size),
Type::Pairs(inner) => self.generate_pairs_type(inner),
Type::TypeParameter(param) => self.generate_type_parameter(param),
Type::Object(obj) => self.generate_object_type(obj),
Type::Function(func) => self.generate_function_type(func),
Type::Future(fut) => self.generate_future_type(fut),
Type::Any => self.generate_any_type(),
```

**Semantic Analysis Enhancements**:
```rust
// Add namespace support with complete implementation
if symbol_name == "math" {
    return Some(SymbolInfo {
        name: "math".to_string(),
        symbol_type: SymbolType::Namespace,
        namespace: Some(self.get_math_namespace()),
        // Complete implementation, not placeholder
    });
}
```

**Code Generation Patterns**:
```rust
Expression::Literal(Value::List(values)) => {
    self.generate_list_literal_expression(values, instructions)?;
    Ok(WasmType::I32)
}

Statement::Expression { expr, .. } => {
    self.generate_expression_statement(expr, instructions)
},
```

### **Phase 5: Quality Assurance Validation**

#### **5.1 Quality Gates (Proven Standards)**
Before moving to next phase:
- [ ] All CRITICAL errors resolved
- [ ] Success rate improved by minimum 10%
- [ ] No regressions in previously passing tests
- [ ] All fixes tracked as GitHub issues and pinned by a `tests/cln/bugfixes/` test
- [ ] All implementations production-grade (no placeholders)

#### **5.2 Success Metrics & KPIs**
- **Overall Success Rate**: Target 100% for production readiness
- **Error Reduction Rate**: Minimum 10% improvement per phase
- **Test Stability**: No regressions in previously passing tests
- **Implementation Quality**: Zero placeholder functions in production code

## 📊 **ADVANCED TROUBLESHOOTING PROCEDURES**

### **Complex Implementation Issues**

When encountering difficult implementations, use proven escalation:

1. **Debug Agent Analysis**: Initial problem breakdown and targeted debugging
2. **Context7 MCP Integration**:
   ```bash
   # Get WASM generation patterns
   context7 resolve-library-id "wasm-encoder"
   # Find implementation patterns
   context7 get-library-docs "/rust/compiler-internals"
   ```
3. **Internet Research**: Search for similar compiler implementations and patterns
4. **Deep Thinking**: Architectural analysis with proven debugging procedures

### **Test Failure Analysis Protocol**

**Proven Analysis Process**:
1. **Syntax Validation**: Check against the language docs (`foundation/docs/language/`) and `grammar.ebnf`
2. **Existing Test Search**: Find similar working tests in tests/cln/
3. **Compiler Debug Mode**: `RUST_LOG=debug` analysis
4. **AST Inspection**: `--show-ast` verification
5. **Agent Assignment**: Based on error classification

## 🚀 **AUTOMATION & EXECUTION**

### **Single Command Trigger** ⚡
```bash
# USER TYPES: "test"
# Automatically executes this unified strategy with:
# 1. Existing test prioritization (1054 .cln files)
# 2. Intelligent agent integration
# 3. Proven QA methodology
# 4. Production-grade quality standards
```

### **Manual Execution Options**
```bash
# Direct comprehensive testing
./scripts/comprehensive_test_runner.sh

# Quick test trigger
./scripts/test.sh

# Compile and execute every file
./scripts/comprehensive_test.sh

# Regression pins
python3 scripts/check_regressions.py
```

### **Automated Quality Assurance**
```bash
# Error pattern analysis
python3 qa/tools/error_analysis.py

# Progress tracking with KPIs
./tests/qa/scripts/generate_progress_report.sh

# Validate every WASM in tests/output/
./tests/qa/scripts/validate_all_wasm.sh

# Spec-rule citation coverage
python3 scripts/spec_coverage.py

# Test-quality guards (R1–R4, C1–C3)
python3 scripts/check_test_quality.py
```

## 📈 **INTEGRATION WITH EXISTING INFRASTRUCTURE**

### **Leveraging Proven Test Suite**
- **1054 `.cln` test files** organized in `tests/cln/` directory, plus 155 Rust test files in `tests/*.rs`
- **Proven QA methodology** with 100% success rate achievement
- **Existing QA procedures** in `tests/qa/` directory
- **Production-grade quality standards** already established

### **Enhanced with Modern Intelligence**
- **QA Agent**: Systematic quality assurance and failure analysis
- **Debug Agent**: Targeted debugging and problem resolution
- **Context7 MCP**: Expert knowledge for Rust/WebAssembly issues
- **Internet Search**: Access to latest solutions and patterns
- **Deep Thinking**: Architectural analysis with proven procedures

## 🛡️ **AUTOMATED STRATEGY-MAINTENANCE GUARDS**

The strategy above is enforced by three automated layers. Every new test
file passes through them; legacy debt is tracked in explicit baseline files
so contributors can see and drain it over time.

### Layer 1: `.githooks/pre-commit` (fast, ~30 s)
Runs `scripts/check_test_quality.py --strict --paths <staged files>` on
every commit that touches a test file. **Strict on staged files** because
whatever you're editing right now must comply, no grandfathering.

Bypass: `git commit --no-verify` or `CLN_SKIP_PRE_COMMIT=1`.

### Layer 2: `.githooks/pre-push` (medium, ~2–5 min warm)
Runs the full-tree quality guard (with baseline), `cargo test --lib`, and
`scripts/check_regressions.py`. Catches bad work before it hits CI.

Bypass: `git push --no-verify` or `CLN_SKIP_PRE_PUSH=1`.

### Layer 3: CI (blocking)
- **`architecture-guards.yml → test-quality-guard`** — baseline mode. New
  violations block the PR; legacy debt tracked in
  `tests/.test_quality_baseline.txt`.
- **`regressions.yml`** — runs `check_regressions.py` on every PR + push
  to main. A previously-fixed bug re-opening blocks the merge.
- **`spec-coverage.yml`** — ratcheted semantic-rule citation coverage
  (54.93% baseline).
- **`nightly.yml → wasm-determinism`** — allowlisted drift only; new
  non-determinism blocks nightly.

### Rules the guard enforces (from `scripts/check_test_quality.py`)

| Rule | Applies to                | What it catches                                                            |
|------|---------------------------|----------------------------------------------------------------------------|
| R1   | Rust `#[test]` bodies     | `todo!()`, `unimplemented!()`, `panic!("not implemented"/"TODO"/"stub")`   |
| R2   | Rust `#[test]` bodies     | Vacuous asserts: `assert!(true)`, `assert_eq!(N, N)`, `assert!(1==1)`      |
| R3   | Any `#[ignore]`           | Ignored tests without a justification (`#[ignore = "reason"]` OR nearby `// reason:` / `// obsolete:` / `// TODO:` / `// blocked on` / `// see #NNNN` comment) |
| R4   | Rust `#[test]` bodies     | Empty bodies or only `Ok(())` with no assertions                           |
| C1   | `tests/cln/bugfixes/*.cln`| Missing any of the mandatory headers: `// Test:`, `// Grammar:` OR `// Semantic:`, `// Fixed in:`, `// Expected output:` |
| C2   | Any `tests/cln/**/*.cln`  | Placeholder-only bodies (`print("todo")`, etc.)                            |
| C3   | `tests/cln/future/`       | (Exempt: incomplete features are allowed to break C1/C2.)                  |

### Baseline drain policy

Legacy files listed in `tests/.test_quality_baseline.txt` are ignored by
CI. **This baseline exists to shrink, not to grow.** Two rules:

1. **Never add a new file** to the baseline. New test files must comply
   from day one.
2. **Fix + remove**: when you touch a legacy file, bring it into
   compliance and delete its line from the baseline. Run the guard
   locally with `--strict` to verify.

The number of remaining baseline files is reported at the end of every
`test-quality-guard` CI run.

---

## 🎯 **EXPECTED OUTCOMES**

### **Immediate Results**
- **100% compilation success** for all specification-compliant tests
- **Immediate error detection** with intelligent agent assignment
- **No regressions** in previously working functionality
- **Production-grade code quality** with proven fix patterns

### **Long-term Benefits**
- **Bulletproof compiler** with elite quality standards
- **Automated quality assurance** with intelligent problem resolution
- **Continuous improvement** through systematic testing and proven methodology
- **Industry-leading reliability** and specification compliance

---

**📋 USAGE**: When user types "test", execute this unified strategy automatically using proven QA methodology enhanced with intelligent agent integration for systematic problem resolution.**

**🔗 REPLACES** (both removed; this file is the only strategy document):
- the former `tests/COMPREHENSIVE_TESTING_STRATEGY.md` (automation + agent integration)
- the former `tests/COMPREHENSIVE_QA_PROCEDURE.md` (proven methodology + detailed procedures)

**📚 INTEGRATION**:
- Links to `tests/qa/` directory for existing automation tools
- Uses `tests/cln/` organized test structure (1054 files)
- Connects to `scripts/` directory for execution automation