//! Classifier conformance tests (C1–C9 from specs/classifier-hardening.md).
//!
//! Unlike the unit tests in src/classifier.rs ("input X produces output Y"),
//! these assert invariants that must hold for whole families of inputs:
//! determinism, variant reachability, case-insensitivity, precedence, and
//! degenerate-input safety.
//!
//! One deliberate deviation from the spec: C5's TS/entrypoint pair. The spec
//! predates the reorder that moved `is_entrypoint` above the TS catch-all
//! (see the rule-8 comment in classify) — `src/main.ts` is Entrypoint, not
//! DomainLogic, and that ordering is what we pin here.

use std::path::Path;

use cnbl::classifier::classify;
use cnbl::model::{ItemKind, SourceLang};
use cnbl::scanner::parser::ParsedFile;

fn make(path: &str, lang: SourceLang, kinds: Vec<&str>, raw: &str) -> ParsedFile {
    ParsedFile {
        path: path.into(),
        lang,
        top_level_kinds: kinds.into_iter().map(String::from).collect(),
        raw_source: raw.to_string(),
    }
}

fn kind_of(p: &ParsedFile) -> ItemKind {
    classify(p, Path::new(p.path.to_str().unwrap()))
}

fn same_kind(a: &ItemKind, b: &ItemKind) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// C1: classify is deterministic — same input, same output.
#[test]
fn c1_deterministic() {
    let cases = [
        make("src/lib.rs", SourceLang::Rust, vec!["mod_item"], "mod x;"),
        make("src/main.py", SourceLang::Python, vec![], ""),
        make("src/agent.ts", SourceLang::TypeScript, vec![], ""),
        make("src/weird.rs", SourceLang::Rust, vec![], "unparseable"),
        make("docs/api.md", SourceLang::Markdown, vec![], "# API"),
    ];
    for p in &cases {
        let a = kind_of(p);
        let b = kind_of(p);
        assert!(
            same_kind(&a, &b),
            "classify must be deterministic for {:?}: {a:?} vs {b:?}",
            p.path,
        );
    }
}

/// C2: every ItemKind variant is reachable — no dead variants, no rule
/// shadowing an entire category.
#[test]
fn c2_all_item_kinds_reachable() {
    use SourceLang::*;
    let cases: Vec<(ParsedFile, ItemKind)> = vec![
        (
            make("tests/foo.rs", Rust, vec![], ""),
            ItemKind::TestHarness,
        ),
        (
            make("data/fixture.py", Python, vec![], ""),
            ItemKind::Discard,
        ),
        (make("run.sh", Shell, vec![], ""), ItemKind::Script),
        (make("README.md", Markdown, vec![], ""), ItemKind::Spec),
        (make("Cargo.toml", Toml, vec![], ""), ItemKind::Config),
        (
            make("src/port.go", Go, vec!["interface_type"], ""),
            ItemKind::Port,
        ),
        (
            make("src/adapter_db.py", Python, vec![], ""),
            ItemKind::Adapter,
        ),
        (make("src/main.rs", Rust, vec![], ""), ItemKind::Entrypoint),
        (
            make("src/model.rs", Rust, vec!["struct_item"], ""),
            ItemKind::DomainLogic,
        ),
        (
            make("src/lib.rs", Rust, vec!["use_declaration"], "use x;"),
            ItemKind::Glue,
        ),
        (make("src/x.xyz", Unknown, vec![], ""), ItemKind::Discard),
    ];
    let mut seen: std::collections::HashSet<String> = Default::default();
    for (p, expected) in &cases {
        let got = kind_of(p);
        assert!(
            same_kind(&got, expected),
            "{:?}: expected {expected:?}, got {got:?}",
            p.path,
        );
        seen.insert(format!("{got:?}"));
    }
    // All 10 ItemKind variants must appear across the cases.
    assert_eq!(
        seen.len(),
        10,
        "expected all 10 distinct ItemKind variants reachable, got {}: {seen:?}",
        seen.len(),
    );
}

/// C3: path-based rules lowercase before matching — mixed-case paths
/// classify identically to their lowercase twins.
#[test]
fn c3_path_rules_case_insensitive() {
    let pairs = [
        ("src/Test_utils.py", "src/test_utils.py"),
        ("data/FIXTURE_data.py", "data/fixture_data.py"),
        ("src/Adapter_repo.go", "src/adapter_repo.go"),
        ("src/Backend/server.py", "src/backend/server.py"),
        ("src/Main.py", "src/main.py"),
    ];
    for (upper, lower) in &pairs {
        let ru = kind_of(&make(upper, SourceLang::Python, vec![], ""));
        let rl = kind_of(&make(lower, SourceLang::Python, vec![], ""));
        assert!(
            same_kind(&ru, &rl),
            "case mismatch: {upper:?} -> {ru:?}, {lower:?} -> {rl:?}",
        );
    }
}

/// C4: lang-only rules (Script, Spec) are path-independent for paths that
/// trigger no higher-priority path rule.
#[test]
fn c4_lang_rules_path_independent() {
    for path in ["src/foo.sh", "lib/bar.sh", "deep/nested/baz.sh"] {
        let got = kind_of(&make(path, SourceLang::Shell, vec![], ""));
        assert!(
            matches!(got, ItemKind::Script),
            "Shell file at {path} should be Script, got {got:?}",
        );
    }
    for path in ["docs/a.md", "lib/b.md", "x.md"] {
        let got = kind_of(&make(path, SourceLang::Markdown, vec![], ""));
        assert!(
            matches!(got, ItemKind::Spec),
            "Markdown at {path} should be Spec, got {got:?}",
        );
    }
}

/// C5: for inputs matching two rules, the higher-priority rule wins.
#[test]
fn c5_precedence_pairs() {
    use SourceLang::*;
    let cases: Vec<(&str, SourceLang, Vec<&str>, &str, ItemKind)> = vec![
        // R1 > R2: path has both "test" and "fixture"
        (
            "tests/fixtures/helper.py",
            Python,
            vec![],
            "",
            ItemKind::TestHarness,
        ),
        // R1 > R3: test path + Shell lang
        ("tests/run.sh", Shell, vec![], "", ItemKind::TestHarness),
        // R2 > R3: fixture path + Shell lang
        ("data/fixture_run.sh", Shell, vec![], "", ItemKind::Discard),
        // R6 > R7: Port content + adapter path
        (
            "src/adapter_port.go",
            Go,
            vec!["interface_type"],
            "",
            ItemKind::Port,
        ),
        // R7 > TS catch-all: adapter path + TS lang
        (
            "src/adapters/client.ts",
            TypeScript,
            vec![],
            "",
            ItemKind::Adapter,
        ),
        // Entrypoint > TS catch-all: main.ts is an entrypoint, not generic
        // TS DomainLogic (deliberate reorder — see rule-8 comment in classify).
        ("src/main.ts", TypeScript, vec![], "", ItemKind::Entrypoint),
        // R7 > R9: adapter path + domain-logic content
        (
            "src/adapter_repo.py",
            Python,
            vec!["class_definition"],
            "",
            ItemKind::Adapter,
        ),
        // R9 > R9a: domain-logic content wins over the all-dispatch glue check
        (
            "src/lib.rs",
            Rust,
            vec!["struct_item", "use_declaration"],
            "use x;\nstruct Foo;",
            ItemKind::DomainLogic,
        ),
    ];
    for (path, lang, kinds, raw, expected) in &cases {
        let got = kind_of(&make(path, lang.clone(), kinds.clone(), raw));
        assert!(
            same_kind(&got, expected),
            "precedence: {path:?} expected {expected:?}, got {got:?}",
        );
    }
}

/// C6: degenerate inputs (empty path / kinds / source, in all combinations,
/// across every language) never panic.
#[test]
fn c6_empty_inputs_no_panic() {
    let langs = [
        SourceLang::Rust,
        SourceLang::Python,
        SourceLang::Go,
        SourceLang::TypeScript,
        SourceLang::Shell,
        SourceLang::Nushell,
        SourceLang::Markdown,
        SourceLang::Toml,
        SourceLang::Yaml,
        SourceLang::Json,
        SourceLang::Baml,
        SourceLang::Unknown,
    ];
    for lang in &langs {
        let _ = kind_of(&make("", lang.clone(), vec![], ""));
        let _ = kind_of(&make("", lang.clone(), vec!["struct_item"], "struct Foo;"));
        let _ = kind_of(&make("src/foo.rs", lang.clone(), vec![], ""));
    }
}

/// C7: unrecognized top_level_kinds must not promote to DomainLogic or Glue —
/// they fall through to Discard when no path/lang rule matches.
#[test]
fn c7_unknown_kinds_give_discard() {
    let got = kind_of(&make(
        "src/foo.rs",
        SourceLang::Rust,
        vec!["completely_made_up_kind", "another_fake_kind"],
        "some content",
    ));
    assert!(
        matches!(got, ItemKind::Discard),
        "unknown kinds should fall to Discard, got {got:?}",
    );
}

/// C8: regression guard for the df6437a empty-Rust gate — non-empty Rust with
/// zero top-level kinds (parse failure) must NOT be Glue; whitespace-only
/// counts as empty and Glue is acceptable.
#[test]
fn c8_nonempty_rust_zero_kinds_not_glue() {
    let contents = [
        "fn main() {}",                   // valid but unparsed
        "some content the parser missed", // invalid Rust-like text
        "   \n\n  \t  ",                  // whitespace-only (Glue OK)
    ];
    for raw in &contents {
        let got = kind_of(&make("src/mystery.rs", SourceLang::Rust, vec![], raw));
        if raw.trim().is_empty() {
            assert!(
                matches!(got, ItemKind::Glue),
                "whitespace-only Rust should be Glue, got {got:?}",
            );
        } else {
            assert!(
                !matches!(got, ItemKind::Glue),
                "non-empty Rust with zero kinds should not be Glue, got {got:?}",
            );
        }
    }
}

/// C9: regression guard for the TS catch-all reorder — TS under adapter paths
/// is Adapter, TS with port content is Port, generic TS is DomainLogic.
#[test]
fn c9_typescript_path_precedence() {
    for path in [
        "src/adapters/client.ts",
        "src/backend/api.ts",
        "src/integration/hook.ts",
        "src/provider/auth.ts",
    ] {
        let got = kind_of(&make(path, SourceLang::TypeScript, vec![], ""));
        assert!(
            matches!(got, ItemKind::Adapter),
            "TS at {path} should be Adapter, got {got:?}",
        );
    }

    let got = kind_of(&make(
        "src/ports/repo.ts",
        SourceLang::TypeScript,
        vec!["interface_type"],
        "",
    ));
    assert!(
        matches!(got, ItemKind::Port),
        "TS with port content should be Port, got {got:?}",
    );

    let got = kind_of(&make("src/service.ts", SourceLang::TypeScript, vec![], ""));
    assert!(
        matches!(got, ItemKind::DomainLogic),
        "generic TS should be DomainLogic, got {got:?}",
    );
}
