//! Worldfile parsing and loading.
//!
//! A worldfile is a text format for defining multiple modules and script units
//! in a single file. This format is primarily used for testing the compiler
//! and language runtime.
//!
//! # Format
//!
//! A worldfile consists of sections separated by `----------` lines. Each section
//! has a header line specifying its type, followed by another separator, then the
//! section content.
//!
//! ```text
//! ----------
//! <section-header>
//! ----------
//! <content>
//! ```
//!
//! # Section Types
//!
//! ## Module Sections
//!
//! Define a module with source code:
//!
//! | Header | Description |
//! |--------|-------------|
//! | `module lib/pkg/mod` | Initial module definition |
//! | `module-add lib/pkg/mod` | Add module (memoization tests) |
//! | `module-remove lib/pkg/mod` | Remove module (memoization tests) |
//! | `module-change-ws lib/pkg/mod` | Whitespace-only change |
//! | `module-change-ast lib/pkg/mod` | AST change, same types |
//! | `module-change-ty lib/pkg/mod` | Type-level change |
//!
//! ## Script Sections
//!
//! | Header | Description |
//! |--------|-------------|
//! | `scriptunit-fragment [id]` | Script with statements |
//! | `scriptunit-expr [id]` | Single expression |
//! | `script` | Legacy alias for `scriptunit-fragment` |
//!
//! Script units are numbered from 1 in the order they appear. A header may
//! name its unit's id, for whoever reads the file, and the parser checks it is
//! that unit's number.
//!
//! ## REPL Sections
//!
//! | Header | Description |
//! |--------|-------------|
//! | `repl-command` | A REPL command, like `/reset`, as a saved REPL session holds |
//!
//! # Example
//!
//! ```text
//! ----------
//! module sys/std/u32
//! ----------
//!
//! fun add(x: u32, y: u32): u32
//!     ret x + y
//! end fun
//!
//! ----------
//! scriptunit-fragment
//! ----------
//!
//! require module sys/std/u32
//! import u32.add
//! debuglog add(1, 2)
//! ```

use rmx::prelude::*;
use rmx::std::collections::BTreeMap;
use rmx::std::io::Read;

use crate::package_load::{PackageWorld, Package, PackageModule};

// ============================================================================
// Module Path
// ============================================================================

/// A fully-qualified module path: `library/package/module`.
///
/// The library is `sys` for the standard library, `local` for a workspace's
/// own packages, or any other name a worldfile gives one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModulePath {
    pub library: String,
    pub package: String,
    pub module: String,
}

impl ModulePath {
    /// Create a new module path.
    pub fn new(library: impl Into<String>, package: impl Into<String>, module: impl Into<String>) -> Self {
        Self {
            library: library.into(),
            package: package.into(),
            module: module.into(),
        }
    }

    /// Parse a module path from `library/package/module` format.
    pub fn parse(path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() == 3 {
            Some(Self::new(parts[0], parts[1], parts[2]))
        } else {
            None
        }
    }

    /// Format as `library/package/module`.
    pub fn to_path_string(&self) -> String {
        format!("{}/{}/{}", self.library, self.package, self.module)
    }
}

impl std::fmt::Display for ModulePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.library, self.package, self.module)
    }
}

// ============================================================================
// Section Types
// ============================================================================

/// The type of action a module section represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleSectionKind {
    /// Initial module definition.
    Module,
    /// Add a new module (for memoization tests).
    Add,
    /// Remove an existing module (for memoization tests).
    Remove,
    /// Change with whitespace-only changes (for memoization tests).
    ChangeWs,
    /// Change with AST changes but same types (for memoization tests).
    ChangeAst,
    /// Change with type-level changes (for memoization tests).
    ChangeTy,
}

impl ModuleSectionKind {
    /// Returns the header prefix for this section kind.
    pub fn header_prefix(&self) -> &'static str {
        match self {
            ModuleSectionKind::Module => "module",
            ModuleSectionKind::Add => "module-add",
            ModuleSectionKind::Remove => "module-remove",
            ModuleSectionKind::ChangeWs => "module-change-ws",
            ModuleSectionKind::ChangeAst => "module-change-ast",
            ModuleSectionKind::ChangeTy => "module-change-ty",
        }
    }

    /// Whether this section kind includes source content.
    pub fn has_source(&self) -> bool {
        !matches!(self, ModuleSectionKind::Remove)
    }
}

/// A section in a worldfile.
#[derive(Debug, Clone)]
pub enum WorldfileSection {
    /// Initial module definition.
    Module {
        library: String,
        package: String,
        module: String,
        source: String,
    },
    /// Add a new module (for memoization tests).
    ModuleAdd {
        library: String,
        package: String,
        module: String,
        source: String,
    },
    /// Remove an existing module (for memoization tests).
    ModuleRemove {
        library: String,
        package: String,
        module: String,
    },
    /// Change module with whitespace-only changes (for memoization tests).
    ModuleChangeWs {
        library: String,
        package: String,
        module: String,
        source: String,
    },
    /// Change module with AST changes but same types (for memoization tests).
    ModuleChangeAst {
        library: String,
        package: String,
        module: String,
        source: String,
    },
    /// Change module with type-level changes (for memoization tests).
    ModuleChangeTy {
        library: String,
        package: String,
        module: String,
        source: String,
    },
    /// A data file, as a `.dlt` beside a package's modules: `data lib/pkg/name`.
    Data {
        library: String,
        package: String,
        name: String,
        source: String,
    },
    /// Script unit containing statements (let/var/fun declarations, control flow).
    ScriptFragment {
        source: String,
    },
    /// Script unit containing a single expression.
    ScriptExpr {
        source: String,
    },
    /// Rider interface definition (native function signatures).
    Rider {
        name: String,
        source: String,
    },
    /// A REPL command, as typed. Only a saved REPL session has these.
    ReplCommand {
        source: String,
    },
}

impl WorldfileSection {
    /// Create a module section from a path and source.
    pub fn module(path: ModulePath, source: String) -> Self {
        Self::Module {
            library: path.library,
            package: path.package,
            module: path.module,
            source,
        }
    }

    /// Get the module path if this is a module-related section.
    pub fn module_path(&self) -> Option<ModulePath> {
        match self {
            WorldfileSection::Module { library, package, module, .. }
            | WorldfileSection::ModuleAdd { library, package, module, .. }
            | WorldfileSection::ModuleRemove { library, package, module }
            | WorldfileSection::ModuleChangeWs { library, package, module, .. }
            | WorldfileSection::ModuleChangeAst { library, package, module, .. }
            | WorldfileSection::ModuleChangeTy { library, package, module, .. } => {
                Some(ModulePath::new(library.C(), package.C(), module.C()))
            }
            WorldfileSection::Data { .. }
            | WorldfileSection::ScriptFragment { .. }
            | WorldfileSection::ScriptExpr { .. }
            | WorldfileSection::Rider { .. }
            | WorldfileSection::ReplCommand { .. } => None,
        }
    }

    /// Get the source code if this section has source.
    pub fn source(&self) -> Option<&str> {
        match self {
            WorldfileSection::Module { source, .. }
            | WorldfileSection::ModuleAdd { source, .. }
            | WorldfileSection::ModuleChangeWs { source, .. }
            | WorldfileSection::ModuleChangeAst { source, .. }
            | WorldfileSection::ModuleChangeTy { source, .. }
            | WorldfileSection::ScriptFragment { source }
            | WorldfileSection::ScriptExpr { source }
            | WorldfileSection::Data { source, .. }
            | WorldfileSection::Rider { source, .. }
            | WorldfileSection::ReplCommand { source } => Some(source),
            WorldfileSection::ModuleRemove { .. } => None,
        }
    }

    /// Get the section kind for module sections, or None for script sections.
    pub fn module_section_kind(&self) -> Option<ModuleSectionKind> {
        match self {
            WorldfileSection::Module { .. } => Some(ModuleSectionKind::Module),
            WorldfileSection::ModuleAdd { .. } => Some(ModuleSectionKind::Add),
            WorldfileSection::ModuleRemove { .. } => Some(ModuleSectionKind::Remove),
            WorldfileSection::ModuleChangeWs { .. } => Some(ModuleSectionKind::ChangeWs),
            WorldfileSection::ModuleChangeAst { .. } => Some(ModuleSectionKind::ChangeAst),
            WorldfileSection::ModuleChangeTy { .. } => Some(ModuleSectionKind::ChangeTy),
            WorldfileSection::Data { .. }
            | WorldfileSection::ScriptFragment { .. }
            | WorldfileSection::ScriptExpr { .. }
            | WorldfileSection::Rider { .. }
            | WorldfileSection::ReplCommand { .. } => None,
        }
    }

    /// Returns the section type as a string (for display/logging).
    pub fn section_type_str(&self) -> &'static str {
        match self {
            WorldfileSection::Module { .. } => "module",
            WorldfileSection::ModuleAdd { .. } => "module-add",
            WorldfileSection::ModuleRemove { .. } => "module-remove",
            WorldfileSection::ModuleChangeWs { .. } => "module-change-ws",
            WorldfileSection::ModuleChangeAst { .. } => "module-change-ast",
            WorldfileSection::ModuleChangeTy { .. } => "module-change-ty",
            WorldfileSection::ScriptFragment { .. } => "scriptunit-fragment",
            WorldfileSection::ScriptExpr { .. } => "scriptunit-expr",
            WorldfileSection::Data { .. } => "data",
            WorldfileSection::Rider { .. } => "rider",
            WorldfileSection::ReplCommand { .. } => "repl-command",
        }
    }

    /// The header line that introduces this section, as the parser reads it.
    pub fn header(&self) -> String {
        match self {
            WorldfileSection::Data { library, package, name, .. } => {
                format!("data {library}/{package}/{name}")
            }
            WorldfileSection::Rider { name, .. } => format!("rider {name}"),
            WorldfileSection::ScriptFragment { .. }
            | WorldfileSection::ScriptExpr { .. }
            | WorldfileSection::ReplCommand { .. } => self.section_type_str().S(),
            _ => {
                let path = self.module_path().expect("every other section is a module section");
                format!("{} {path}", self.section_type_str())
            }
        }
    }

    /// Returns true if this is a module-related section.
    pub fn is_module_section(&self) -> bool {
        self.module_path().is_some()
    }

    /// Returns true if this is a script-related section.
    pub fn is_script_section(&self) -> bool {
        matches!(self, WorldfileSection::ScriptFragment { .. } | WorldfileSection::ScriptExpr { .. })
    }

    /// Returns true if this is a rider section.
    pub fn is_rider_section(&self) -> bool {
        matches!(self, WorldfileSection::Rider { .. })
    }
}

// ============================================================================
// Result Types
// ============================================================================

/// Result of loading a worldfile that may contain both modules and a script.
pub struct WorldfileWithScript {
    pub package_world: PackageWorld,
    pub script: Option<String>,
}

/// Result of parsing a worldfile into sections.
pub struct ParsedWorldfile {
    pub sections: Vec<WorldfileSection>,
    /// How many lines of the file come before each section's source, one
    /// per section.
    ///
    /// A section's source is a text of its own, so what is said about a line
    /// of it counts from the section; this is what makes it the file's line.
    pub line_offsets: Vec<usize>,
}

// ============================================================================
// Public Loading Functions
// ============================================================================

/// Load a package world from a worldfile format byte stream.
///
/// This function parses only `module` sections and ignores script sections.
/// For worldfiles that may contain scripts, use [`load_worldfile_with_script`].
pub fn load_world_from_worldfile(reader: impl Read) -> AnyResult<PackageWorld> {
    let result = load_worldfile_with_script(reader)?;
    Ok(result.package_world)
}

/// Load a worldfile that may contain both modules and a script.
///
/// Parses `module` and `script`/`scriptunit-fragment` sections. The script
/// content is returned separately from the package world.
pub fn load_worldfile_with_script(mut reader: impl Read) -> AnyResult<WorldfileWithScript> {
    let mut content = String::new();
    reader.read_to_string(&mut content)?;

    let parsed = parse_worldfile_to_sections(&content)?;

    let mut libraries = BTreeMap::new();
    let mut script = None;

    for section in parsed {
        match section {
            WorldfileSection::Module { library, package, module, source } => {
                insert_module(&mut libraries, &library, &package, &module, source);
            }
            WorldfileSection::Data { library, package, name, source } => {
                let pkg = package_entry(&mut libraries, &library, &package);
                pkg.data.insert(name.C(), PackageModule {
                    path: format!("{library}/{package}/{name}.dlt").into(),
                    name,
                    text: source,
                });
            }
            WorldfileSection::ScriptFragment { source } => {
                script = Some(source);
            }
            // Ignore other section types for this loader.
            _ => {}
        }
    }

    Ok(WorldfileWithScript {
        package_world: PackageWorld { libraries },
        script,
    })
}

/// Parse a worldfile into sections without building a PackageWorld.
///
/// This is the most general parsing function, returning all section types.
/// Useful for testing infrastructure that needs to process all sections.
pub fn parse_worldfile_sections(mut reader: impl Read) -> AnyResult<ParsedWorldfile> {
    let mut content = String::new();
    reader.read_to_string(&mut content)?;

    let (sections, line_offsets) = parse_worldfile_with_offsets(&content)?;
    Ok(ParsedWorldfile { sections, line_offsets })
}

/// Write sections out as a worldfile, the inverse of [`parse_worldfile_sections`].
///
/// A section's source cannot hold a line the parser would take for a
/// separator, since nothing in the format escapes one, so that is an error.
pub fn write_worldfile(sections: &[WorldfileSection]) -> AnyResult<String> {
    let mut out = String::new();
    for section in sections {
        let header = section.header();
        out.push_str(&format!("----------\n{header}\n----------\n"));
        if let Some(source) = section.source() {
            if let Some(line) = source.lines().find(|line| is_separator(line)) {
                bail!("the source of section '{header}' has a line the format reads as a separator: '{line}'");
            }
            out.push('\n');
            out.push_str(source.trim_end());
            out.push_str("\n\n");
        }
    }
    Ok(out)
}

// ============================================================================
// Internal Helpers
// ============================================================================

/// Insert a module into its library's package.
fn insert_module(
    libraries: &mut BTreeMap<String, BTreeMap<String, Package>>,
    library: &str,
    package: &str,
    module: &str,
    source: String,
) {
    let pkg = package_entry(libraries, library, package);
    let path_str = format!("{}/{}/{}", library, package, module);
    pkg.modules.insert(module.S(), PackageModule {
        name: module.S(),
        path: path_str.C().into(),
        text: source,
    });
}

/// The package a section belongs to, made if this is the first to name it.
fn package_entry<'a>(
    libraries: &'a mut BTreeMap<String, BTreeMap<String, Package>>,
    library: &str,
    package: &str,
) -> &'a mut Package {
    libraries.entry(library.S()).or_default().entry(package.S())
        .or_insert_with(|| Package {
            name: package.S(),
            modules: BTreeMap::new(),
            data: BTreeMap::new(),
            rider_source: None,
            rider_path: None,
            // A worldfile carries module text and nothing else, so a package
            // out of one has no rider to name.
            rider_crate: None,
            rider_crate_dir: None,
        })
}

/// Module section header prefixes and their kinds, in order of specificity.
const MODULE_SECTION_PREFIXES: &[(&str, ModuleSectionKind)] = &[
    ("module-change-ws ", ModuleSectionKind::ChangeWs),
    ("module-change-ast ", ModuleSectionKind::ChangeAst),
    ("module-change-ty ", ModuleSectionKind::ChangeTy),
    ("module-remove ", ModuleSectionKind::Remove),
    ("module-add ", ModuleSectionKind::Add),
    ("module ", ModuleSectionKind::Module),
];

/// Parse a header line into a section kind and module path.
fn parse_module_header(header: &str) -> Option<(ModuleSectionKind, ModulePath)> {
    for (prefix, kind) in MODULE_SECTION_PREFIXES {
        if let Some(path_str) = header.strip_prefix(prefix) {
            if let Some(path) = ModulePath::parse(path_str) {
                return Some((*kind, path));
            }
        }
    }
    None
}

/// Create a WorldfileSection from a module section kind, path, and source.
fn make_module_section(kind: ModuleSectionKind, path: ModulePath, source: String) -> WorldfileSection {
    let ModulePath { library, package, module } = path;
    match kind {
        ModuleSectionKind::Module => WorldfileSection::Module { library, package, module, source },
        ModuleSectionKind::Add => WorldfileSection::ModuleAdd { library, package, module, source },
        ModuleSectionKind::Remove => WorldfileSection::ModuleRemove { library, package, module },
        ModuleSectionKind::ChangeWs => WorldfileSection::ModuleChangeWs { library, package, module, source },
        ModuleSectionKind::ChangeAst => WorldfileSection::ModuleChangeAst { library, package, module, source },
        ModuleSectionKind::ChangeTy => WorldfileSection::ModuleChangeTy { library, package, module, source },
    }
}

// ============================================================================
// Core Parser
// ============================================================================

/// Internal state for the worldfile parser.
struct Parser<'a> {
    lines: Vec<&'a str>,
    pos: usize,
    /// The id the next script unit takes.
    next_unit: usize,
}

impl<'a> Parser<'a> {
    fn new(content: &'a str) -> Self {
        Self {
            lines: content.lines().collect(),
            pos: 0,
            next_unit: 1,
        }
    }

    /// Current line number (1-indexed for error messages).
    fn line_num(&self) -> usize {
        self.pos + 1
    }

    /// Skip empty lines, returning an error if non-empty content is found before a separator.
    fn skip_to_separator(&mut self) -> AnyResult<bool> {
        while self.pos < self.lines.len() {
            let line = self.lines[self.pos];
            if is_separator(line) {
                return Ok(true);
            }
            // Comments before a section are for whoever reads the file, like
            // the engine tests' `// engines:` opt-outs.
            if !line.trim().is_empty() && !line.trim_start().starts_with("//") {
                bail!("expected '----------' separator at line {}, found '{}'", self.line_num(), line);
            }
            self.pos += 1;
        }
        Ok(false)
    }

    /// Expect and consume a separator line.
    fn expect_separator(&mut self) -> AnyResult<()> {
        if self.pos >= self.lines.len() {
            bail!("unexpected end of file, expected separator");
        }
        if !is_separator(self.lines[self.pos]) {
            bail!("expected '----------' separator at line {}, found '{}'", self.line_num(), self.lines[self.pos]);
        }
        self.pos += 1;
        Ok(())
    }

    /// Read and return the header line.
    fn read_header(&mut self) -> AnyResult<&'a str> {
        if self.pos >= self.lines.len() {
            bail!("unexpected end of file after separator");
        }
        let header = self.lines[self.pos].trim();
        if header.is_empty() {
            bail!("expected section header at line {}, found empty line", self.line_num());
        }
        self.pos += 1;
        Ok(header)
    }

    /// Read content until the next separator (or end of file).
    fn read_content(&mut self) -> String {
        let mut content_lines = Vec::new();
        while self.pos < self.lines.len() && !is_separator(self.lines[self.pos]) {
            content_lines.push(self.lines[self.pos]);
            self.pos += 1;
        }
        content_lines.join("\n")
    }

    /// Give the next script unit its id, checking the one its header names.
    fn take_unit_id(&mut self, header: &str, id: Option<&str>) -> AnyResult<()> {
        if let Some(id) = id {
            if id != self.next_unit.S() {
                bail!("section '{header}' at line {} names unit {id}, but it is unit {}", self.line_num(), self.next_unit);
            }
        }
        self.next_unit += 1;
        Ok(())
    }

    /// Parse a single section.
    fn parse_section(&mut self, header: &str) -> AnyResult<WorldfileSection> {
        // Script sections.
        if header == "script" {
            let source = self.read_content();
            self.next_unit += 1;
            return Ok(WorldfileSection::ScriptFragment { source });
        }

        if let Some(id) = script_unit_id(header, "scriptunit-fragment") {
            self.take_unit_id(header, id)?;
            let source = self.read_content();
            return Ok(WorldfileSection::ScriptFragment { source });
        }

        if header == "repl-command" {
            let source = self.read_content();
            return Ok(WorldfileSection::ReplCommand { source });
        }

        if let Some(id) = script_unit_id(header, "scriptunit-expr") {
            self.take_unit_id(header, id)?;
            let source = self.read_content();
            return Ok(WorldfileSection::ScriptExpr { source });
        }

        // Rider sections.
        if let Some(name) = header.strip_prefix("rider ") {
            let name = name.trim().S();
            let source = self.read_content();
            return Ok(WorldfileSection::Rider { name, source });
        }

        // Data sections, with the same path a module section has.
        if let Some(path) = header.strip_prefix("data ").and_then(ModulePath::parse) {
            let ModulePath { library, package, module: name } = path;
            let source = self.read_content();
            return Ok(WorldfileSection::Data { library, package, name, source });
        }

        // Module sections.
        if let Some((kind, path)) = parse_module_header(header) {
            let source = self.read_content();
            return Ok(make_module_section(kind, path, source));
        }

        // Unknown section type.
        bail!(
            "unknown section type '{}' (expected 'module', 'module-add', 'module-remove', \
             'module-change-ws', 'module-change-ast', 'module-change-ty', 'scriptunit-fragment [id]', \
             'scriptunit-expr [id]', 'repl-command', 'data', or 'rider <name>')",
            header
        );
    }
}

/// Parse worldfile content into sections.
fn parse_worldfile_to_sections(content: &str) -> AnyResult<Vec<WorldfileSection>> {
    Ok(parse_worldfile_with_offsets(content)?.0)
}

/// The same, with how many lines of the file come before each section's
/// source; see [`ParsedWorldfile::line_offsets`].
fn parse_worldfile_with_offsets(content: &str) -> AnyResult<(Vec<WorldfileSection>, Vec<usize>)> {
    let mut parser = Parser::new(content);
    let mut sections = Vec::new();
    let mut line_offsets = Vec::new();

    while parser.skip_to_separator()? {
        parser.expect_separator()?;
        let header = parser.read_header()?;
        parser.expect_separator()?;
        // The source is the lines from here to the next separator, so its
        // first line is the line after the `pos` lines before it.
        line_offsets.push(parser.pos);
        let section = parser.parse_section(header)?;
        sections.push(section);
    }

    Ok((sections, line_offsets))
}

/// The id a script unit header names, if the header is of that kind.
///
/// The outer `None` is a header of another kind, and the inner one a header
/// of this kind that names no id.
fn script_unit_id<'h>(header: &'h str, kind: &str) -> Option<Option<&'h str>> {
    let rest = header.strip_prefix(kind)?;
    if rest.is_empty() {
        return Some(None);
    }
    let id = rest.strip_prefix(' ')?.trim();
    Some(Some(id))
}

/// Whether a line is a section separator: ten or more `-` and nothing else.
pub fn is_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("----------") && trimmed.chars().all(|c| c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_says_where_its_source_starts_in_the_file() {
        let text = "// a comment\n----------\nmodule local/pkg/m\n----------\nfun f(): i32\n    ret 1\nend fun\n\n----------\nscriptunit-fragment\n----------\n\nlet x = 1\n";
        let parsed = parse_worldfile_sections(text.as_bytes()).X();
        assert_eq!(parsed.line_offsets, vec![4, 11]);

        // Line 1 of each source is that line of the file.
        let lines: Vec<&str> = text.lines().collect();
        for (section, offset) in parsed.sections.iter().zip(&parsed.line_offsets) {
            let first = section.source().X().lines().next().X();
            assert_eq!(lines[*offset], first);
        }
    }

    #[test]
    fn comments_may_precede_a_section_and_nothing_else_may() {
        let sections = parse_worldfile_to_sections("// engines: -c\n\n----------\nscriptunit-fragment\n----------\n\nlet x = 1\n").X();
        assert_eq!(sections.len(), 1);
        assert!(parse_worldfile_to_sections("engines: -c\n----------\nscriptunit-fragment\n----------\n").is_err());
    }

    #[test]
    fn a_script_unit_header_may_name_its_id_and_it_is_checked() {
        let unit = |header: &str, source: &str| fmt!("----------\n{header}\n----------\n\n{source}\n\n");
        let text = [
            unit("scriptunit-fragment 1", "let x = 1"),
            unit("repl-command", "/help"),
            unit("scriptunit-expr", "x"),
            unit("scriptunit-fragment 3", "let y = 2"),
            unit("scriptunit-expr 4", "y"),
        ].concat();
        assert_eq!(parse_worldfile_to_sections(&text).X().len(), 5);

        for bad in ["scriptunit-fragment 3", "scriptunit-expr 0", "scriptunit-fragment a"] {
            let text = [unit("scriptunit-fragment", "let x = 1"), unit(bad, "x")].concat();
            assert!(parse_worldfile_to_sections(&text).is_err(), "{bad}");
        }
        // A bare unit takes the next id, so naming an id already given fails.
        let text = [unit("scriptunit-fragment", "let x = 1"), unit("scriptunit-fragment 1", "let y = 2")].concat();
        assert!(parse_worldfile_to_sections(&text).is_err());
    }

    #[test]
    fn written_worldfiles_parse_back_to_the_same_sections() {
        let sections = vec![
            WorldfileSection::module(ModulePath::new("local", "pkg", "m"), S("fun f(): i32\n    ret 1\nend fun")),
            WorldfileSection::ModuleRemove { library: S("local"), package: S("pkg"), module: S("old") },
            WorldfileSection::Data { library: S("local"), package: S("pkg"), name: S("d"), source: S("1") },
            WorldfileSection::Rider { name: S("testlib"), source: S("native fun g(): i32") },
            WorldfileSection::ScriptFragment { source: S("let x = 1") },
            WorldfileSection::ScriptExpr { source: S("x + 1") },
            WorldfileSection::ReplCommand { source: S("/reset") },
        ];
        let text = write_worldfile(&sections).X();
        let parsed = parse_worldfile_to_sections(&text).X();

        let shape = |sections: &[WorldfileSection]| -> Vec<(String, Option<String>)> {
            sections.iter()
                .map(|section| (section.header(), section.source().map(|source| source.trim().S())))
                .collect()
        };
        assert_eq!(shape(&parsed), shape(&sections));
    }

    #[test]
    fn a_source_line_that_reads_as_a_separator_is_not_written() {
        let sections = [WorldfileSection::ScriptFragment { source: S("let x = 1\n----------") }];
        assert!(write_worldfile(&sections).is_err());
    }

    #[test]
    fn test_parse_simple_worldfile() {
        let worldfile = r#"
----------
module sys/std/bool
----------

fun foo()
end fun

----------
module local/util/utils
----------

fun bar()
end fun
"#;

        let world = load_world_from_worldfile(worldfile.as_bytes()).X();

        assert_eq!(world.libraries["sys"].len(), 1);
        assert_eq!(world.libraries["local"].len(), 1);

        let sys_std = world.libraries["sys"].get("std").X();
        assert_eq!(sys_std.modules.len(), 1);
        assert!(sys_std.modules.contains_key("bool"));

        let local_util = world.libraries["local"].get("util").X();
        assert_eq!(local_util.modules.len(), 1);
        assert!(local_util.modules.contains_key("utils"));
    }

    #[test]
    fn test_library_of_any_name() {
        let worldfile = r#"
----------
module vendor/util/strings
----------

fun foo()
end fun

----------
data vendor/util/table
----------

1
"#;

        let world = load_world_from_worldfile(worldfile.as_bytes()).X();

        assert_eq!(world.libraries.keys().collect::<Vec<_>>(), ["vendor"]);
        let vendor_util = world.libraries["vendor"].get("util").X();
        assert!(vendor_util.modules.contains_key("strings"));
        assert!(vendor_util.data.contains_key("table"));
    }

    #[test]
    fn test_multiple_modules_same_package() {
        let worldfile = r#"
----------
module sys/std/bool
----------

fun foo()
end fun

----------
module sys/std/int
----------

fun bar()
end fun
"#;

        let world = load_world_from_worldfile(worldfile.as_bytes()).X();

        assert_eq!(world.libraries["sys"].len(), 1);
        let sys_std = world.libraries["sys"].get("std").X();
        assert_eq!(sys_std.modules.len(), 2);
        assert!(sys_std.modules.contains_key("bool"));
        assert!(sys_std.modules.contains_key("int"));
    }

    #[test]
    fn test_multiple_packages_and_modules() {
        let worldfile = r#"
----------
module sys/std/bool
----------

fun bool_func()
end fun

----------
module sys/std/int
----------

fun int_func()
end fun

----------
module sys/collections/list
----------

fun list_func()
end fun

----------
module sys/collections/map
----------

fun map_func()
end fun

----------
module sys/collections/set
----------

fun set_func()
end fun
"#;

        let world = load_world_from_worldfile(worldfile.as_bytes()).X();

        // Should have 2 packages in sys library.
        assert_eq!(world.libraries["sys"].len(), 2);
        assert!(!world.libraries.contains_key("local"));

        // Check std package has 2 modules.
        let sys_std = world.libraries["sys"].get("std").X();
        assert_eq!(sys_std.modules.len(), 2);
        assert!(sys_std.modules.contains_key("bool"));
        assert!(sys_std.modules.contains_key("int"));

        // Check collections package has 3 modules.
        let sys_collections = world.libraries["sys"].get("collections").X();
        assert_eq!(sys_collections.modules.len(), 3);
        assert!(sys_collections.modules.contains_key("list"));
        assert!(sys_collections.modules.contains_key("map"));
        assert!(sys_collections.modules.contains_key("set"));
    }

    #[test]
    fn test_worldfile_with_script() {
        let worldfile = r#"
----------
module sys/std/u32
----------

fun add(x: u32, y: u32): u32
  ret x + y
end fun

----------
script
----------

require module sys/std/u32
import u32.add
let output = add(@5, @10)
"#;

        let result = load_worldfile_with_script(worldfile.as_bytes()).X();

        // Check package world.
        assert_eq!(result.package_world.libraries["sys"].len(), 1);
        let sys_std = result.package_world.libraries["sys"].get("std").X();
        assert_eq!(sys_std.modules.len(), 1);
        assert!(sys_std.modules.contains_key("u32"));

        // Check script.
        assert!(result.script.is_some());
        let script = result.script.X();
        assert!(script.contains("require module sys/std/u32"));
        assert!(script.contains("import u32.add"));
        assert!(script.contains("let output = add(@5, @10)"));
    }

    #[test]
    fn test_worldfile_without_script() {
        let worldfile = r#"
----------
module sys/std/bool
----------

fun foo()
end fun
"#;

        let result = load_worldfile_with_script(worldfile.as_bytes()).X();

        // Check package world.
        assert_eq!(result.package_world.libraries["sys"].len(), 1);

        // Check no script.
        assert!(result.script.is_none());
    }
}
