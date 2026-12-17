# Clean Language Compiler - Agent System

## Overview

This directory contains configurations for autonomous testing and development agents that maintain code quality for the Clean Language compiler.

## Agent Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                           AGENT ECOSYSTEM                                    │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  TESTING & QA AGENTS                                                        │
│  ┌─────────────────┐ ┌─────────────────┐ ┌─────────────────┐               │
│  │  QA Engineer    │ │  Regression     │ │    Verifier     │               │
│  │  (Comprehensive)│ │    Guard        │ │ (Quality Gate)  │               │
│  └────────┬────────┘ └────────┬────────┘ └────────┬────────┘               │
│           │                   │                   │                         │
│           └───────────────────┴───────────────────┘                         │
│                               │                                             │
│                               ▼                                             │
│  FIXING & DEBUGGING AGENTS                                                  │
│  ┌─────────────────┐ ┌─────────────────┐                                   │
│  │  Compiler       │ │   Error         │                                   │
│  │  Debugger       │ │   Fixer         │                                   │
│  └────────┬────────┘ └────────┬────────┘                                   │
│           │                   │                                             │
│           └───────────────────┘                                             │
│                   │                                                         │
│                   ▼                                                         │
│  ┌─────────────────────────────────────────────────────────────────────┐   │
│  │                     Code Architect                                   │   │
│  │                  (Design & Best Practices)                           │   │
│  └─────────────────────────────────────────────────────────────────────┘   │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

## Agent Files

| Agent | File | Purpose | Color |
|-------|------|---------|-------|
| QA Engineer | `agents/clean-language-qa-engineer.md` | Comprehensive quality assurance | Green |
| Compiler Debugger | `agents/compiler-debugger.md` | Systematic debugging | Cyan |
| Error Fixer | `agents/error-fixer.md` | Error resolution | Red |
| Code Architect | `agents/code-architect.md` | Design & best practices | Blue |
| Regression Guard | `agents/regression_guard.md` | Prevent regressions | Orange |
| Verifier | `agents/verifier.md` | Final quality gate | Purple |
| **Spec Coverage** | `agents/spec_coverage.md` | Specification coverage analysis | Green |
| **Test Auditor** | `agents/test_auditor.md` | Test compliance auditing | Orange |

## Usage

### Run Specific Agent
Reference the agent in your request:
```
"Use the regression-guard agent to check for regressions"
"Launch the verifier agent for release verification"
```

## Integration with Project

The agents work with:
- **Test files**: `tests/cln/` (179+ .cln files)
- **Test output**: `tests/output/` (compiled .wasm)
- **Scripts**: `scripts/` (`check_regressions.py`, `check_test_quality.py`, see `scripts/README.md`)

## Quality Standards

Per CLAUDE.md mandate:
- 100% compilation rate required
- 100% execution rate required
- No placeholder implementations
- No todo!() macros
- Production-grade code only

## Adding New Agents

1. Create new `.md` file in `agents/`
2. Use frontmatter format:
   ```yaml
   ---
   name: agent-name
   description: Use this agent when...
   model: sonnet
   color: colorname
   ---
   ```
3. Define clear responsibilities
4. Specify success criteria
5. Update this README
