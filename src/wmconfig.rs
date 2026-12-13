//! Reads and edits newt-wm's KDL config in place.
//!
//! Every edit replaces or inserts only the bytes it has to, so comments, blank lines and
//! formatting elsewhere in the file stay exactly as they were. Parsing uses knuffel, the same
//! parser newt-wm reads its config with, so both agree on where every node is.
//!
//! The config can span several files through `include`. Later settings win, so a value is read
//! from, and written to, the last place that sets it.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use knuffel::ast::{Document, Node};
use knuffel::span::Span;

pub struct File {
    pub path: PathBuf,
    pub text: String,
    doc: Document<Span>,
    /// Saved this session, so a .bak of the original already exists.
    backed_up: bool,
}

/// Where a node sits: file index into `Config::files` and its byte span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub file: usize,
    pub start: usize,
    pub end: usize,
}

pub struct Config {
    pub files: Vec<File>,
    /// newt-wm binary used to check changes before saving. `None` checks syntax only.
    pub validator: Option<PathBuf>,
    /// Files changed by `stage` but not written yet.
    staged: Vec<usize>,
    /// Top-level nodes in merge order, with includes inlined where they appear.
    order: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl Value {
    pub fn to_kdl(&self) -> String {
        match self {
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => {
                let s = format!("{f}");
                if s.contains('.') || s.contains('e') { s } else { format!("{s}.0") }
            }
            Value::Str(s) => {
                let mut out = String::from("\"");
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        c => out.push(c),
                    }
                }
                out.push('"');
                out
            }
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, io::Error),
    Parse(PathBuf, String),
    /// newt-wm's own check rejected the change. Holds its message.
    Rejected(String),
    CannotEdit(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(p, e) => write!(f, "{}: {e}", p.display()),
            Error::Parse(p, e) => write!(f, "{} does not parse: {e}", p.display()),
            Error::Rejected(msg) => write!(f, "newt-wm rejected the change: {msg}"),
            Error::CannotEdit(msg) => write!(f, "{msg}"),
        }
    }
}

/// The config file newt-wm reads, the same way newt-wm finds it.
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NIRI_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"));
    base.join("niri/config.kdl")
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn parse(path: &Path, text: &str) -> Result<Document<Span>, Error> {
    knuffel::parse_ast::<Span>(&path.display().to_string(), text)
        .map_err(|e| Error::Parse(path.to_path_buf(), e.to_string()))
}

fn first_string_arg(node: &Node<Span>, text: &str) -> Option<String> {
    let arg = node.arguments.first()?;
    match &*arg.literal {
        knuffel::ast::Literal::String(s) => Some(s.to_string()),
        _ => {
            let span = arg.literal.span();
            Some(text[span.0..span.1].to_string())
        }
    }
}

impl Config {
    pub fn load(main: &Path) -> Result<Self, Error> {
        let mut config = Config { files: Vec::new(), validator: validator(), order: Vec::new(), staged: Vec::new() };
        let mut seen = HashSet::new();
        config.load_file(main, &mut seen)?;
        Ok(config)
    }

    /// Re-reads every file from disk, so hand edits made while the app is open are never
    /// overwritten. Keeps track of which files already have a backup.
    pub fn reload(&mut self) -> Result<(), Error> {
        let mut fresh = Config::load(&self.files[0].path)?;
        for f in &mut fresh.files {
            f.backed_up = self.files.iter().any(|o| o.path == f.path && o.backed_up);
        }
        fresh.validator = self.validator.take();
        *self = fresh;
        Ok(())
    }

    fn load_file(&mut self, path: &Path, seen: &mut HashSet<PathBuf>) -> Result<(), Error> {
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if !seen.insert(key) {
            return Ok(()); // include loop; newt-wm reports it, we just stop
        }
        let text = fs::read_to_string(path).map_err(|e| Error::Io(path.to_path_buf(), e))?;
        let doc = parse(path, &text)?;
        let idx = self.files.len();
        let includes: Vec<(usize, Option<String>)> = doc
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let inc = (&**n.node_name == "include").then(|| first_string_arg(n, &text)).flatten();
                (i, inc)
            })
            .collect();
        self.files.push(File { path: path.to_path_buf(), text, doc, backed_up: false });

        for (i, inc) in includes {
            match inc {
                None => self.order.push((idx, i)),
                Some(target) => {
                    let resolved = resolve_include(path, &target);
                    match self.load_file(&resolved, seen) {
                        // Missing includes are newt-wm's problem to report, not ours.
                        Err(Error::Io(_, e)) if e.kind() == io::ErrorKind::NotFound => {}
                        other => other?,
                    }
                }
            }
        }
        Ok(())
    }

    fn node(&self, file: usize, path_in_file: &[usize]) -> &Node<Span> {
        let mut node: &Node<Span> = &self.files[file].doc.nodes[path_in_file[0]];
        for &i in &path_in_file[1..] {
            node = &node.children.as_ref().unwrap()[i];
        }
        node
    }

    /// Every node at `path` in merge order, as (file, index path within that file).
    fn find_all(&self, path: &[&str]) -> Vec<(usize, Vec<usize>)> {
        let mut out = Vec::new();
        for &(file, top) in &self.order {
            let node = &self.files[file].doc.nodes[top];
            if !seg_matches(node, path[0]) {
                continue;
            }
            let mut stack: Vec<(&Node<Span>, Vec<usize>)> = vec![(&**node, vec![top])];
            for name in &path[1..] {
                let mut next = Vec::new();
                for (n, idx) in stack {
                    if let Some(children) = &n.children {
                        for (ci, c) in children.iter().enumerate() {
                            if seg_matches(c, name) {
                                let mut p = idx.clone();
                                p.push(ci);
                                next.push((&**c, p));
                            }
                        }
                    }
                }
                stack = next;
            }
            out.extend(stack.into_iter().map(|(_, p)| (file, p)));
        }
        out
    }

    fn location(&self, file: usize, idx: &[usize]) -> Location {
        let span = self.span_of(file, idx);
        Location { file, start: span.0, end: span.1 }
    }

    fn span_of(&self, file: usize, idx: &[usize]) -> Span {
        let mut node = &self.files[file].doc.nodes[idx[0]];
        for &i in &idx[1..] {
            node = &node.children.as_ref().unwrap()[i];
        }
        node.span().clone()
    }

    /// The node that decides this setting (the last one), if any.
    pub fn effective(&self, path: &[&str]) -> Option<Location> {
        self.find_all(path).last().map(|(f, idx)| self.location(*f, idx))
    }

    /// The first argument of the last node at `path`, as written in the file.
    pub fn raw_value(&self, path: &[&str]) -> Option<(String, Location)> {
        let (file, idx) = self.find_all(path).pop()?;
        let node = self.node(file, &idx);
        let loc = self.location(file, &idx);
        let text = &self.files[file].text;
        let arg = node.arguments.first()?;
        let value = match &*arg.literal {
            knuffel::ast::Literal::String(s) => s.to_string(),
            _ => {
                let span = arg.literal.span();
                text[span.0..span.1].to_string()
            }
        };
        Some((value, loc))
    }

    /// A flag node such as `off` or `invert` is on when any file sets it.
    pub fn flag(&self, path: &[&str]) -> Option<Location> {
        self.effective(path)
    }

    pub fn line_of(&self, loc: Location) -> usize {
        self.files[loc.file].text[..loc.start].matches('\n').count() + 1
    }

    pub fn file_name(&self, file: usize) -> String {
        self.files[file]
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    // ---- edits: each returns the new text for one file -------------------------------------

    /// Sets the value of `path`, where it is set now, or adds it.
    pub fn plan_set(&self, path: &[&str], value: &Value) -> Result<Vec<(usize, String)>, Error> {
        let literal = value.to_kdl();
        if let Some((file, idx)) = self.find_all(path).pop() {
            let node = self.node(file, &idx);
            let text = &self.files[file].text;
            let new = match node.arguments.first() {
                Some(arg) => {
                    let s = arg.literal.span();
                    splice_keeping_comment_column(text, s.0, s.1, &literal)
                }
                None => {
                    let s = node.node_name.span();
                    splice(text, s.1, s.1, &format!(" {literal}"))
                }
            };
            return Ok(vec![(file, new)]);
        }
        self.plan_insert(path, &format!("{} {literal}", path[path.len() - 1]))
    }

    /// Replaces a whole node's name, arguments and properties with `line` (for nodes such as
    /// `position x=0 y=0`), or adds it. Trailing comments and children stay.
    pub fn plan_set_node(&self, path: &[&str], line: &str) -> Result<Vec<(usize, String)>, Error> {
        if let Some((file, idx)) = self.find_all(path).pop() {
            let node = self.node(file, &idx);
            let start = node.node_name.span().0;
            let mut end = node.node_name.span().1;
            for a in &node.arguments {
                end = end.max(a.literal.span().1);
            }
            for (k, v) in &node.properties {
                end = end.max(k.span().1).max(v.literal.span().1);
            }
            let text = &self.files[file].text;
            return Ok(vec![(file, splice_keeping_comment_column(text, start, end, line))]);
        }
        self.plan_insert(path, line)
    }

    /// The first argument of every top-level node called `name`, in merge order
    /// (for example every `output "..."` section).
    pub fn section_args(&self, name: &str) -> Vec<String> {
        self.order
            .iter()
            .filter_map(|&(f, i)| {
                let n = &self.files[f].doc.nodes[i];
                (&**n.node_name == name).then(|| first_string_arg(n, &self.files[f].text)).flatten()
            })
            .collect()
    }

    /// Turns a flag node on (adds it) or off (comments out every copy).
    pub fn plan_flag(&self, path: &[&str], on: bool) -> Result<Vec<(usize, String)>, Error> {
        let hits = self.find_all(path);
        if on {
            if !hits.is_empty() {
                return Ok(Vec::new());
            }
            return self.plan_insert(path, path[path.len() - 1]);
        }
        // Group by file and apply from the end so earlier offsets stay valid.
        let mut per_file: Vec<(usize, Vec<usize>)> = Vec::new();
        for (file, idx) in &hits {
            let start = self.span_of(*file, idx).0;
            match per_file.iter_mut().find(|(f, _)| f == file) {
                Some((_, v)) => v.push(start),
                None => per_file.push((*file, vec![start])),
            }
        }
        Ok(per_file
            .into_iter()
            .map(|(file, mut starts)| {
                starts.sort_unstable_by(|a, b| b.cmp(a));
                let mut text = self.files[file].text.clone();
                for start in starts {
                    // Alone on its line: a normal comment, like the examples in the docs.
                    // Sharing a line with other nodes: KDL's node comment, which hides just it.
                    let marker = if line_prefix_is_blank(&text, start) { "// " } else { "/-" };
                    text.insert_str(start, marker);
                }
                (file, text)
            })
            .collect())
    }

    /// Adds `line` (a node without trailing newline) at `path`, creating parent sections.
    fn plan_insert(&self, path: &[&str], line: &str) -> Result<Vec<(usize, String)>, Error> {
        // Find the deepest existing parent.
        for depth in (1..path.len()).rev() {
            if let Some((file, idx)) = self.find_all(&path[..depth]).pop() {
                let block = nest(&path[depth..path.len() - 1], line);
                let text = &self.files[file].text;
                let span = self.span_of(file, &idx);
                let node = self.node(file, &idx);
                return Ok(vec![(file, insert_child(text, span, node.children.is_some(), &block)?)]);
            }
        }
        // Nothing at all: append to the main file, after its includes, so it wins.
        let block = nest(&path[..path.len() - 1], line);
        let text = &self.files[0].text;
        let mut new = text.clone();
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        new.push('\n');
        new.push_str(&block);
        new.push('\n');
        Ok(vec![(0, new)])
    }

    /// Applies a plan in memory only, so several edits can build on each other before one
    /// `apply`. `take_staged` returns the combined result.
    pub fn stage(&mut self, plan: Vec<(usize, String)>) -> Result<(), Error> {
        for (file, text) in plan {
            let f = &mut self.files[file];
            f.doc = parse(&f.path, &text)?;
            f.text = text;
            if !self.staged.contains(&file) {
                self.staged.push(file);
            }
        }
        Ok(())
    }

    pub fn take_staged(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.staged)
            .into_iter()
            .map(|f| (f, self.files[f].text.clone()))
            .collect()
    }

    /// Checks the planned change with newt-wm, then writes it. Keeps a `.bak` of each file
    /// as it was before this session's first change to it.
    pub fn apply(&mut self, plan: Vec<(usize, String)>) -> Result<(), Error> {
        if plan.is_empty() {
            return Ok(());
        }
        for (file, text) in &plan {
            parse(&self.files[*file].path, text)?;
        }
        validate(&self.files, &plan, self.validator.as_deref())?;
        for (file, text) in plan {
            let f = &mut self.files[file];
            let real = fs::canonicalize(&f.path).map_err(|e| Error::Io(f.path.clone(), e))?;
            if !f.backed_up {
                let bak = with_suffix(&real, ".bak");
                fs::copy(&real, &bak).map_err(|e| Error::Io(bak.clone(), e))?;
                f.backed_up = true;
            }
            // Write next to the real file and rename, so newt-wm never reads half a file.
            // Canonicalizing first keeps a stow symlink a symlink.
            let tmp = with_suffix(&real, ".newt-settings.tmp");
            fs::write(&tmp, &text).map_err(|e| Error::Io(tmp.clone(), e))?;
            fs::rename(&tmp, &real).map_err(|e| Error::Io(real.clone(), e))?;
            f.doc = parse(&f.path, &text)?;
            f.text = text;
        }
        Ok(())
    }
}

/// A path segment is a node name, optionally followed by a quoted first argument that must
/// match (case-insensitively, as newt-wm matches output names): `output "DP-1"`.
fn seg_matches(node: &Node<Span>, seg: &str) -> bool {
    let (name, arg) = match seg.split_once(' ') {
        Some((n, a)) => (n, Some(a.trim().trim_matches('"'))),
        None => (seg, None),
    };
    if &**node.node_name != name {
        return false;
    }
    match arg {
        None => true,
        Some(want) => match node.arguments.first().map(|a| &*a.literal) {
            Some(knuffel::ast::Literal::String(s)) => s.eq_ignore_ascii_case(want),
            _ => false,
        },
    }
}

/// Quotes a string for use in a path segment or KDL text.
pub fn quote(s: &str) -> String {
    Value::Str(s.to_string()).to_kdl()
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn resolve_include(from: &Path, target: &str) -> PathBuf {
    let p = if let Some(rest) = target.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(target)
    };
    if p.is_absolute() {
        p
    } else {
        from.parent().unwrap_or(Path::new(".")).join(p)
    }
}

fn splice(text: &str, start: usize, end: usize, with: &str) -> String {
    let mut s = String::with_capacity(text.len() + with.len());
    s.push_str(&text[..start]);
    s.push_str(with);
    s.push_str(&text[end..]);
    s
}

/// Like `splice`, but if spaces and a `//` comment follow, the comment stays in its column.
fn splice_keeping_comment_column(text: &str, start: usize, end: usize, with: &str) -> String {
    let after = &text[end..];
    let spaces = after.len() - after.trim_start_matches(' ').len();
    if spaces > 0 && after[spaces..].starts_with("//") {
        let old_len = end - start;
        let pad = (spaces + old_len).saturating_sub(with.len()).max(1);
        return splice(text, start, end + spaces, &format!("{with}{}", " ".repeat(pad)));
    }
    splice(text, start, end, with)
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |i| i + 1)
}

fn line_prefix_is_blank(text: &str, pos: usize) -> bool {
    text[line_start(text, pos)..pos].trim().is_empty()
}

fn indent_of(text: &str, pos: usize) -> &str {
    let ls = line_start(text, pos);
    let line = &text[ls..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// `sections = [a, b]`, `line = "x 1"` gives "a {\n    b {\n        x 1\n    }\n}".
fn nest(sections: &[&str], line: &str) -> String {
    let mut out = String::new();
    for (d, s) in sections.iter().enumerate() {
        out.push_str(&"    ".repeat(d));
        out.push_str(s);
        out.push_str(" {\n");
    }
    out.push_str(&"    ".repeat(sections.len()));
    out.push_str(line);
    for d in (0..sections.len()).rev() {
        out.push('\n');
        out.push_str(&"    ".repeat(d));
        out.push('}');
    }
    out
}

/// Inserts `block` as the last child of the node spanning `span`.
fn insert_child(text: &str, span: Span, has_children: bool, block: &str) -> Result<String, Error> {
    let node_text = &text[span.0..span.1];
    if !has_children {
        // `name args` with no braces: add a block after it.
        let end = span.0 + node_text.trim_end_matches(['\n', ';', ' ', '\t', '\r']).len();
        let end = strip_trailing_comment_end(text, span.0, end);
        return Ok(splice(text, end, end, &format!(" {{ {} }}", block.replace('\n', " "))));
    }
    let close = span.0
        + node_text
            .rfind('}')
            .ok_or_else(|| Error::CannotEdit("could not find the end of the section".into()))?;
    let indent = indent_of(text, span.0).to_string();
    let child_indent = format!("{indent}    ");
    if line_prefix_is_blank(text, close) {
        // Closing brace on its own line: add our lines just above it.
        let at = line_start(text, close);
        let mut lines = String::new();
        for l in block.lines() {
            lines.push_str(&child_indent);
            lines.push_str(l);
            lines.push('\n');
        }
        Ok(splice(text, at, at, &lines))
    } else {
        // One-line section such as `crt { mode "off"; }`. KDL v1 needs the `;` before `}`.
        let one_line = block.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        let before = text[..close].trim_end();
        let sep = if before.ends_with('{') || before.ends_with(';') { " " } else { "; " };
        let at = span.0 + text[span.0..close].trim_end().len();
        Ok(splice(text, at, close, &format!("{sep}{one_line}; ")))
    }
}

/// Nodes without children end at a newline; a trailing `// comment` belongs after our braces.
fn strip_trailing_comment_end(text: &str, start: usize, end: usize) -> usize {
    match text[start..end].find("//") {
        Some(i) => start + text[start..start + i].trim_end().len(),
        None => end,
    }
}

/// Runs `niri validate` (newt-wm keeps niri's binary name) against the planned files.
///
/// The files are copied to a scratch folder with the same layout, so a bad change never
/// touches the real config. Without a newt-wm binary the change is only syntax-checked.
fn validate(files: &[File], plan: &[(usize, String)], bin: Option<&Path>) -> Result<(), Error> {
    let Some(bin) = bin else { return Ok(()) };
    let root = files[0].path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let scratch = std::env::temp_dir().join(format!("newt-settings-check-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let result = (|| {
        for (i, f) in files.iter().enumerate() {
            // Files outside the config folder are checked where they are.
            let Ok(rel) = f.path.strip_prefix(&root) else { continue };
            let dest = scratch.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| Error::Io(parent.to_path_buf(), e))?;
            }
            let text = plan.iter().find(|(p, _)| *p == i).map_or(&f.text, |(_, t)| t);
            fs::write(&dest, text).map_err(|e| Error::Io(dest.clone(), e))?;
        }
        let main = scratch.join(files[0].path.file_name().unwrap());
        let out = Command::new(&bin)
            .arg("validate")
            .arg("-c")
            .arg(&main)
            .output()
            .map_err(|e| Error::Io(bin.to_path_buf(), e))?;
        if out.status.success() {
            Ok(())
        } else {
            let msg = String::from_utf8_lossy(&out.stderr);
            let msg = msg.replace(&scratch.display().to_string(), &root.display().to_string());
            Err(Error::Rejected(strip_ansi(msg.trim())))
        }
    })();
    let _ = fs::remove_dir_all(&scratch);
    result
}

fn validator() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NEWT_SETTINGS_VALIDATOR") {
        return Some(PathBuf::from(p));
    }
    ["niri", "newt-wm"]
        .iter()
        .find(|b| crate::panels::installed(b))
        .map(PathBuf::from)
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(files: &[(&str, &str)]) -> (tempdir::Dir, Config) {
        let dir = tempdir::Dir::new();
        for (name, text) in files {
            fs::write(dir.0.join(name), text).unwrap();
        }
        let config = Config::load(&dir.0.join(files[0].0)).unwrap();
        (dir, config)
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                use std::sync::atomic::{AtomicUsize, Ordering};
                static N: AtomicUsize = AtomicUsize::new(0);
                let p = std::env::temp_dir().join(format!(
                    "newt-settings-test-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::SeqCst)
                ));
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn only(plan: Vec<(usize, String)>) -> (usize, String) {
        assert_eq!(plan.len(), 1, "{plan:?}");
        plan.into_iter().next().unwrap()
    }

    const MAIN: &str = r#"// main config
input {
    keyboard {
        repeat-rate 30 // fast; like Hyprland
    }
}

focus-highlight {
    width 4  // thick; easy to see
}

include "theme.kdl"
"#;

    const THEME: &str = r##"focus-highlight {
    color "#00f0ff"
    width 6
}
"##;

    #[test]
    fn later_include_wins() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let (v, loc) = c.raw_value(&["focus-highlight", "width"]).unwrap();
        assert_eq!(v, "6");
        assert_eq!(c.file_name(loc.file), "theme.kdl");
        assert_eq!(c.line_of(loc), 3);
    }

    #[test]
    fn edit_changes_only_the_value() {
        let (_d, c) = setup(&[("config.kdl", MAIN)]);
        let (file, new) = only(c.plan_set(&["input", "keyboard", "repeat-rate"], &Value::Int(45)).unwrap());
        assert_eq!(file, 0);
        assert_eq!(new, MAIN.replace("repeat-rate 30", "repeat-rate 45"));
    }

    #[test]
    fn trailing_comment_keeps_its_column() {
        let text = "crt {\n    glow 0.22     // glow\n    curve 1   // c\n}\n";
        let (_d, c) = setup(&[("config.kdl", text)]);
        let (_, new) = only(c.plan_set(&["crt", "glow"], &Value::Float(0.3)).unwrap());
        assert_eq!(new, "crt {\n    glow 0.3      // glow\n    curve 1   // c\n}\n");
        let (_, new) = only(c.plan_set(&["crt", "curve"], &Value::Float(0.035)).unwrap());
        assert_eq!(new, "crt {\n    glow 0.22     // glow\n    curve 0.035 // c\n}\n");
    }

    const OUTPUTS: &str = "output \"DP-2\" {\n    mode \"3840x2160@60.000\"\n    scale 1.5\n    position x=0 y=0 // left\n}\noutput \"DP-1\" {\n    scale 1.25\n}\n";

    #[test]
    fn output_sections_are_matched_by_name() {
        let (_d, c) = setup(&[("config.kdl", OUTPUTS)]);
        assert_eq!(c.section_args("output"), ["DP-2", "DP-1"]);
        assert_eq!(c.raw_value(&["output \"dp-1\"", "scale"]).unwrap().0, "1.25");
        let (_, new) = only(c.plan_set(&["output \"DP-1\"", "scale"], &Value::Float(2.0)).unwrap());
        assert_eq!(new, OUTPUTS.replace("scale 1.25", "scale 2.0"));
        // A missing setting goes into that output's own section.
        let (_, new) = only(c.plan_set(&["output \"DP-1\"", "mode"], &Value::Str("2560x1440@59.951".into())).unwrap());
        assert_eq!(new, OUTPUTS.replace("    scale 1.25\n", "    scale 1.25\n    mode \"2560x1440@59.951\"\n"));
        // A new output gets a new section.
        let (_, new) = only(c.plan_flag(&["output \"HDMI-A-1\"", "off"], true).unwrap());
        assert_eq!(new, format!("{OUTPUTS}\noutput \"HDMI-A-1\" {{\n    off\n}}\n"));
        knuffel::parse_ast::<Span>("t", &new).unwrap();
    }

    #[test]
    fn staged_edits_combine() {
        let (_d, mut c) = setup(&[("config.kdl", OUTPUTS)]);
        let p = c.plan_set(&["output \"DP-2\"", "scale"], &Value::Float(1.75)).unwrap();
        c.stage(p).unwrap();
        let p = c.plan_set_node(&["output \"DP-1\"", "position"], "position x=2194 y=0").unwrap();
        c.stage(p).unwrap();
        let (_, text) = only(c.take_staged());
        assert!(text.contains("scale 1.75") && text.contains("position x=2194 y=0"));
        assert!(c.take_staged().is_empty());
    }

    #[test]
    fn whole_node_replace_keeps_comment() {
        let (_d, c) = setup(&[("config.kdl", OUTPUTS)]);
        let (_, new) = only(c.plan_set_node(&["output \"DP-2\"", "position"], "position x=2560 y=0").unwrap());
        assert_eq!(new, OUTPUTS.replace("position x=0 y=0 // left", "position x=2560 y=0 // left"));
        let (_, new) = only(c.plan_set_node(&["output \"DP-1\"", "position"], "position x=0 y=0").unwrap());
        assert!(new.contains("    scale 1.25\n    position x=0 y=0\n}"));
    }

    #[test]
    fn edit_goes_to_the_file_that_wins() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let (file, new) = only(c.plan_set(&["focus-highlight", "width"], &Value::Int(8)).unwrap());
        assert_eq!(c.file_name(file), "theme.kdl");
        assert_eq!(new, THEME.replace("width 6", "width 8"));
    }

    #[test]
    fn strings_are_quoted_and_escaped() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let (_, new) = only(c.plan_set(&["focus-highlight", "color"], &Value::Str("#ff2bd6".into())).unwrap());
        assert!(new.contains(r##"color "#ff2bd6""##));
        assert_eq!(Value::Str(r#"a"b\c"#.into()).to_kdl(), r#""a\"b\\c""#);
        assert_eq!(Value::Float(1.0).to_kdl(), "1.0");
        assert_eq!(Value::Float(0.35).to_kdl(), "0.35");
    }

    #[test]
    fn missing_child_is_added_to_the_last_section() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let (file, new) = only(c.plan_set(&["focus-highlight", "padding"], &Value::Int(3)).unwrap());
        assert_eq!(c.file_name(file), "theme.kdl");
        assert_eq!(new, "focus-highlight {\n    color \"#00f0ff\"\n    width 6\n    padding 3\n}\n");
    }

    #[test]
    fn missing_section_is_appended_to_main() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let (file, new) = only(c.plan_set(&["screen-filter", "crt", "mode"], &Value::Str("flat".into())).unwrap());
        assert_eq!(file, 0);
        assert_eq!(
            new,
            format!("{MAIN}\nscreen-filter {{\n    crt {{\n        mode \"flat\"\n    }}\n}}\n")
        );
    }

    #[test]
    fn nested_section_is_created_inside_existing_parent() {
        let (_d, c) = setup(&[("config.kdl", "screen-filter {\n    dim-brightness 0.35\n}\n")]);
        let (_, new) = only(c.plan_set(&["screen-filter", "crt", "glow"], &Value::Float(0.2)).unwrap());
        assert_eq!(new, "screen-filter {\n    dim-brightness 0.35\n    crt {\n        glow 0.2\n    }\n}\n");
    }

    #[test]
    fn one_line_section_gets_a_semicolon() {
        let (_d, c) = setup(&[("config.kdl", "crt { mode \"off\"; }\n")]);
        let (_, new) = only(c.plan_set(&["crt", "glow"], &Value::Float(0.2)).unwrap());
        assert_eq!(new, "crt { mode \"off\"; glow 0.2; }\n");
        knuffel::parse_ast::<Span>("t", &new).unwrap();
    }

    #[test]
    fn flag_on_and_off() {
        let text = "screen-filter {\n    invert\n    dim-brightness 0.35\n}\n";
        let (_d, c) = setup(&[("config.kdl", text), ("x.kdl", "")]);
        assert!(c.flag(&["screen-filter", "invert"]).is_some());
        let (_, off) = only(c.plan_flag(&["screen-filter", "invert"], false).unwrap());
        assert_eq!(off, text.replace("    invert", "    // invert"));
        assert!(c.plan_flag(&["screen-filter", "invert"], true).unwrap().is_empty());

        let (_d, c) = setup(&[("config.kdl", "speech {\n    volume 0\n}\n")]);
        let (_, on) = only(c.plan_flag(&["speech", "off"], true).unwrap());
        assert_eq!(on, "speech {\n    volume 0\n    off\n}\n");
    }

    #[test]
    fn flag_sharing_a_line_uses_node_comment() {
        let (_d, c) = setup(&[("config.kdl", "speech { off; volume 0; }\n")]);
        let (_, new) = only(c.plan_flag(&["speech", "off"], false).unwrap());
        assert_eq!(new, "speech { /-off; volume 0; }\n");
        assert!(knuffel::parse_ast::<Span>("t", &new).is_ok());
    }

    #[test]
    fn commented_out_nodes_are_ignored() {
        let (_d, c) = setup(&[("config.kdl", "speech {\n    // off\n    /-volume 5\n}\n")]);
        assert!(c.flag(&["speech", "off"]).is_none());
        assert!(c.raw_value(&["speech", "volume"]).is_none());
    }

    #[test]
    fn every_edit_still_parses() {
        let (_d, c) = setup(&[("config.kdl", MAIN), ("theme.kdl", THEME)]);
        let plans = [
            c.plan_set(&["input", "keyboard", "repeat-rate"], &Value::Int(50)).unwrap(),
            c.plan_set(&["zoom", "step"], &Value::Float(0.5)).unwrap(),
            c.plan_flag(&["focus-highlight", "only-when-zoomed"], true).unwrap(),
        ];
        for plan in plans {
            for (_, text) in plan {
                knuffel::parse_ast::<Span>("t", &text).unwrap();
            }
        }
    }

    #[test]
    fn apply_writes_backup_and_keeps_symlink() {
        let (d, _c) = setup(&[("real.kdl", "zoom {\n    step 1.0\n}\n")]);
        let link = d.0.join("config.kdl");
        std::os::unix::fs::symlink(d.0.join("real.kdl"), &link).unwrap();
        let mut c2 = Config::load(&link).unwrap();
        // newt-wm validation is covered by `validates_with_newt_wm`.
        c2.validator = None;
        let plan = c2.plan_set(&["zoom", "step"], &Value::Float(0.5)).unwrap();
        c2.apply(plan).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&link).unwrap(), "zoom {\n    step 0.5\n}\n");
        assert_eq!(fs::read_to_string(d.0.join("real.kdl.bak")).unwrap(), "zoom {\n    step 1.0\n}\n");
    }
}

/// Runs only when NEWT_SETTINGS_TEST_NIRI points at a newt-wm binary.
#[cfg(test)]
mod with_newt_wm {
    use super::*;

    #[test]
    fn validates_with_newt_wm() {
        let Some(bin) = std::env::var_os("NEWT_SETTINGS_TEST_NIRI") else {
            eprintln!("skipped: set NEWT_SETTINGS_TEST_NIRI to a newt-wm binary");
            return;
        };
        let dir = std::env::temp_dir().join(format!("newt-settings-nw-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.kdl"), "focus-highlight {\n    width 4\n}\ninclude \"t.kdl\"\n").unwrap();
        fs::write(dir.join("t.kdl"), "zoom {\n    step 1.0\n}\n").unwrap();
        let files: Vec<_> = ["config.kdl", "t.kdl"]
            .iter()
            .map(|n| {
                let path = dir.join(n);
                let text = fs::read_to_string(&path).unwrap();
                let doc = parse(&path, &text).unwrap();
                File { path, text, doc, backed_up: false }
            })
            .collect();
        let check = |plan: &[(usize, String)]| validate(&files, plan, Some(Path::new(&bin)));
        assert!(check(&[(1, "zoom {\n    step 0.5\n}\n".into())]).is_ok());
        let bad = check(&[(0, "focus-highlight {\n    width 500\n}\ninclude \"t.kdl\"\n".into())]);
        assert!(matches!(bad, Err(Error::Rejected(_))), "{bad:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
