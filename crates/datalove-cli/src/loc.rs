//! Lines of code in datalove sources, as `tokei` would count them if it knew
//! the languages.
//!
//! Lines are told apart with the lexer the compiler uses, so a line is code
//! when any token touches it, blank when it is whitespace alone, and comment
//! otherwise. A string or block comment over several lines is counted the way
//! the compiler reads it. A worldfile's sections are counted as the sources
//! they hold, and its separator and header lines as comments: they are about
//! the code, not code, and so are the `---` lines between a REPL test's inputs.

use rmx::std::ops::AddAssign;
use rmx::std::path::Path;

use bct::input::Source;
use datalove::datafun_pkg::package_load_worldfile::is_separator;

/// What a file holds, by its extension.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    Script,
    Module,
    RiderInterface,
    Datalit,
    Worldfile,
    Repl,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Script, Kind::Module, Kind::RiderInterface, Kind::Datalit, Kind::Worldfile, Kind::Repl];

    pub fn of_path(path: &Path) -> Option<Kind> {
        match path.extension()?.to_str()? {
            "dfs" => Some(Kind::Script),
            "dfm" => Some(Kind::Module),
            "dli" => Some(Kind::RiderInterface),
            "dlt" => Some(Kind::Datalit),
            "world" => Some(Kind::Worldfile),
            "repl" => Some(Kind::Repl),
            _ => None,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Kind::Script => "Script (.dfs)",
            Kind::Module => "Module (.dfm)",
            Kind::RiderInterface => "Rider interface (.dli)",
            Kind::Datalit => "Datalit (.dlt)",
            Kind::Worldfile => "Worldfile (.world)",
            Kind::Repl => "REPL inputs (.repl)",
        }
    }
}

/// Line counts for one file or many.
#[derive(Copy, Clone, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub files: usize,
    pub code: usize,
    pub comments: usize,
    pub blanks: usize,
}

impl Counts {
    pub fn lines(&self) -> usize {
        self.code + self.comments + self.blanks
    }
}

impl AddAssign for Counts {
    fn add_assign(&mut self, other: Counts) {
        self.files += other.files;
        self.code += other.code;
        self.comments += other.comments;
        self.blanks += other.blanks;
    }
}

/// Count the lines of one file's text, as the kind of file it is.
pub fn count_file(db: &bct::Database, kind: Kind, text: &str) -> Counts {
    let mut counts = match kind {
        Kind::Worldfile => count_worldfile(db, text),
        Kind::Repl => count_repl(db, text),
        _ => count_source(db, &text.lines().collect::<Vec<_>>()),
    };
    counts.files = 1;
    counts
}

/// Count the lines of a source the lexer reads, given as its lines.
fn count_source(db: &bct::Database, lines: &[&str]) -> Counts {
    let text = lines.join("\n");
    let newlines: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
    let line_of = |at: usize| newlines.partition_point(|&nl| nl < at);

    let mut is_code = vec![false; lines.len()];
    let source = Source::new(db, text);
    for token in bct::lexer::lex(db, source).tokens(db) {
        let span = token.span();
        let last = span.end.saturating_sub(1).max(span.start);
        for line in line_of(span.start)..=line_of(last) {
            is_code[line] = true;
        }
    }

    let mut counts = Counts::default();
    for (line, code) in lines.iter().zip(is_code) {
        if code {
            counts.code += 1;
        } else if line.trim().is_empty() {
            counts.blanks += 1;
        } else {
            counts.comments += 1;
        }
    }
    counts
}

/// Count a worldfile: each run of lines between its section headers as a
/// source, and the separators and headers as comments.
fn count_worldfile(db: &bct::Database, text: &str) -> Counts {
    let lines: Vec<&str> = text.lines().collect();
    let mut counts = Counts::default();
    let mut run_start = 0;
    let mut at = 0;
    while at < lines.len() {
        if !is_separator(lines[at]) {
            at += 1;
            continue;
        }
        counts += count_source(db, &lines[run_start..at]);
        // A separator opens a header, and the header's closing separator
        // follows it, but a worldfile cut short may stop anywhere in that.
        let header_end = (at + 3).min(lines.len());
        counts.comments += header_end - at;
        at = header_end;
        run_start = at;
    }
    counts += count_source(db, &lines[run_start..]);
    counts
}

/// Count a REPL test's inputs, each a source, with the `---` lines between
/// them as comments.
fn count_repl(db: &bct::Database, text: &str) -> Counts {
    let mut counts = Counts::default();
    let mut input = Vec::new();
    for line in text.lines() {
        if line.trim() == "---" {
            counts += count_source(db, &input);
            counts.comments += 1;
            input.clear();
        } else {
            input.push(line);
        }
    }
    counts += count_source(db, &input);
    counts
}

/// Print a table of counts by kind, with a total.
pub fn print_table(by_kind: &[(Kind, Counts)]) {
    let header = ["Files", "Lines", "Code", "Comments", "Blanks"];
    let width = 24;
    let rule = "-".repeat(width + 11 * header.len());
    println!("{rule}");
    print!("{:<width$}", " Kind");
    for h in header {
        print!("{h:>11}");
    }
    println!();
    println!("{rule}");
    let mut total = Counts::default();
    for (kind, counts) in by_kind {
        print_row(kind.label(), counts, width);
        total += *counts;
    }
    println!("{rule}");
    print_row("Total", &total, width);
    println!("{rule}");
}

fn print_row(label: &str, counts: &Counts, width: usize) {
    println!(
        " {label:<w$}{:>11}{:>11}{:>11}{:>11}{:>11}",
        counts.files, counts.lines(), counts.code, counts.comments, counts.blanks,
        w = width - 1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(kind: Kind, text: &str) -> (usize, usize, usize) {
        let db = bct::Database::default();
        let c = count_file(&db, kind, text);
        assert_eq!(c.lines(), text.lines().count());
        (c.code, c.comments, c.blanks)
    }

    #[test]
    fn source_lines() {
        let text = "// A comment.\n\nlet x = 1 // Trailing.\n  \n/* A\n /* nested */\n block. */ let y = 2\n";
        assert_eq!(counts(Kind::Script, text), (2, 3, 2));
    }

    #[test]
    fn multiline_string_is_code() {
        let text = "let s = \"one\n// not a comment\n\"\n";
        assert_eq!(counts(Kind::Script, text), (3, 0, 0));
    }

    #[test]
    fn worldfile_sections() {
        let text = "// engines: all\n----------\nmodule a/b/c\n----------\n\nfun f(): u32\n  ret 1 // One.\nend fun\n\n----------\nscriptunit-fragment\n----------\n// Say.\ndebuglog f()\n";
        assert_eq!(counts(Kind::Worldfile, text), (4, 8, 2));
    }

    #[test]
    fn repl_inputs() {
        assert_eq!(counts(Kind::Repl, "let x = 42\n---\n// Look.\nx\n"), (2, 2, 0));
    }

    #[test]
    fn worldfile_cut_short() {
        assert_eq!(counts(Kind::Worldfile, "----------\nmodule a/b/c\n"), (0, 2, 0));
    }
}
