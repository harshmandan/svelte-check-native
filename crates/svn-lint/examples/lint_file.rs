//! Print the lint pass's diagnostics for one component, one per line
//! (`W|E code "first message line" line:col-line:col`), for comparing
//! with the compiler's output by hand.

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: lint_file <component.svelte>");
        std::process::exit(2);
    };
    let source = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(2);
        }
    };
    let (warnings, exception) = svn_lint::lint_file_or_exception(
        &source,
        std::path::Path::new("T.svelte"),
        svn_lint::LintOptions::default(),
        svn_lint::CompatFeatures::MODERN,
    );
    if let Some(message) = exception {
        println!("X {message:?}");
    }
    for w in warnings {
        let first = w.message.lines().next().unwrap_or("");
        println!(
            "{} {} {first:?} {}:{}-{}:{}",
            if w.is_error { "E" } else { "W" },
            w.code.as_str(),
            w.start_line,
            w.start_column,
            w.end_line,
            w.end_column
        );
    }
}
