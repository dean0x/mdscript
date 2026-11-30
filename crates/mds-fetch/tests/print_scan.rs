//! The mds-fetch sources write to no standard stream and no file, and do not end the
//! process. The sender and the round driver run inside the compile of a host, and the
//! host owns its output: the CLI prints only through its own checked writers.
//!
//! The scan reads every `.rs` file under `src/` by a recursive walk and checks that each
//! declared module is a file of the walk, so a new or moved module can not stay unread.
//! In code, not in a comment or a string, it refuses the print and debug macros, the
//! standard streams, a file write and a process path.
//!
//! Controls: each refused form, planted in a child module of a fixture tree, is found;
//! the same forms in comments and strings are not; a module with no file is found.

use std::fs;
use std::path::{Path, PathBuf};

/// Macros that write to a standard stream.
const MACROS: &[&str] = &["print", "println", "eprint", "eprintln", "dbg"];

/// Names that open a standard stream or a file.
const NAMES: &[&str] = &[
    "stdout",
    "stderr",
    "Stdout",
    "Stderr",
    "File",
    "OpenOptions",
];

/// Path heads of the file system and the process: `fs::write`, `process::exit`.
const PATH_HEADS: &[&str] = &["fs", "process"];

/// The files that the walk of `src/` must read: the sender, its lookup and TLS parts,
/// and the round driver.
const KNOWN_FILES: &[&str] = &[
    "lib.rs",
    "drive.rs",
    "resolve.rs",
    "send.rs",
    "store.rs",
    "tls.rs",
];

/// The deepest directory level that the walk reads.
const MAX_DIRS: usize = 64;

/// Every `.rs` file under `root`, by its path below `root` with `/` between names, with
/// its text, in name order.
fn walk(root: &Path) -> Vec<(String, String)> {
    let mut pending: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut files = Vec::new();
    for _ in 0..MAX_DIRS {
        let Some(dir) = pending.pop() else { break };
        for entry in fs::read_dir(&dir).expect("read a source directory") {
            let path = entry.expect("read a source directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let below = path.strip_prefix(root).expect("a path below the root");
                let name = below
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                files.push((name, fs::read_to_string(&path).expect("read a source")));
            }
        }
    }
    assert!(
        pending.is_empty(),
        "the source tree nests deeper than the bound of the walk"
    );
    files.sort();
    files
}

/// `src` with the text of each comment and each string or character literal replaced by
/// spaces. Line breaks stay, so a byte offset keeps its line.
fn mask(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0usize;
            while i < chars.len() {
                let pair = (chars[i], chars.get(i + 1).copied());
                if pair == ('/', Some('*')) {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if pair == ('*', Some('/')) {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(chars[i]));
                    i += 1;
                }
            }
        } else if c == '"' {
            out.push('"');
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    out.push(' ');
                    i += 1;
                }
                out.push(blank(chars[i]));
                i += 1;
            }
            if i < chars.len() {
                out.push('"');
                i += 1;
            }
        } else if let Some(hashes) = raw_string_start(&chars, i) {
            // `r`, the hashes and the quote stay; the text up to the closing quote and
            // the same count of hashes is masked.
            let open = i + 1 + hashes;
            out.extend(&chars[i..=open]);
            i = open + 1;
            while i < chars.len() && !closes_raw(&chars, i, hashes) {
                out.push(blank(chars[i]));
                i += 1;
            }
            let close = (i + 1 + hashes).min(chars.len());
            out.extend(&chars[i..close]);
            i = close;
        } else if c == '\'' {
            match char_literal_end(&chars, i) {
                Some(end) => {
                    out.push('\'');
                    out.extend(chars[i + 1..end].iter().map(|c| blank(*c)));
                    out.push('\'');
                    i = end + 1;
                }
                // A lifetime or a label.
                None => {
                    out.push('\'');
                    i += 1;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The count of hashes of a raw string that starts at `i` (`r"`, `r#"`, `br"`), or
/// `None` when no raw string starts there.
fn raw_string_start(chars: &[char], i: usize) -> Option<usize> {
    if chars[i] != 'r' {
        return None;
    }
    let before = i.checked_sub(1).map(|j| chars[j]);
    let prefix_ok = match before {
        None => true,
        Some('b') => i < 2 || !is_ident_char(chars[i - 2]),
        Some(prev) => !is_ident_char(prev),
    };
    if !prefix_ok {
        return None;
    }
    let hashes = chars[i + 1..].iter().take_while(|c| **c == '#').count();
    (chars.get(i + 1 + hashes) == Some(&'"')).then_some(hashes)
}

/// A quote at `i` followed by `hashes` hashes ends a raw string.
fn closes_raw(chars: &[char], i: usize, hashes: usize) -> bool {
    chars[i] == '"' && (1..=hashes).all(|n| chars.get(i + n) == Some(&'#'))
}

/// The index of the closing quote of a character literal that opens at `i`, or `None`
/// for a lifetime or a label.
fn char_literal_end(chars: &[char], i: usize) -> Option<usize> {
    match chars.get(i + 1) {
        // An escape: `'\n'`, `'\''`, `'\u{7f}'`.
        Some('\\') => (i + 3..chars.len().min(i + 14)).find(|&j| chars[j] == '\''),
        Some(_) if chars.get(i + 2) == Some(&'\'') => Some(i + 2),
        _ => None,
    }
}

/// Each identifier of masked `code` with its byte offset and the text after it.
fn idents(code: &str) -> Vec<(usize, &str, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, c) in code.char_indices().chain([(code.len(), ' ')]) {
        match (start, is_ident_char(c)) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                found.push((from, &code[from..at], code[at..].trim_start()));
                start = None;
            }
            _ => {}
        }
    }
    found
}

fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

/// Each refused form in the code of `files`, as `file:line: form`.
fn print_findings(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, src) in files {
        let code = mask(src);
        for (at, ident, rest) in idents(&code) {
            let form =
                if MACROS.contains(&ident) && rest.starts_with('!') && !rest.starts_with("!=") {
                    format!("{ident}!")
                } else if NAMES.contains(&ident) {
                    ident.to_owned()
                } else if PATH_HEADS.contains(&ident) && rest.starts_with("::") {
                    format!("{ident}::")
                } else {
                    continue;
                };
            found.push(format!("{name}:{}: `{form}`", line_of(&code, at)));
        }
    }
    found
}

/// The count of `mod NAME;` declarations in `files`, and each one with no file in the
/// walk, as rustc resolves it with no `#[path]`. A `#[path]` attribute is a finding too.
fn module_findings(files: &[(String, String)]) -> (usize, Vec<String>) {
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    let mut declared = 0;
    let mut found = Vec::new();
    for (name, src) in files {
        let code = mask(src);
        if code.contains("#[path") {
            found.push(format!("{name}: a `#[path]` attribute"));
        }
        let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
        let stem = file.strip_suffix(".rs").unwrap_or(file);
        let base = match (file, dir) {
            ("lib.rs" | "main.rs" | "mod.rs", dir) => dir.to_owned(),
            (_, "") => stem.to_owned(),
            (_, dir) => format!("{dir}/{stem}"),
        };
        let list = idents(&code);
        for pair in list.windows(2) {
            let [(_, keyword, _), (_, module, rest)] = pair else {
                continue;
            };
            if *keyword != "mod" || !rest.starts_with(';') {
                continue;
            }
            declared += 1;
            let path = |tail: &str| match base.as_str() {
                "" => format!("{module}{tail}"),
                base => format!("{base}/{module}{tail}"),
            };
            if !names.contains(&path(".rs").as_str()) && !names.contains(&path("/mod.rs").as_str())
            {
                found.push(format!("{name}: `mod {module};` has no file in the walk"));
            }
        }
    }
    (declared, found)
}

/// A fixture crate tree in the temporary directory: `lib.rs` declares `outer`, and
/// `outer.rs` declares the child module `outer/inner.rs`. The tree is removed at the end.
struct Fixture(PathBuf);

impl Fixture {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "mds-fetch-print-scan-{test}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("outer")).expect("make the fixture tree");
        fs::write(root.join("lib.rs"), "mod outer;\n").expect("write lib.rs");
        fs::write(root.join("outer.rs"), "mod inner;\n").expect("write outer.rs");
        Self(root)
    }

    /// The walk of the tree with `text` in the child module.
    fn with_child(&self, text: &str) -> Vec<(String, String)> {
        fs::write(self.0.join("outer").join("inner.rs"), text).expect("write the child");
        walk(&self.0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The sources of mds-fetch hold no refused form, the walk reads each known file, and
/// each declared module is a file of the walk.
#[test]
fn the_sources_write_to_no_stream_and_no_file() {
    let files = walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    for known in KNOWN_FILES {
        assert!(
            names.contains(known),
            "non-vacuity: the walk must read {known}; it read {names:?}"
        );
    }
    let (declared, missing) = module_findings(&files);
    assert!(
        declared >= KNOWN_FILES.len() - 1,
        "non-vacuity: lib.rs declares a module for each other known file; found {declared}"
    );
    assert_eq!(
        missing,
        Vec::<String>::new(),
        "each module must be a file of the walk"
    );
    assert_eq!(
        print_findings(&files),
        Vec::<String>::new(),
        "the sender must write to no stream and no file"
    );
}

/// Each refused form, planted in a child module two levels down, is found at its line.
/// Control: the same forms in comments, strings and character literals give nothing, and
/// the walk reads the child module.
#[test]
fn a_planted_form_in_a_child_module_is_found() {
    const QUOTED: &str = r####"// println!("x"); std::io::stdout(); std::fs::write
/* eprintln!("y"); /* dbg!(1) */ File */
pub fn quoted() -> (&'static str, char, char, &'static str) {
    (
        "print!(\"x\") std::process::exit OpenOptions",
        '"',
        '\'',
        r#"stderr "eprint!" Stdout"#,
    )
}
"####;
    const PLANTS: &[(&str, &str)] = &[
        ("println!(\"x\");", "println!"),
        ("print!(\"x\");", "print!"),
        ("eprintln!(\"x\");", "eprintln!"),
        ("eprint!(\"x\");", "eprint!"),
        ("dbg!(1);", "dbg!"),
        ("let _ = std::io::stdout();", "stdout"),
        ("let _ = std::io::stderr();", "stderr"),
        ("let _: Option<Stdout> = None;", "Stdout"),
        ("let _: Option<Stderr> = None;", "Stderr"),
        ("let _ = File::create(\"x\");", "File"),
        ("let _ = OpenOptions::new();", "OpenOptions"),
        ("let _ = std::fs::write(\"x\", \"y\");", "fs::"),
        ("std::process::exit(1);", "process::"),
    ];
    let fixture = Fixture::new("plant");

    let control = fixture.with_child(QUOTED);
    assert!(
        control.iter().any(|(name, _)| name == "outer/inner.rs"),
        "control: the walk reads the child module"
    );
    assert_eq!(
        module_findings(&control),
        (2, Vec::new()),
        "control: both fixture modules are files of the walk"
    );
    assert_eq!(
        print_findings(&control),
        Vec::<String>::new(),
        "control: a form in a comment or a string is not code"
    );

    for (plant, form) in PLANTS {
        let files = fixture.with_child(&format!("pub fn f() {{\n    {plant}\n}}\n"));
        assert_eq!(
            print_findings(&files),
            vec![format!("outer/inner.rs:2: `{form}`")],
            "{plant}"
        );
    }
}

/// A declared module with no file in the walk is found, and so is a `#[path]`
/// attribute, which the resolution of the walk does not model. Control: the fixture
/// tree with a child that declares nothing gives nothing.
#[test]
fn a_module_outside_the_walk_is_found() {
    let fixture = Fixture::new("module");
    assert_eq!(
        module_findings(&fixture.with_child("pub fn f() {}\n")),
        (2, Vec::new()),
        "control: every module is a file of the walk"
    );
    assert_eq!(
        module_findings(&fixture.with_child("mod gone;\n")),
        (
            3,
            vec!["outer/inner.rs: `mod gone;` has no file in the walk".to_owned()]
        )
    );
    let (_, found) = module_findings(&fixture.with_child("#[path = \"x.rs\"]\nmod moved;\n"));
    assert!(
        found.contains(&"outer/inner.rs: a `#[path]` attribute".to_owned()),
        "{found:?}"
    );
}
