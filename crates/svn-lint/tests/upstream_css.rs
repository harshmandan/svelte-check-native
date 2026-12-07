#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Integration test: the compiler's warnings on upstream's CSS samples
//! (`packages/svelte/tests/css/samples/`), which exercise the stylesheet
//! reader, its analysis and the selector matching behind
//! `css_unused_selector`.
//!
//! Each sample is an `input.svelte`; its `_config.js` lists the warnings
//! compiling it gives (`warnings: [...]`), none when it lists none.
//! The list is read from `_config.js` with oxc, as plain data.
//!
//! The upstream clone must have the samples checked out:
//! `git -C .svelte-upstream/svelte sparse-checkout add packages/svelte/tests/css/`.
//! `SVELTE_UPSTREAM_DIR` points at another clone, as for the validator
//! samples.

use std::fs;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Argument, Expression, ObjectPropertyKind, PropertyKey, Statement};
use oxc_span::SourceType;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Diagnostic {
    code: String,
    message: String,
    start: (u32, u32),
    end: (u32, u32),
}

fn samples_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("SVELTE_UPSTREAM_DIR") {
        return PathBuf::from(root).join("packages/svelte/tests/css/samples");
    }
    let manifest = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(manifest)
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".svelte-upstream/svelte/packages/svelte/tests/css/samples")
}

/// The message without its trailing docs link (`normalize_warning`).
fn strip_link(message: &str) -> String {
    let mut lines: Vec<&str> = message.split('\n').collect();
    if lines
        .last()
        .is_some_and(|l| l.starts_with("https://svelte.dev/e/"))
    {
        lines.pop();
    }
    lines.join("\n")
}

/// A JavaScript value written as a literal.
#[derive(Debug)]
enum Value {
    String(String),
    Number(f64),
    Object(Vec<(String, Value)>),
    Array(Vec<Value>),
    Other,
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(props) => props.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn string(&self) -> String {
        match self {
            Value::String(s) => s.clone(),
            other => panic!("expected a string, found {other:?}"),
        }
    }

    fn number(&self) -> u32 {
        match self {
            Value::Number(n) => *n as u32,
            other => panic!("expected a number, found {other:?}"),
        }
    }
}

fn value(e: &Expression<'_>) -> Value {
    match e {
        Expression::StringLiteral(s) => Value::String(s.value.display().to_string()),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => Value::String(
            t.quasis
                .iter()
                .map(|q| {
                    q.value
                        .cooked
                        .as_ref()
                        .map(|c| c.display().to_string())
                        .unwrap_or_default()
                })
                .collect(),
        ),
        Expression::NumericLiteral(n) => Value::Number(n.value),
        Expression::ArrayExpression(a) => Value::Array(
            a.elements
                .iter()
                .map(|el| el.as_expression().map_or(Value::Other, value))
                .collect(),
        ),
        Expression::ObjectExpression(o) => object(o),
        _ => Value::Other,
    }
}

fn object(o: &oxc_ast::ast::ObjectExpression<'_>) -> Value {
    Value::Object(
        o.properties
            .iter()
            .filter_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let key = match &p.key {
                        PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                        PropertyKey::StaticStringLiteral(s) => s.value.display().to_string(),
                        _ => return None,
                    };
                    Some((key, value(&p.value)))
                }
                _ => None,
            })
            .collect(),
    )
}

/// The `warnings` a sample's `_config.js` expects.
fn expected_warnings(config: &str, name: &str) -> Vec<Diagnostic> {
    let alloc = Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, config, SourceType::mjs()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "{name}: _config.js does not parse"
    );
    let test_arg = parsed.program.body.iter().find_map(|s| match s {
        Statement::ExportDefaultDeclaration(d) => match d.declaration.as_expression() {
            Some(Expression::CallExpression(call)) => match call.arguments.first() {
                Some(Argument::ObjectExpression(o)) => Some(object(o)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    });
    let Some(config) = test_arg else {
        panic!("{name}: no `export default test({{...}})` in _config.js");
    };
    let Some(warnings) = config.get("warnings") else {
        return Vec::new();
    };
    let Value::Array(items) = warnings else {
        panic!("{name}: `warnings` is not an array literal");
    };
    items
        .iter()
        .map(|w| {
            let pos = |key: &str| {
                let p = w
                    .get(key)
                    .unwrap_or_else(|| panic!("{name}: warning without `{key}`"));
                (
                    p.get("line").unwrap().number(),
                    p.get("column").unwrap().number(),
                )
            };
            Diagnostic {
                code: w.get("code").unwrap().string(),
                message: strip_link(&w.get("message").unwrap().string()),
                start: pos("start"),
                end: pos("end"),
            }
        })
        .collect()
}

#[test]
fn upstream_css_samples() {
    let dir = samples_dir();
    assert!(
        dir.is_dir(),
        "upstream CSS samples not available at {}. Check them out with \
         `git -C .svelte-upstream/svelte sparse-checkout add packages/svelte/tests/css/`.",
        dir.display()
    );
    let mut names: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("input.svelte").is_file())
        .collect();
    names.sort();

    let mut failures = Vec::new();
    let mut with_warnings = 0;
    for sample in &names {
        let name = sample.file_name().unwrap().to_string_lossy().into_owned();
        let config = fs::read_to_string(sample.join("_config.js")).unwrap_or_default();
        let expected = if config.is_empty() {
            Vec::new()
        } else {
            expected_warnings(&config, &name)
        };
        if !expected.is_empty() {
            with_warnings += 1;
        }
        let source = fs::read_to_string(sample.join("input.svelte"))
            .unwrap()
            .replace("\r\n", "\n");
        let actual: Vec<Diagnostic> = svn_lint::lint_file(
            &source,
            Path::new("input.svelte"),
            None,
            svn_lint::CompatFeatures::MODERN,
        )
        .into_iter()
        .map(|w| Diagnostic {
            code: w.code.as_str().to_string(),
            message: strip_link(&w.message),
            start: (w.start_line, w.start_column),
            end: (w.end_line, w.end_column),
        })
        .collect();
        if actual != expected {
            failures.push(format!(
                "{name}:\n  expected: {expected:#?}\n  actual:   {actual:#?}"
            ));
        }
    }
    eprintln!(
        "upstream CSS samples: {} total, {with_warnings} expecting warnings, {} failing",
        names.len(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} samples differ:\n\n{}",
        failures.len(),
        names.len(),
        failures.join("\n\n")
    );
}
