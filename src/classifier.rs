//! Classifies parsed source files into harvest categories using an ordered rule chain.

use std::path::Path;

use crate::{model::ItemKind, scanner::parser::ParsedFile};

pub mod rules {
    use std::path::Path;

    use crate::{model::SourceLang, scanner::parser::ParsedFile};

    /// Rule 1 – path contains "test", "spec", or "fuzz" → TestHarness
    pub fn is_test_harness(path: &Path) -> bool {
        let s = path.to_string_lossy().to_lowercase();
        s.contains("test") || s.contains("spec") || s.contains("fuzz")
    }

    /// Rule 2 – path contains "fixture" → Discard
    pub fn is_fixture(path: &Path) -> bool {
        path.to_string_lossy().to_lowercase().contains("fixture")
    }

    /// Rule 3 – Shell or Nushell → Script
    pub fn is_script(parsed: &ParsedFile) -> bool {
        matches!(parsed.lang, SourceLang::Shell | SourceLang::Nushell)
    }

    /// Rule 4 – Markdown → Spec
    pub fn is_spec(parsed: &ParsedFile) -> bool {
        matches!(parsed.lang, SourceLang::Markdown)
    }

    /// Rule 5 – Toml / Yaml / Json / Baml → Config
    pub fn is_config(parsed: &ParsedFile) -> bool {
        matches!(
            parsed.lang,
            SourceLang::Toml | SourceLang::Yaml | SourceLang::Json | SourceLang::Baml
        )
    }

    /// Rule 5b – TypeScript / TSX → DomainLogic (classify by lang, no structural analysis).
    ///
    /// TODO(tree-sitter-typescript): once tree-sitter-typescript is added as a dependency,
    /// remove this rule and let rules 6–9 handle TypeScript structurally (ports via
    /// `interface_declaration`, adapters via path, domain logic via `class_declaration` /
    /// `function_declaration` / `arrow_function`).  Until then, all .ts/.tsx files are
    /// conservatively promoted to DomainLogic rather than falling to Discard.
    pub fn is_typescript(parsed: &ParsedFile) -> bool {
        matches!(parsed.lang, SourceLang::TypeScript)
    }

    /// Rule 6 – top_level_kinds contains interface/protocol/trait → Port
    pub fn is_port(parsed: &ParsedFile) -> bool {
        parsed
            .top_level_kinds
            .iter()
            .any(|k| k == "interface_type" || k == "protocol_stmt" || k == "trait_item")
    }

    /// Rule 7 – path contains adapter / integration / provider / backend /
    ///           store / source_ / inbox → Adapter
    pub fn is_adapter(path: &Path) -> bool {
        let s = path.to_string_lossy().to_lowercase();
        s.contains("adapter")
            || s.contains("integration")
            || s.contains("provider")
            || s.contains("backend")
            || s.contains("store_")
            || s.contains("source_")
            || s.contains("/inbox/")
    }

    /// Rule 8 – path stem is "main" or a segment is "cmd", or top_level_kinds has a
    /// function named "main" → Entrypoint.
    ///
    /// We detect the latter by checking for `function_definition` or
    /// `function_declaration` in `top_level_kinds` combined with "main"
    /// appearing in the raw source.  This is a heuristic, not a full AST
    /// walk, but it is consistent with the no-I/O contract of the classifier.
    pub fn is_entrypoint(parsed: &ParsedFile, path: &Path) -> bool {
        // Check file stem exactly rather than substring to avoid "domain" ⊃ "main".
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if stem == "main" {
            return true;
        }
        let s = path.to_string_lossy().to_lowercase();
        if s.contains("/cmd/") || s.contains("/cmd.") {
            return true;
        }
        let has_main_func = parsed
            .top_level_kinds
            .iter()
            .any(|k| k == "function_definition" || k == "function_declaration");
        has_main_func
            && (parsed.raw_source.contains("def main") || parsed.raw_source.contains("func main("))
    }

    /// Dispatch-only node kinds across all supported grammars.
    ///
    /// Rust:   use_declaration, mod_item, extern_crate_declaration
    ///         attribute_item (#[cfg(...)], #[allow(...)], etc.)
    ///         line_comment, block_comment (//! and /* */ doc headers)
    /// Python: import_statement, import_from_statement
    ///
    /// Searched with a linear scan — acceptable for this small fixed set.
    /// If the list grows beyond ~15 entries, replace with a `match` arm or
    /// `phf_set!` to avoid the implicit O(n) assumption.
    const DISPATCH_KINDS: &[&str] = &[
        "use_declaration",
        "mod_item",
        "extern_crate_declaration",
        "attribute_item",
        "import_statement",
        "import_from_statement",
        "line_comment",
        "block_comment",
    ];

    /// Rule 9a – all top-level nodes are pure dispatch (use / mod / extern crate /
    ///           import) → Glue, or file is a known glue filename with no parsed kinds.
    ///
    /// The empty-kinds guard prevents misclassifying truly unknown files as Glue.
    pub fn is_glue(parsed: &ParsedFile, path: &Path) -> bool {
        // Empty-parse heuristic: known glue filenames, or any Rust file that
        // parsed to zero top-level kinds (empty stubs, BAML-generated placeholders,
        // comment-only files).
        if parsed.top_level_kinds.is_empty() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if matches!(
                name.as_str(),
                "lib.rs" | "mod.rs" | "app.rs" | "__init__.py"
            ) {
                return true;
            }
            // Only promote empty-parsed Rust files to Glue when the file is
            // actually empty (0 bytes). A non-empty Rust file that produced zero
            // top-level kinds most likely failed to parse or uses syntax the
            // grammar doesn't recognise — fall through to Discard rather than
            // silently swallowing it as Glue.
            return matches!(parsed.lang, crate::model::SourceLang::Rust)
                && parsed.raw_source.trim().is_empty();
        }

        // All top-level nodes are dispatch-only → Glue
        parsed
            .top_level_kinds
            .iter()
            .all(|k| DISPATCH_KINDS.contains(&k.as_str()))
    }

    /// Rule 9 – top_level_kinds contains class / type / struct / enum / impl /
    ///           function_definition / function_declaration /
    ///           decorated_definition → DomainLogic.
    ///
    /// Python decorated classes (`@dataclass`, `@attrs`) emit `decorated_definition`
    /// at the top level rather than `class_definition`.  Python and Shell modules
    /// are often function-based with no class at the top level.
    ///
    /// Node name provenance:
    /// - `class_definition`    — tree-sitter-python (all versions)
    /// - `decorated_definition`— tree-sitter-python (all versions); wraps @decorator + class/fn
    /// - `type_declaration`    — tree-sitter-go (all versions)
    /// - `function_definition` — tree-sitter-python, tree-sitter-bash
    /// - `function_declaration`— tree-sitter-go
    /// - `function_item`       — tree-sitter-rust (all versions); covers `fn` and `async fn`
    /// - `const_item`          — tree-sitter-rust; named constants and SQL query banks
    /// - `static_item`         — tree-sitter-rust; static values
    /// - `macro_definition`    — tree-sitter-rust; `macro_rules!` definitions
    /// - `struct_item`, `enum_item`, `impl_item` — tree-sitter-rust (all versions)
    pub fn is_domain_logic(parsed: &ParsedFile) -> bool {
        parsed.top_level_kinds.iter().any(|k| {
            k == "class_definition"
                || k == "type_declaration"
                || k == "struct_item"
                || k == "enum_item"
                || k == "impl_item"
                || k == "function_item"
                || k == "const_item"
                || k == "static_item"
                || k == "macro_definition"
                || k == "type_item"
                || k == "function_definition"
                || k == "function_declaration"
                || k == "decorated_definition"
        })
    }
}

/// Classify a parsed file using a priority chain.
///
/// | Priority | Rule            | Kind         | Signal  |
/// |----------|-----------------|--------------|---------|
/// | 1        | is_test_harness | TestHarness  | path    |
/// | 2        | is_fixture      | Discard      | path    |
/// | 3        | is_script       | Script       | lang    |
/// | 4        | is_spec         | Spec         | lang    |
/// | 5        | is_config       | Config       | lang    |
/// | 6        | is_port         | Port         | content |
/// | 7        | is_adapter      | Adapter      | path    |
/// | 8        | is_entrypoint   | Entrypoint   | path    |
/// | 5b       | is_typescript   | DomainLogic  | lang    |
/// | 9        | is_domain_logic | DomainLogic  | content |
/// | 9a       | is_glue         | Glue         | content |
/// | --       | fallthrough     | Discard      | --      |
pub fn classify(parsed: &ParsedFile, path: &Path) -> ItemKind {
    // Rule 1: test, spec, and fuzz paths are test harnesses.
    if rules::is_test_harness(path) {
        return ItemKind::TestHarness;
    }
    // Rule 2: fixture paths are discarded.
    if rules::is_fixture(path) {
        return ItemKind::Discard;
    }
    // Rule 3: shell sources are scripts.
    if rules::is_script(parsed) {
        return ItemKind::Script;
    }
    // Rule 4: Markdown sources are specifications.
    if rules::is_spec(parsed) {
        return ItemKind::Spec;
    }
    // Rule 5: data and tool configuration formats are configuration.
    if rules::is_config(parsed) {
        return ItemKind::Config;
    }
    // Rule 6: interface-like declarations define ports.
    if rules::is_port(parsed) {
        return ItemKind::Port;
    }
    // Rule 7: integration-oriented paths identify adapters.
    if rules::is_adapter(path) {
        return ItemKind::Adapter;
    }
    // 8 – Entrypoint before TS catch-all so main.ts / cmd/*.ts classify correctly
    if rules::is_entrypoint(parsed, path) {
        return ItemKind::Entrypoint;
    }
    // 5b – TypeScript catch-all fires after path-based Port/Adapter and Entrypoint
    // detection so that TS files in cmd/ or named main.ts are not misclassified as
    // DomainLogic. Without tree-sitter-typescript, all TS files fall here.
    if rules::is_typescript(parsed) {
        return ItemKind::DomainLogic;
    }
    // Rule 9: files with owned declarations contain domain logic.
    if rules::is_domain_logic(parsed) {
        return ItemKind::DomainLogic;
    }
    // Rule 9a: dispatch-only or empty glue files contain no owned logic.
    if rules::is_glue(parsed, path) {
        return ItemKind::Glue;
    }
    // 10 fallback
    ItemKind::Discard
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::SourceLang;
    use crate::scanner::parser::ParsedFile;

    fn make_parsed(
        path: &str,
        lang: SourceLang,
        top_level_kinds: Vec<&str>,
        raw_source: &str,
    ) -> (ParsedFile, PathBuf) {
        let pb = PathBuf::from(path);
        let parsed = ParsedFile {
            path: pb.clone(),
            lang,
            top_level_kinds: top_level_kinds.into_iter().map(String::from).collect(),
            raw_source: raw_source.to_string(),
        };
        (parsed, pb)
    }

    #[test]
    fn test_path_test_gives_test_harness() {
        let (p, path) = make_parsed("src/test_utils.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::TestHarness));
    }

    #[test]
    fn test_path_spec_gives_test_harness() {
        let (p, path) = make_parsed("src/spec_helpers.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::TestHarness));
    }

    #[test]
    fn fixture_path_gives_discard() {
        // Path has "fixture" but not "test" or "spec"
        let (p, path) = make_parsed("data/fixture_sample.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Discard));
    }

    #[test]
    fn shell_gives_script() {
        let (p, path) = make_parsed("scripts/build.sh", SourceLang::Shell, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Script));
    }

    #[test]
    fn nushell_gives_script() {
        let (p, path) = make_parsed("scripts/deploy.nu", SourceLang::Nushell, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Script));
    }

    #[test]
    fn markdown_gives_spec() {
        let (p, path) = make_parsed("docs/design.md", SourceLang::Markdown, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Spec));
    }

    #[test]
    fn toml_gives_config() {
        let (p, path) = make_parsed("Cargo.toml", SourceLang::Toml, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Config));
    }

    #[test]
    fn yaml_gives_config() {
        let (p, path) = make_parsed(".github/ci.yml", SourceLang::Yaml, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Config));
    }

    #[test]
    fn json_gives_config() {
        let (p, path) = make_parsed("config.json", SourceLang::Json, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Config));
    }

    #[test]
    fn interface_type_gives_port() {
        let (p, path) = make_parsed(
            "src/ports/storage.go",
            SourceLang::Go,
            vec!["interface_type"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Port));
    }

    #[test]
    fn protocol_stmt_gives_port() {
        let (p, path) = make_parsed(
            "src/ports/cache.py",
            SourceLang::Python,
            vec!["protocol_stmt"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Port));
    }

    #[test]
    fn adapter_path_gives_adapter() {
        let (p, path) = make_parsed("src/adapter_db.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Adapter));
    }

    #[test]
    fn backend_path_gives_adapter() {
        let (p, path) = make_parsed("src/backend/server.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Adapter));
    }

    #[test]
    fn main_path_gives_entrypoint() {
        let (p, path) = make_parsed("src/main.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Entrypoint));
    }

    #[test]
    fn class_definition_gives_domain_logic() {
        let (p, path) = make_parsed(
            "src/service.py",
            SourceLang::Python,
            vec!["class_definition"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }

    #[test]
    fn struct_item_gives_domain_logic() {
        let (p, path) = make_parsed("src/model.rs", SourceLang::Rust, vec!["struct_item"], "");
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }

    #[test]
    fn decorated_definition_gives_domain_logic() {
        // @dataclass classes emit decorated_definition, not class_definition
        let (p, path) = make_parsed(
            "lib/models/trace.py",
            SourceLang::Python,
            vec!["import_statement", "decorated_definition"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }

    #[test]
    fn init_py_with_only_imports_gives_glue() {
        let (p, path) = make_parsed(
            "lib/__init__.py",
            SourceLang::Python,
            vec!["import_statement", "import_from_statement"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn empty_init_py_gives_glue() {
        let (p, path) = make_parsed("lib/models/__init__.py", SourceLang::Python, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn typescript_gives_domain_logic() {
        let (p, path) = make_parsed("src/agent.ts", SourceLang::TypeScript, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }

    #[test]
    fn baml_gives_config() {
        let (p, path) = make_parsed("baml_src/agent.baml", SourceLang::Baml, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Config));
    }

    #[test]
    fn only_use_mod_kinds_gives_glue() {
        // top_level_kinds contains only dispatch nodes → Glue
        let (p, path) = make_parsed(
            "src/lib.rs",
            SourceLang::Rust,
            vec!["use_declaration", "mod_item"],
            "use std::fmt;\nmod inner;",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn lib_rs_with_empty_kinds_gives_glue() {
        // lib.rs that the parser emitted no top_level_kinds for → Glue by filename
        let (p, path) = make_parsed("src/lib.rs", SourceLang::Rust, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn mod_rs_with_empty_kinds_gives_glue() {
        // mod.rs outside an adapter path → Glue by filename
        // (avoid paths containing "domain" since "domain" ⊃ "main" — rule 8 would fire first)
        let (p, path) = make_parsed("src/core/mod.rs", SourceLang::Rust, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn inbox_mod_rs_gives_adapter_not_glue() {
        // /inbox/ in path triggers rule 7 (Adapter) before glue rule — correct
        let (p, path) = make_parsed("src/inbox/mod.rs", SourceLang::Rust, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Adapter));
    }

    #[test]
    fn app_rs_with_empty_kinds_gives_glue() {
        let (p, path) = make_parsed("src/app.rs", SourceLang::Rust, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Glue));
    }

    #[test]
    fn mixed_kinds_does_not_give_glue() {
        // Has a struct alongside use_declaration → DomainLogic, not Glue
        let (p, path) = make_parsed(
            "src/service.rs",
            SourceLang::Rust,
            vec!["use_declaration", "struct_item"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }

    #[test]
    fn unknown_file_gives_discard() {
        let (p, path) = make_parsed("src/thing.xyz", SourceLang::Unknown, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::Discard));
    }

    #[test]
    fn test_path_beats_fixture_path() {
        // "test" appears in path → TestHarness wins over fixture (which is also present)
        // but "fixture" appears too — since rule 1 runs first, TestHarness wins
        let (p, path) = make_parsed(
            "tests/fixtures/test_sample.py",
            SourceLang::Python,
            vec![],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::TestHarness));
    }

    #[test]
    fn adapter_beats_domain_logic() {
        // adapter path takes priority over class_definition structural signal
        let (p, path) = make_parsed(
            "src/adapter_repo.py",
            SourceLang::Python,
            vec!["class_definition"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Adapter));
    }

    // ── Conformance tests (C1–C9) ──────────────────────────────────────

    #[test]
    fn c1_deterministic() {
        let cases = [
            make_parsed("src/lib.rs", SourceLang::Rust, vec!["mod_item"], "mod x;"),
            make_parsed("src/main.py", SourceLang::Python, vec![], ""),
            make_parsed("src/agent.ts", SourceLang::TypeScript, vec![], ""),
            make_parsed("src/weird.rs", SourceLang::Rust, vec![], "unparseable"),
            make_parsed("docs/api.md", SourceLang::Markdown, vec![], "# API"),
        ];
        for (p, path) in &cases {
            let a = classify(p, path);
            let b = classify(p, path);
            assert_eq!(
                std::mem::discriminant(&a),
                std::mem::discriminant(&b),
                "classify must be deterministic for {:?}",
                path,
            );
        }
    }

    #[test]
    fn c2_all_item_kinds_reachable() {
        let cases: Vec<((ParsedFile, PathBuf), ItemKind)> = vec![
            (
                make_parsed("tests/foo.rs", SourceLang::Rust, vec![], ""),
                ItemKind::TestHarness,
            ),
            (
                make_parsed("data/fixture.py", SourceLang::Python, vec![], ""),
                ItemKind::Discard,
            ),
            (
                make_parsed("run.sh", SourceLang::Shell, vec![], ""),
                ItemKind::Script,
            ),
            (
                make_parsed("README.md", SourceLang::Markdown, vec![], ""),
                ItemKind::Spec,
            ),
            (
                make_parsed("Cargo.toml", SourceLang::Toml, vec![], ""),
                ItemKind::Config,
            ),
            (
                make_parsed("src/port.go", SourceLang::Go, vec!["interface_type"], ""),
                ItemKind::Port,
            ),
            (
                make_parsed("src/adapter_db.py", SourceLang::Python, vec![], ""),
                ItemKind::Adapter,
            ),
            (
                make_parsed("src/main.rs", SourceLang::Rust, vec![], ""),
                ItemKind::Entrypoint,
            ),
            (
                make_parsed("src/model.rs", SourceLang::Rust, vec!["struct_item"], ""),
                ItemKind::DomainLogic,
            ),
            (
                make_parsed(
                    "src/lib.rs",
                    SourceLang::Rust,
                    vec!["use_declaration"],
                    "use x;",
                ),
                ItemKind::Glue,
            ),
        ];
        let mut seen = std::collections::HashSet::new();
        for ((p, path), expected) in &cases {
            let got = classify(p, path);
            assert_eq!(
                std::mem::discriminant(&got),
                std::mem::discriminant(expected),
                "{:?}: expected {:?}, got {:?}",
                path,
                expected,
                got,
            );
            seen.insert(format!("{:?}", got));
        }
        assert!(
            seen.len() >= 9,
            "expected all 9 distinct ItemKind variants reachable, got {}",
            seen.len(),
        );
    }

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
            let (pu, pu_path) = make_parsed(upper, SourceLang::Python, vec![], "");
            let (pl, pl_path) = make_parsed(lower, SourceLang::Python, vec![], "");
            let ru = classify(&pu, &pu_path);
            let rl = classify(&pl, &pl_path);
            assert_eq!(
                std::mem::discriminant(&ru),
                std::mem::discriminant(&rl),
                "case mismatch: {:?} -> {:?}, {:?} -> {:?}",
                upper,
                ru,
                lower,
                rl,
            );
        }
    }

    #[test]
    fn c4_lang_rules_path_independent() {
        for path_str in &["src/foo.sh", "lib/bar.sh", "deep/nested/baz.sh"] {
            let (p, path) = make_parsed(path_str, SourceLang::Shell, vec![], "");
            assert!(
                matches!(classify(&p, &path), ItemKind::Script),
                "Shell file at {} should be Script",
                path_str,
            );
        }
        for path_str in &["docs/a.md", "lib/b.md", "x.md"] {
            let (p, path) = make_parsed(path_str, SourceLang::Markdown, vec![], "");
            assert!(
                matches!(classify(&p, &path), ItemKind::Spec),
                "Markdown at {} should be Spec",
                path_str,
            );
        }
    }

    #[test]
    fn c5_precedence_pairs() {
        let cases: Vec<(&str, SourceLang, Vec<&str>, &str, ItemKind)> = vec![
            // R1 > R2: path has both "test" and "fixture"
            (
                "tests/fixtures/helper.py",
                SourceLang::Python,
                vec![],
                "",
                ItemKind::TestHarness,
            ),
            // R1 > R3: test path + Shell lang
            (
                "tests/run.sh",
                SourceLang::Shell,
                vec![],
                "",
                ItemKind::TestHarness,
            ),
            // R2 > R3: fixture path + Shell lang
            (
                "data/fixture_run.sh",
                SourceLang::Shell,
                vec![],
                "",
                ItemKind::Discard,
            ),
            // R6 > R7: Port content + adapter path
            (
                "src/adapter_port.go",
                SourceLang::Go,
                vec!["interface_type"],
                "",
                ItemKind::Port,
            ),
            // R7 > TS catch-all: adapter path + TS lang
            (
                "src/adapters/client.ts",
                SourceLang::TypeScript,
                vec![],
                "",
                ItemKind::Adapter,
            ),
            // R7 > R9: adapter path + domain-logic content
            (
                "src/adapter_repo.py",
                SourceLang::Python,
                vec!["class_definition"],
                "",
                ItemKind::Adapter,
            ),
            // R9 > R9a: domain-logic content + glue-only kinds also present
            (
                "src/lib.rs",
                SourceLang::Rust,
                vec!["struct_item", "use_declaration"],
                "use x;\nstruct Foo;",
                ItemKind::DomainLogic,
            ),
        ];
        for (path_str, lang, kinds, raw, expected) in &cases {
            let (p, path) = make_parsed(path_str, lang.clone(), kinds.clone(), raw);
            let got = classify(&p, &path);
            assert_eq!(
                std::mem::discriminant(&got),
                std::mem::discriminant(expected),
                "precedence: {:?} expected {:?}, got {:?}",
                path_str,
                expected,
                got,
            );
        }
    }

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
            let (p, path) = make_parsed("", lang.clone(), vec![], "");
            let _ = classify(&p, &path);

            let (p, path) = make_parsed("", lang.clone(), vec!["struct_item"], "struct Foo;");
            let _ = classify(&p, &path);

            let (p, path) = make_parsed("src/foo.rs", lang.clone(), vec![], "");
            let _ = classify(&p, &path);
        }
    }

    #[test]
    fn c7_unknown_kinds_give_discard() {
        let (p, path) = make_parsed(
            "src/foo.rs",
            SourceLang::Rust,
            vec!["completely_made_up_kind", "another_fake_kind"],
            "some content",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Discard));
    }

    #[test]
    fn c8_nonempty_rust_zero_kinds_not_glue() {
        let contents = [
            ("fn main() {}", false),               // valid but unparsed
            ("some content parser missed", false), // invalid Rust-like text
            ("   \n\n  \t  ", true),               // whitespace-only (Glue OK)
        ];
        for (raw, expect_glue) in &contents {
            let (p, path) = make_parsed("src/mystery.rs", SourceLang::Rust, vec![], raw);
            let result = classify(&p, &path);
            if *expect_glue {
                assert!(
                    matches!(result, ItemKind::Glue),
                    "whitespace-only Rust should be Glue, got {:?}",
                    result,
                );
            } else {
                assert!(
                    !matches!(result, ItemKind::Glue),
                    "non-empty Rust with zero kinds should not be Glue, got {:?}",
                    result,
                );
            }
        }
    }

    #[test]
    fn c9_typescript_path_precedence() {
        // Adapter paths
        for path_str in &[
            "src/adapters/client.ts",
            "src/backend/api.ts",
            "src/integration/hook.ts",
            "src/provider/auth.ts",
        ] {
            let (p, path) = make_parsed(path_str, SourceLang::TypeScript, vec![], "");
            assert!(
                matches!(classify(&p, &path), ItemKind::Adapter),
                "TS at {} should be Adapter",
                path_str,
            );
        }

        // Port content wins over TS catch-all
        let (p, path) = make_parsed(
            "src/ports/repo.ts",
            SourceLang::TypeScript,
            vec!["interface_type"],
            "",
        );
        assert!(matches!(classify(&p, &path), ItemKind::Port));

        // Generic TS path still falls to DomainLogic
        let (p, path) = make_parsed("src/service.ts", SourceLang::TypeScript, vec![], "");
        assert!(matches!(classify(&p, &path), ItemKind::DomainLogic));
    }
}
