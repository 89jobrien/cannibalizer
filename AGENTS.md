# Cannibalizer — Agent Operating Guide

## Build, Lint, and Test Commands

### Quick Reference

```bash
# Build the cnbl binary
cargo build                 # compile
cargo test                  # all unit + integration tests
cargo clippy                # lint
cargo fmt --check           # format check

# Run a specific test by name
cargo test test_name

# Filter tests by pattern (e.g. classifier, router)
cargo test classifier
```

### Rust Edition & Toolchain

- **Edition**: 2024
- **Type**: Single-crate binary (`cnbl`)
- **No workspace**: This is a standalone project, not a workspace

## Architecture Overview

Cannibalizer is a 4-stage pipeline for harvesting code from foreign repositories and
integrating them into the Rust ecosystem via hexagonal architecture (domain/ports
/adapters crates).

```text
scan  -->  plan  -->  gen  -->  eat
```

### CLI Pipeline Stages

| Stage  | Input          | Output          | Side Effects             |
| ------ | -------------- | --------------- | ------------------------ |
| `scan` | directory path | JSONL to stdout | none                     |
| `plan` | scan JSONL     | JSONL to stdout | none                     |
| `gen`  | plan JSONL     | stub files      | writes to `cnbl-output/` |
| `eat`  | plan JSONL     | nothing         | copies stubs, archives   |

Example: `cnbl scan ~/some-repo --output scan.jsonl`
then `cnbl plan --input scan.jsonl --repo-map repos.json --dry-run`

### Source Code Layout

```text
src/
  main.rs          -- CLI entrypoint, default paths
  cli.rs           -- clap arg definitions (Command enum)
  model.rs         -- SourceLang, ItemKind, HarvestItem (JSONL record)
  classifier.rs    -- 11-rule priority chain: ParsedFile + path -> ItemKind
  ecosystem.rs     -- EcosystemRepo, Destination, route() scoring
  scanner/
    walker.rs      -- recursive walk with ignore rules, lang detection
    parser.rs      -- tree-sitter parsing -> ParsedFile (top_level_kinds)
  cmd/
    scan.rs        -- walk + parse + classify -> JSONL
    plan.rs        -- load repos.json, route each item -> JSONL
    scaffold.rs    -- emit hexagonal Rust stubs (domain/, ports/, adapters/)
    eat.rs         -- copy stubs into repos, archive originals to vault
```

### Data Flow

`walker::walk()` → `ParsedFile` (via tree-sitter parse) → `classifier::classify()`
→ `ItemKind` → `ecosystem::route()` → `RouteDecision` (ExistingRepo / NewCrate
/ Archive / Discard).

### Classifier: Priority Chain

The classifier applies an ordered rule chain in `classify()`. **First match wins.**
Three signal types:

- **path**: substring match on file path (test, fixture, adapter, etc.)
- **lang**: match on `SourceLang` enum (Shell→Script, Markdown→Spec)
- **content**: match on `top_level_kinds` from tree-sitter parse

**Rule ordering matters.** The tree-sitter catch-all (rule 8) must stay below
Port/Adapter rules (6-7) so TS files in adapter paths classify correctly.

See `specs/classifier-hardening.md` for the full precedence table and conformance
test plan.

### Supported Languages & Grammars

**Tree-sitter grammars included:** Python, Go, Shell (bash), Rust.

**TS/TypeScript:** No grammar—all TS/TSX files get empty `top_level_kinds` and
classify by lang or path only.

**No grammar (empty kinds):** Markdown, TOML, YAML, JSON, Nushell, BAML. Classify
by lang or path only.

### Ecosystem Routing

`repos.json` is a JSON array of `{name, description, url}` objects.

`route()` rules:

1. Fixed rules first: Discard→Discard, TestHarness→Discard, Config→Archive
2. Script→keyword match
3. Fall back to keyword scoring against repo names/descriptions
4. Unmatched items suggest a new crate name from the file stem

## Conformance Tests (Planned)

Nine conformance tests specified in `specs/classifier-hardening.md` are **NOT yet
implemented** but are required to pass before any classifier change merges.

| ID  | Invariant                                                      |
| --- | -------------------------------------------------------------- |
| C1  | Determinism — same input, same output                          |
| C2  | All ItemKind variants are reachable (no dead categories)       |
| C3  | Path rules are case-insensitive                                |
| C4  | Lang-only rules don't depend on path (no higher rule matching) |
| C5  | Precedence pairs — higher rule wins                            |
| C6  | Empty/degenerate inputs never panic                            |
| C7  | Unknown top_level_kinds strings fall through to Discard        |
| C8  | Regression: non-empty Rust with zero kinds ≠ Glue (df6437a)    |
| C9  | Regression: TS under adapter paths = Adapter, not DomainLogic  |

When adding a new rule or reordering: update C2 if a new `ItemKind` is introduced,
add a precedence pair to C5, and add a regression test (C10+) if the change fixes a
misclassification.

## Testing

### Test Organization

- **Unit tests**: Inline in source files (`mod tests {}`)
- **Integration tests**: `tests/` directory as separate files
- **Fixtures**: Sample source files in `tests/fixtures/` + `repos.json` for routing

### Test Fixtures

`tests/fixtures/` contains sample source files (`.py`, `.go`, `.sh`) for parser
tests and ecosystem tests via `fixture_repos()`.

### Running Specific Tests

```bash
cargo test classifier        # Test classifier module by name
cargo test --test <name>     # Run a single integration test file
cargo test test_function     # Run a specific test function
```

## Coding Conventions

### Code Style

- **Line width**: Follow `rustfmt` defaults
- **Imports**: Group by crate, then std
- **Error handling**: `anyhow::Result<T>` is preferred
- **Avoid**: `unwrap()` and `expect()` in production code

### Module Naming

- **Modules**: snake_case (`scanner`, `cmd`)
- **Files**: snake_case.rs
- **Structs/Enums**: PascalCase
- **Functions**: snake_case
- **Constants**: SCREAMING_SNAKE_CASE

### Dependencies

Core dependencies:

- **`clap`**: CLI argument parsing (with derive)
- **`serde`/`serde_json`**: JSONL serialization
- **`tree-sitter`**: Syntax tree parsing
- **`walkdir`**: File system traversal
- **`anyhow`**: Error handling
- **`log`**: Logging (low overhead)

## Commit Guidelines

### Pre-Commit Checks

```bash
cargo fmt --check          # Ensure formatting
cargo clippy               # Lint
cargo test                 # All tests pass
```

### Commit Message Style

Use clear, descriptive messages. Reference specs/issues when relevant.

Examples:

- `feat: add TS classifier path detection`
- `fix: classifier precedence for adapter paths`
- `test: add C8 regression test for Glue misclassification`

## Development Workflow

1. **Setup**: No special setup needed; `cargo build` and `cargo test` work immediately
2. **Development**: Make changes to `src/`, run `cargo test` to validate
3. **Linting**: Run `cargo clippy` to check for warnings
4. **Conformance**: When modifying classifier rules, ensure conformance tests would pass
5. **Commit**: Run pre-commit checks before pushing

## Key Invariants

- **No panics on empty/degenerate input** (C6)
- **Classifier is deterministic** (C1)
- **Router scoring is stable** across equivalent inputs
- **ItemKind variants are reachable** (C2)
