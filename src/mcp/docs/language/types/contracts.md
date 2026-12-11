# Contracts

**Status:** Old toolchain (compiler 0.33.202)
**Mirrors:** new specs language/types/contracts.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** The three contract blocks `before:`, `after:` and `always:`: where they go, when they are checked, and what `stripChecks` removes.
**Related:** [Functions — Function Header](../functions.md#function-header), [Classes](classes.md), [State Management](../state.md), [Statements](../syntax/statements.md).

**In short:** a contract is a condition the program states about itself. Clean has three, all blocks with one condition per line: `before:` (true on entry), `after:` (true on exit) and `always:` (true for an object of a class, or for a file's state). If a contract is false at runtime, execution stops with a contract violation error (`RUN005`). `onError` does not catch it.

This style is called *design-by-contract*. Contracts document the assumptions a function or class makes, and enforce them at runtime.

- **`before:` is a precondition and is always on.** It is checked on entry, before any statement. No build setting removes it.
- **`after:` is a postcondition and can be stripped.** It is checked on every return. `stripChecks` removes it.
- **`always:` is an invariant and can be stripped.** On a class it is checked after the constructor and before and after every public method; in `state:` after every change to the state. `stripChecks` removes it.

> **Decided:** contracts are the blocks `before:`, `after:` and `always:`, one condition per line (decision 2.8, CON-01, CON-02). The one-line `require` / `ensure` were removed: each is `SYN002` ("`require` was removed: write the condition in a `before:` block at the top of the function"), and `cln migrate` moves the conditions into the blocks.

See §6 for what `stripChecks` does.

---

## 1. `before:` — Preconditions

Use `before:` to declare conditions that must be true for a function to run. If a condition is false when the function is called, execution stops with a contract violation error.

**Syntax:** `before:` is a block at the top of the function body. Each indented line is one boolean expression, checked in the order written.

```text
before:
    <boolean_expression>
    <boolean_expression>
```

**Example:**
```clean
functions:
    integer divide(integer a, integer b)
        before:
            b != 0
        return a / b

    void setAge(integer age)
        before:
            age >= 0
            age <= 150
        print(age)
```

**Rules for `before:`:**
- Written in a function, method or constructor, first in the body (after `description` and `input`), before `after:` and before any code (§4). Anywhere else — after code, in `start:`, in a test — it is `CLASS005`.
- Every line is a boolean expression, checked in the order written; a non-boolean line is `SEM001` ("require condition must be boolean") until the error codes are renumbered.
- **Always checked at runtime, in every build** (see §6).

**Error on violation:**
```text
error[RUN005]: Contract violation: before failed at divide:4
  Expression: b != 0
```

The number is the line of the condition in the file. In a constructor the name is `constructor`.

> **Decided:** the message says `before failed` and names the file line of the condition (decision 1.10, CON-03).

---

## 2. `after:` — Postconditions

Use `after:` to declare conditions that must be true when a function returns. If a condition is false at the point of return, execution stops with a contract violation error.

**Syntax:** `after:` is a block right after `before:` (or first, when there is no `before:`). Each indented line is one boolean expression.

```text
after:
    <boolean_expression>
    <boolean_expression>
```

**Example:**
```clean
functions:
    integer absoluteValue(integer n)
        after:
            result >= 0
        if n < 0
            return -n
        return n

    list<integer> sorted(list<integer> values)
        after:
            result.length() == values.length()
        return values.sort()
```

**Rules for `after:`:**
- Written after `before:` and before any code (§4); out of place it is `CLASS005`.
- `result` is the function's return value inside `after:`. In a function with an `after:` block no parameter or variable is named `result` (`CLASS007`).
- In a function with no return value, `result` is not defined (`SCOPE001` "Variable 'result' not found"); an `after:` there can test fields and parameters.
- Checked on every return path, including the end of a `void` body.
- **Removed by `stripChecks`** (see §6).

**Error on violation:**
```text
error[RUN005]: Contract violation: after failed at absoluteValue:4
  Expression: result >= 0
```

> **Decided:** the message says `after failed` (decision 1.10, CON-03).

---

## 3. `always:` — Invariants

### 3.1 On a class

Use an `always:` block in a class to list conditions that must hold for every object of the class.

```clean
class BankAccount
    always:
        balance >= 0
        accountNumber.length() == 10

    public:
        number balance
    string accountNumber

    constructor(string accountId, number initialDeposit)
        accountNumber = accountId
        balance = initialDeposit

    functions:
        public:
            void deposit(number amount)
                before:
                    amount > 0
                balance = balance + amount

            void withdraw(number amount)
                before:
                    amount > 0
                    amount <= balance
                balance = balance - amount
```

**Rules for a class's `always:`:**
- Each line is a boolean expression, checked in the order written; a non-boolean line is `CLASS006`.
- Checked when the constructor finishes, and **before and after every public method**: a method called on an object already broken (for example through a public field written from outside) stops on entry. A public method called by another method of the same object is checked too.
- **Private methods are not checked**: they run inside a public call that is checked at its boundary, so they may pass through a broken state.
- The old compiler accepts `always:` anywhere in the class body.
- A child class does not check its parent's `always:` conditions (the new doc does not say; gap CON-14).
- **Removed by `stripChecks`** (see §6).

**Error on violation:**
```text
error[RUN005]: Contract violation: always failed in BankAccount after withdraw
  Expression: balance >= 0
```

On entry the message says `before withdraw`; after a constructor, `after constructor`.

> **Decided:** `always:` stays a block (decision 2.8). Checked around public methods only, also on entry (CON-10, CON-11); the message names the class and the method (decision 1.10, CON-04).

The `always:` block comes first in the class body, before the fields, the constructor and the methods; written after any of them it is `SYN002` ("`always:` comes first in a class body: move it before the fields, the constructor and the methods"). `cln migrate --check` lists the place (rule `always-place`).

### 3.2 In `state:`

An `always:` block at the end of `state:` lists conditions the file's state keeps; they are checked after every change to the state ([State Management — State Invariants](../state.md#state-invariants-always)). The report reads `always failed in state after balance changed`.

---

## 4. Contract Ordering Inside a Function

The header of a function is: `description`, `input`, `before:`, `after:`, then the code. `before:` and `after:` are each written at most once, `before:` first; a contract block anywhere else is `CLASS005`.

```clean
functions:
    integer divide(integer a, integer b)
        description "Divides a by b"
        before:
            b != 0
        after:
            result * b <= a
        return a / b
```

> **Decided:** fixed header order, preconditions before any code, no contracts in the middle of code (decision 2.8, CON-05, CON-06).

---

## 5. Design Notes

- Contracts are **not** replacements for input validation on untrusted data. Use `before:` for internal assumptions between components; use explicit `if` / `error` for user-facing validation where a graceful message is expected.
- `result` is only the return value inside `after:`. Elsewhere it is an ordinary name, except that a function with `after:` does not declare it.
- A contract stops execution; `onError` does not catch it.
- **A contract has no side effects** (`CLASS010`): a condition that prints, reads input, uses files, the network, the database, the request or the session, writes a field or a state variable, or changes a list or pairs held in one — directly or through a function or method it calls — is a compile error. Turning checks off never changes what the program does.

> **Decided:** contracts cannot have side effects (decision 2.8, CON-08).

---

## 6. Runtime Cost and `stripChecks`

Contracts execute at runtime. A check is a few WASM instructions plus the condition itself.

### 6.1 `before:` is always on

`before:` is emitted and checked in every build.

### 6.2 `after:` and `always:` are strippable

**`stripChecks` removes `after:` and every `always:` check — of classes and of `state:` — never `before:`.**

- The setting is written in the package manifest (the `main.cln` whose first line is `package:`), `stripChecks: true`, for the whole project, or given for one build with `cln compile --release`. The default is off: contracts are checked.
- Stripping is per build: every `after:` and `always:` of the program is removed, with no per-function or per-condition choice.
- Compile-time diagnostics (`CLASS005`, `CLASS006`, `CLASS007`, `CLASS010`, `SEM001` on contracts) still fire in a stripped build.

```text
package: Shop
	stripChecks: true
	entry: app/main.cln
```

> **Decided:** `stripChecks` removes `after` and `always` (decision 2.8, CON-12). The old toolchain has no `clean.toml`; the setting lives in the package manifest and in `--release` (FS-11, 2026-12-10). The `build:` block that held it in a code file was removed (`SYN002`).

### 6.3 Cheap by construction

Contracts should be cheap. A condition on primitives costs almost nothing; one that walks a list is legal but runs on every check.
