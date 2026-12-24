//! Offline native publisher. Only CLI accepts repository roots. Never follow paths from a query.
use crate::{
    engine::{Doc, Engine, Project, bulk, truncate},
    snapshot,
    store::{Store, sha},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tree_sitter::{Language, Node, Parser};

fn grammar(ext: &str) -> Option<Language> {
    Some(match ext {
        "rs" => tree_sitter_rust::LANGUAGE.into(),
        "py" | "pyi" => tree_sitter_python::LANGUAGE.into(),
        "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
        "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "c" | "h" => tree_sitter_c::LANGUAGE.into(),
        "cc" | "cxx" | "cpp" | "hpp" => tree_sitter_cpp::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        _ => return None,
    })
}
pub(crate) struct Use {
    pub binding: String,
    pub kind: &'static str,
    pub line: usize,
    pub col: usize,
    pub offset: usize,
}
pub(crate) struct Symbol {
    name: String,
    pub kind: &'static str,
    lo: usize,
    hi: usize,
    signature: String,
    pub calls: Vec<Use>,
    parent: Option<usize>,
    pub start: usize,
    pub end: usize,
    pub token: usize,
    pub definitions: Vec<String>,
}
impl Symbol {
    pub fn plain(name: &str, kind: &'static str, lo: usize, hi: usize) -> Self {
        Symbol {
            name: name.to_string(),
            kind,
            lo,
            hi,
            signature: String::new(),
            calls: vec![],
            parent: None,
            start: 0,
            end: 0,
            token: 0,
            definitions: vec![],
        }
    }
}
fn tail(mut n: Node<'_>) -> Option<Node<'_>> {
    for _ in 0..10 {
        if matches!(
            n.kind(),
            "identifier"
                | "type_identifier"
                | "field_identifier"
                | "property_identifier"
                | "private_property_identifier"
        ) {
            return Some(n);
        }
        n = ["name", "field", "property", "declarator", "function"]
            .iter()
            .find_map(|k| n.child_by_field_name(k))
            .or_else(|| n.named_child(0))?;
    }
    None
}
fn extract(
    n: Node<'_>,
    text: &str,
    symbols: &mut Vec<Symbol>,
    mut parent: Option<usize>,
    module: &mut Vec<Use>,
    depth: usize,
) {
    if depth > 256 {
        return;
    }
    let kind = match n.kind() {
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "generator_function_declaration" => Some("function"),
        "method_definition" | "method_declaration" | "constructor_declaration" => Some("method"),
        "class_declaration" | "class_definition" | "class_specifier" => Some("class"),
        "interface_declaration" | "trait_item" => Some("interface"),
        "struct_item" | "struct_specifier" => Some("struct"),
        "type_spec" | "type_alias_declaration" | "type_item" => Some("type"),
        "enum_item" | "enum_declaration" => Some("enum"),
        "const_item" | "static_item" | "const_spec" => Some("constant"),
        "variable_declarator"
            if n.child_by_field_name("value")
                .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression")) =>
        {
            Some("function")
        }
        "variable_declarator" if parent.is_none() => Some("constant"),
        "assignment" if parent.is_none() => Some("variable"),
        _ => None,
    };
    if let Some(kind) = kind
        && let Some(token) = n
            .child_by_field_name("name")
            .or_else(|| n.child_by_field_name("declarator"))
            .or_else(|| n.child_by_field_name("left"))
            .and_then(tail)
        && let Some(name) = text.get(token.byte_range())
        && name.len() <= 256
    {
        let end = n
            .child_by_field_name("body")
            .map_or_else(|| n.end_byte(), |v| v.start_byte());
        let signature = truncate(text[n.start_byte()..end].trim(), 512).to_owned();
        let index = symbols.len();
        symbols.push(Symbol {
            name: name.to_owned(),
            kind,
            lo: n.start_position().row + 1,
            hi: n.end_position().row + 1,
            signature,
            parent,
            calls: vec![],
            definitions: vec![],
            start: n.start_byte(),
            end: n.end_byte(),
            token: token.start_byte(),
        });
        parent = Some(index)
    }
    if matches!(
        n.kind(),
        "call"
            | "call_expression"
            | "method_invocation"
            | "new_expression"
            | "object_creation_expression"
    ) && let Some(token) = ["function", "name", "constructor", "type"]
        .iter()
        .find_map(|k| n.child_by_field_name(k))
        .and_then(tail)
        && let Some(name) = text.get(token.byte_range())
        && name.len() <= 256
        && parent.map_or(module.len(), |i| symbols[i].calls.len()) < 8192
    {
        let pos = token.start_position();
        let uses = match parent {
            Some(i) => &mut symbols[i].calls,
            None => &mut *module,
        };
        uses.push(Use {
            binding: format!("n:{name}"),
            kind: "calls",
            line: pos.row + 1,
            col: pos.column + 1,
            offset: token.start_byte(),
        });
    }
    let mut cursor = n.walk();
    for child in n.named_children(&mut cursor) {
        extract(child, text, symbols, parent, module, depth + 1);
    }
}

// Never retain configuration values. Give the map only key names and document headings.
// All source and summaries originate in a trusted publisher checkout.
fn outline(text: &str, ext: &str) -> String {
    let doc = matches!(ext, "md" | "rst" | "adoc" | "asciidoc");
    let mut summary = String::new();
    for line in text.lines() {
        let line = line.trim();
        if doc {
            if line.starts_with('#') || line.starts_with('=') || line.starts_with(".. ") {
                summary.push_str(truncate(line, 120));
                summary.push(' ');
            }
        } else if let Some((name, _)) = line.split_once([':', '=']) {
            let key = name.trim().trim_matches('"');
            if !key.is_empty()
                && key.len() < 96
                && key
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._-".contains(c))
            {
                summary.push_str(key);
                summary.push(' ');
            }
        }
        if summary.len() > 16_384 {
            break;
        }
    }
    summary
}
fn map_file(tx: &Connection, project: &str, path: &str, names: &str, text: &str) -> Result<()> {
    let id = tx
        .prepare_cached("INSERT INTO filemap(project,path) VALUES(?,?)")?
        .insert([project, path])?;
    let summary = crate::engine::split(names);
    let raw = truncate(text, 128 << 10);
    tx.prepare_cached("INSERT INTO map_fts(rowid,path,names,words) VALUES(?,?,?,?)")?
        .execute(params![id, path, summary, raw])?;
    Ok(())
}

struct Parsed {
    file: String,
    hash: String,
    unit: String,
    source: String,
    symbols: Vec<Symbol>,
}
enum Scan {
    Skip,
    Reuse,
    Changed(Parsed),
}
fn is_outline(ext: &str) -> bool {
    matches!(
        ext,
        "md" | "rst"
            | "adoc"
            | "asciidoc"
            | "json"
            | "yml"
            | "yaml"
            | "toml"
            | "ini"
            | "cue"
            | "mod"
            | "work"
            | "sum"
            | "proto"
            | "sql"
            | "xml"
            | "gradle"
            | "tf"
    )
}
fn parse(
    root: &Path,
    file: &str,
    prior: Option<&String>,
    doc: Option<&crate::scip::Document>,
    source_policy: bool,
) -> Result<Scan> {
    let path = root.join(file);
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let lang = grammar(ext);
    let metadata = is_outline(ext);
    let doc = doc.filter(|_| !metadata);
    if lang.is_none()
        && !metadata
        && !(doc.is_some()
            && matches!(
                ext,
                "cs" | "kt"
                    | "kts"
                    | "scala"
                    | "swift"
                    | "rb"
                    | "php"
                    | "dart"
                    | "hs"
                    | "ml"
                    | "ex"
                    | "exs"
                    | "lua"
                    | "zig"
                    | "m"
                    | "mm"
                    | "hh"
                    | "hxx"
                    | "cxx"
            ))
    {
        return Ok(Scan::Skip);
    }
    if file.split('/').any(|s| {
        matches!(
            s,
            ".git" | "vendor" | "node_modules" | "target" | "dist" | "third_party" | "build"
        )
    }) || !path.try_exists()?
    {
        return Ok(Scan::Skip);
    }
    let info = fs::symlink_metadata(&path)?;
    if !info.is_file() || info.len() > 2 << 20 || path.canonicalize()? != path {
        return Ok(Scan::Skip);
    }
    let data = fs::read(&path)?;
    if data.contains(&0) {
        return Ok(Scan::Skip);
    }
    let hash = sha(&data);
    let overlay = doc.map_or_else(String::new, |d| d.digest());
    let unit = sha(format!("memento-3/{source_policy}/{hash}/{overlay}"));
    if prior == Some(&unit) {
        return Ok(Scan::Reuse);
    }
    let Ok(mut source) = String::from_utf8(data) else {
        return Ok(Scan::Skip);
    };
    let name = file.rsplit('/').next().unwrap_or(file);
    let mut symbols = Vec::new();
    if metadata {
        let mut sym = Symbol::plain(name, "outline", 1, 1);
        sym.signature = outline(&source, ext);
        symbols.push(sym);
        source.clear();
    } else {
        if let Some(lang) = lang {
            let mut parser = Parser::new();
            parser.set_language(&lang)?;
            let tree = parser.parse(&source, None).context("parser cancelled")?;
            let mut module = Vec::new();
            extract(
                tree.root_node(),
                &source,
                &mut symbols,
                None,
                &mut module,
                0,
            );
            if !module.is_empty() {
                let mut f = Symbol::plain(name, "file", 1, source.lines().count().max(1));
                f.token = usize::MAX;
                f.calls = module;
                symbols.push(f);
            }
        }
        if let Some(d) = doc {
            d.apply(file, &source, &mut symbols)
                .with_context(|| format!("SCIP {file}"))?;
        }
        if symbols.is_empty() {
            symbols.push(Symbol::plain(
                name,
                "file",
                1,
                source.lines().count().max(1),
            ))
        }
    }
    Ok(Scan::Changed(Parsed {
        file: file.to_string(),
        hash,
        unit,
        source,
        symbols,
    }))
}

// Narrow syntax-only calls to a unique same-file definition first. Keep a
// separate binding so a collision elsewhere never displaces a local candidate.
// A compiler occurrence takes precedence, including an unresolved external.
fn local_calls(file: &str, symbols: &mut [Symbol]) {
    let mut local = HashMap::new();
    for (i, s) in symbols.iter().enumerate() {
        if matches!(s.kind, "function" | "method" | "class") {
            local
                .entry(s.name.clone())
                .and_modify(|x| *x = None)
                .or_insert(Some(i));
        }
    }
    let mut used = HashMap::new();
    for s in symbols.iter_mut() {
        for c in &mut s.calls {
            if let Some(name) = c.binding.strip_prefix("n:")
                && let Some(&Some(i)) = local.get(name)
            {
                let binding = used
                    .entry(i)
                    .or_insert_with(|| format!("l:{}", sha(format!("{file}\0{name}"))));
                c.binding.clone_from(binding);
            }
        }
    }
    for (i, key) in used {
        symbols[i].definitions.push(key);
    }
}

fn replace(tx: &Connection, mut f: Parsed, source: bool) -> Result<()> {
    local_calls(&f.file, &mut f.symbols);
    tx.prepare_cached("DELETE FROM files WHERE path=?")?
        .execute([&f.file])?;
    tx.prepare_cached("INSERT INTO files VALUES(?,?,?)")?
        .execute([&f.file, &f.hash, &f.unit])?;
    for token in crate::related::imports(&f.source) {
        tx.prepare_cached("INSERT OR IGNORE INTO imports VALUES(?,?)")?
            .execute([&f.file, &token])?;
    }
    if source && !f.source.is_empty() {
        tx.prepare_cached("INSERT INTO sqlitecg_source VALUES(?,?)")?
            .execute([&f.file, &f.source])?;
    }
    let mut ids = Vec::<String>::new();
    let mut qual = Vec::<String>::new();
    let mut duplicates = HashMap::new();
    for s in &f.symbols {
        let name = s
            .parent
            .map_or_else(|| s.name.clone(), |j| format!("{}.{}", qual[j], s.name));
        let identity = format!("{}\0{}\0{}", f.file, s.kind, name);
        let suffix = duplicates.entry(identity.clone()).or_insert(0);
        let id = sha(format!("{identity}\0{suffix}"))[..32].to_owned();
        *suffix += 1;
        tx.prepare_cached("INSERT INTO nodes VALUES(?,?,?,?,?,?,?,?,NULL)")?
            .execute(params![
                id,
                s.kind,
                s.name,
                name,
                f.file,
                s.lo,
                s.hi,
                s.signature
            ])?;
        if let Some(j) = s.parent {
            tx.prepare_cached("INSERT INTO edges VALUES(?,?,'contains','ast')")?
                .execute(params![ids[j], id])?;
        }
        for def in &s.definitions {
            tx.prepare_cached("INSERT OR IGNORE INTO definitions VALUES(?,?)")?
                .execute([&id, def])?;
        }
        for c in &s.calls {
            if !c.binding.is_empty() {
                tx.prepare_cached("INSERT OR IGNORE INTO occurrences VALUES(?,?,?,?,?)")?
                    .execute(params![id, c.binding, c.kind, c.line, c.col])?;
            }
        }
        ids.push(id);
        qual.push(name);
    }
    Ok(())
}

struct Build {
    revision: Option<String>,
    files: usize,
    reused: usize,
    removed: usize,
    scip_documents: usize,
    /// The snapshot file may differ from the one before this run.
    wrote: bool,
}
fn build(root: &Path, out: &Path, source: bool, scip: &[PathBuf]) -> Result<Build> {
    let root = root.canonicalize()?;
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(&root).output();
    std::thread::scope(|scope| {
        let revision = scope.spawn(|| -> Result<Option<String>> {
            let rev = git(&["rev-parse", "--verify", "HEAD"])?;
            let clean = rev.status.success()
                && git(&["diff", "--quiet", "--no-ext-diff", "HEAD", "--"])?
                    .status
                    .success();
            Ok(clean.then(|| String::from_utf8_lossy(&rev.stdout).trim().to_owned()))
        });
        let listed = git(&["ls-files", "--cached", "-z", "--"])?;
        ensure!(listed.status.success(), "index requires a git checkout");
        let files: Vec<_> = std::str::from_utf8(&listed.stdout)?
            .split_terminator('\0')
            .collect();
        ensure!(
            files.windows(2).all(|pair| pair[0] != pair[1]),
            "resolve merge conflicts before indexing"
        );
        let overlay = crate::scip::read(scip, &files)?;
        let new = !out.exists();
        let mut db = Connection::open(out)?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        if new {
            db.execute_batch("PRAGMA application_id=0x4d470002")?;
        }
        db.execute_batch(include_str!("native.sql"))?;
        if source {
            db.execute("CREATE TABLE IF NOT EXISTS sqlitecg_source(path TEXT PRIMARY KEY REFERENCES files ON DELETE CASCADE,body TEXT)",[])?;
        }
        ensure!(
            has(&db, "sqlitecg_source")? == source,
            "builder policy mismatch"
        );
        let tx = db.transaction()?;
        let mut old: HashMap<String, String> = tx
            .prepare("SELECT path,unit FROM files")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut stats = Build {
            revision: None,
            files: 0,
            reused: 0,
            removed: 0,
            scip_documents: 0,
            wrote: new,
        };
        // Parse the next batch while this thread writes the previous one.
        let fingerprints = &old;
        let scan = |chunk: &[&str]| {
            chunk
                .par_iter()
                .map(|&file| {
                    parse(
                        &root,
                        file,
                        fingerprints.get(file),
                        overlay.get(file),
                        source,
                    )
                })
                .collect::<Result<Vec<_>>>()
        };
        let mut kept = HashSet::new();
        std::thread::scope(|scope| {
            let scan = &scan;
            let mut chunks = files.chunks(64).peekable();
            let mut next = chunks.peek().map(|&chunk| scope.spawn(move || scan(chunk)));
            while let (Some(chunk), Some(batch)) = (chunks.next(), next.take()) {
                let batch = batch.join().expect("parser thread panicked")?;
                next = chunks.peek().map(|&chunk| scope.spawn(move || scan(chunk)));
                for (&file, scan) in chunk.iter().zip(batch) {
                    match scan {
                        Scan::Skip => continue,
                        Scan::Reuse => stats.reused += 1,
                        Scan::Changed(f) => replace(&tx, f, source)?,
                    }
                    stats.files += 1;
                    stats.scip_documents += usize::from(
                        overlay.contains_key(file)
                            && !is_outline(file.rsplit('.').next().unwrap_or("")),
                    );
                    kept.insert(file);
                }
            }
            Ok::<_, anyhow::Error>(())
        })?;
        old.retain(|file, _| !kept.contains(file.as_str()));
        // An empty checkout still owns project memories. A later commit can add code.
        ensure!(
            scip.is_empty() || stats.scip_documents > 0,
            "no eligible SCIP documents"
        );
        stats.removed = old.len();
        let mut deleted: Vec<_> = old.into_keys().collect();
        deleted.sort_unstable();
        for file in deleted {
            tx.prepare_cached("DELETE FROM files WHERE path=?")?
                .execute([file])?;
        }
        stats.wrote |= tx.total_changes() > 0;
        tx.commit()?;
        stats.revision = revision.join().expect("revision thread panicked")?;
        Ok(stats)
    })
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    Ok(db)
}
fn intact(c: &Connection) -> Result<bool> {
    Ok(c.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? == "ok")
}
fn has(c: &Connection, table: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?",
        [table],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}
impl Engine {
    pub fn import(
        &mut self,
        p: &Project,
        path: &Path,
        digest: &str,
        rev: Option<&str>,
        checked: bool,
    ) -> Result<Value> {
        let mut db = open(path)?;
        let snap = db.transaction()?;
        ensure!(
            (checked || intact(&snap)?) && has(&snap, "nodes")? && has(&snap, "edges")?,
            "damaged graph snapshot"
        );
        let with_source = has(&snap, "sqlitecg_source")?;
        let legacy_calls = has(&snap, "call_names")?;
        let native = has(&snap, "occurrences")?
            && has(&snap, "definitions")?
            && has(&snap, "files")?
            && snap.query_row(
                "SELECT count(*) FROM pragma_table_info('files') WHERE name='unit'",
                [],
                |r| r.get::<_, i64>(0),
            )? == 1;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = &p.id;

        tx.execute_batch(include_str!("affected.sql"))?;
        // ONLY the native publisher has versioned, file-owned facts. Existing SQLiteCG
        // files and the v0.1 native format use a full transactional replacement.
        let mut prior: HashMap<String, String> = tx
            .prepare("SELECT path,fingerprint FROM units WHERE project=?")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let incremental = native && !prior.is_empty();
        let mut changed = vec![];
        if !incremental {
            tx.execute("DELETE FROM docs WHERE project=? AND mem=0", [id])?;
            tx.execute("DELETE FROM sources WHERE project=?", [id])?;
            tx.execute("DELETE FROM filemap WHERE project=?", [id])?;
            tx.execute("DELETE FROM units WHERE project=?", [id])?;
            tx.execute("DELETE FROM module_refs WHERE project=?", [id])?;
        }
        if native {
            let mut stmt = snap.prepare("SELECT path,unit FROM files ORDER BY path")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let path: String = r.get(0)?;
                let unit: String = r.get(1)?;
                ensure!(crate::store::hash_ok(&unit), "invalid file fingerprint");
                if prior.get(&path) == Some(&unit) {
                    prior.remove(&path);
                } else {
                    tx.prepare_cached("INSERT OR REPLACE INTO units VALUES(?,?,?)")?
                        .execute(params![id, path, unit])?;
                    changed.push(path);
                }
            }
            for path in prior.keys() {
                tx.prepare_cached("DELETE FROM module_refs WHERE project=? AND path=?")?
                    .execute([id, path])?;
                tx.prepare_cached("DELETE FROM docs WHERE project=? AND mem=0 AND path=?")?
                    .execute([id, path])?;
                tx.prepare_cached("DELETE FROM filemap WHERE project=? AND path=?")?
                    .execute([id, path])?;
                tx.prepare_cached("DELETE FROM sources WHERE project=? AND path=?")?
                    .execute([id, path])?;
                if changed.binary_search(path).is_err() {
                    tx.prepare_cached("DELETE FROM units WHERE project=? AND path=?")?
                        .execute([id, path])?;
                }
            }
        }
        let filter = serde_json::to_string(&changed)?;
        if native && has(&snap, "imports")? {
            let mut stmt = snap.prepare(
                "SELECT path,token FROM imports WHERE path IN (SELECT value FROM json_each(?))",
            )?;
            let mut rows = stmt.query([&filter])?;
            while let Some(r) = rows.next()? {
                tx.prepare_cached("INSERT OR IGNORE INTO module_refs VALUES(?,?,?)")?
                    .execute(params![id, r.get::<_, String>(0)?, r.get::<_, String>(1)?])?;
            }
        }
        let mut rows_by_id = HashMap::new();
        let select = "SELECT id,kind,name,qualified_name,file_path,start_line,end_line,coalesce(signature,''),coalesce(docstring,'') FROM nodes";
        let sql = if incremental {
            format!(
                "{select} WHERE file_path IN (SELECT value FROM json_each(?1)) ORDER BY file_path,start_line,id"
            )
        } else {
            format!("{select} WHERE ?1 IS NOT NULL ORDER BY file_path,start_line,id")
        };
        let mut stmt = snap.prepare(&sql)?;
        let mut rows = stmt.query([&filter])?;
        let mut current: Option<String> = None;
        let mut names = String::new();
        let mut text = String::new();
        let mut starts = vec![];
        // A statement with triggers flushes both full-text indexes. Bindings have
        // some, so write them once the documents are in.
        let mut names_defined = Vec::new();
        bulk(&tx, || {
            while let Some(r) = rows.next()? {
                let (uid, kind, name, qual, path, lo, hi, sig, doc): (
                    String,
                    String,
                    String,
                    String,
                    String,
                    i64,
                    i64,
                    String,
                    String,
                ) = (
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                );
                if current.as_ref() != Some(&path) {
                    if let Some(prev) = current.as_ref() {
                        map_file(&tx, id, prev, &names, &text)?;
                    }
                    names.clear();
                    current = Some(path.clone());
                    if with_source {
                        text = snap
                            .prepare_cached("SELECT body FROM sqlitecg_source WHERE path=?")?
                            .query_row([&path], |r| r.get(0))
                            .optional()?
                            .unwrap_or_default();
                        ensure!(text.len() <= 8 << 20, "oversize source");
                        if !text.is_empty() {
                            tx.prepare_cached("INSERT INTO sources VALUES(?,?,?)")?
                                .execute(params![id, path, text])?;
                        }
                        starts = std::iter::once(0)
                            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                            .collect();
                    }
                }
                names.push_str(&name);
                names.push(' ');
                if kind == "outline" {
                    names.push_str(&sig);
                    names.push(' ');
                }
                let at = lo.max(1) as usize - 1;
                let body = if !text.is_empty() && at < starts.len() && hi >= lo && kind != "file" {
                    let end = starts
                        .get(hi.max(1) as usize)
                        .copied()
                        .unwrap_or(text.len());
                    truncate(&text[starts[at]..end], 4096).to_owned()
                } else {
                    truncate(format!("{qual} {sig} {doc}").trim(), 4096).to_string()
                };
                let n = Doc {
                    project: id,
                    mem: false,
                    uid: &uid,
                    kind: &kind,
                    name: &name,
                    path: &path,
                    lo,
                    hi,
                    body: &body,
                    meta: None,
                    expires: None,
                }
                .insert(&tx, self.model.as_ref())?;
                if matches!(
                    kind.as_str(),
                    "function" | "method" | "class" | "constructor"
                ) {
                    names_defined.push((format!("n:{name}"), n));
                }
                rows_by_id.insert(uid, n);
            }
            if let Some(prev) = current.as_ref() {
                map_file(&tx, id, prev, &names, &text)?;
            }
            Ok(())
        })?;
        let mut bind = tx.prepare_cached("INSERT OR IGNORE INTO bindings VALUES(?,?,?)")?;
        let mut defined = HashSet::new();
        for (key, n) in names_defined {
            bind.execute(params![id, key, n])?;
            defined.insert(key);
        }
        let mut used = HashSet::new();
        let refs: i64 = snap.query_row(
            if native {
                "SELECT count(*) FROM occurrences"
            } else {
                "SELECT 0"
            },
            [],
            |r| r.get(0),
        )?;
        ensure!(native || !rows_by_id.is_empty(), "empty graph");
        let in_files =
            " IN (SELECT id FROM nodes WHERE file_path IN (SELECT value FROM json_each(?1)))";
        let restrict = |query: &str, col: &str| {
            if incremental {
                format!("{query} WHERE {col}{in_files}")
            } else {
                format!("{query} WHERE ?1 IS NOT NULL")
            }
        };
        let mut stmt = snap.prepare(&restrict("SELECT source,target,kind FROM edges", "source"))?;
        let mut rows = stmt.query([&filter])?;
        while let Some(r) = rows.next()? {
            let (a, b, rel): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if let (Some(src), Some(dst)) = (rows_by_id.get(&a), rows_by_id.get(&b)) {
                ensure!(rel != "evidence", "reserved edge label");
                tx.prepare_cached("INSERT OR IGNORE INTO edges VALUES(?,?,?)")?
                    .execute(params![src, dst, rel])?;
            }
        }
        if native {
            let mut defs =
                snap.prepare(&restrict("SELECT node,binding FROM definitions", "node"))?;
            let mut rows = defs.query([&filter])?;
            while let Some(r) = rows.next()? {
                let node: String = r.get(0)?;
                let key: String = r.get(1)?;
                ensure!(
                    (key.starts_with("s:") || key.starts_with("l:"))
                        && crate::store::hash_ok(&key[2..]),
                    "invalid symbol"
                );
                let doc = rows_by_id.get(&node).context("missing definition")?;
                bind.execute(params![id, key, doc])?;
                defined.insert(key);
            }
            // Visit documents in ID order so that new sites append to the table.
            let mut owners: Vec<_> = rows_by_id.iter().collect();
            owners.sort_unstable_by_key(|(_, doc)| **doc);
            let mut read = 0;
            let mut sites =
                snap.prepare("SELECT binding,kind,line,col FROM occurrences WHERE source=?")?;
            let mut site = tx.prepare_cached("INSERT OR IGNORE INTO sites VALUES(?,?,?,?,?,?)")?;
            for (uid, src) in owners {
                let mut rows = sites.query([uid])?;
                while let Some(r) = rows.next()? {
                    let (key, rel, line, col): (String, String, i64, i64) =
                        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                    ensure!(
                        matches!(
                            rel.as_str(),
                            "calls" | "imports" | "references" | "reads" | "writes"
                        ) && line > 0
                            && col > 0
                            && ((key.starts_with("n:") && key.len() <= 258 && rel == "calls")
                                || ((key.starts_with("s:") || key.starts_with("l:"))
                                    && crate::store::hash_ok(&key[2..]))),
                        "invalid reference"
                    );
                    site.execute(params![id, key, src, rel, line, col])?;
                    read += 1;
                    if !used.contains(&key) {
                        used.insert(key);
                    }
                }
            }
            ensure!(incremental || read == refs, "missing reference owner");
        }
        if legacy_calls {
            let mut stmt = snap.prepare("SELECT src,name FROM call_names")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let (uid, name): (String, String) = (r.get(0)?, r.get(1)?);
                if let Some(src) = rows_by_id.get(&uid) {
                    tx.prepare_cached("INSERT OR IGNORE INTO mentions VALUES(?,?)")?
                        .execute(params![src, name])?;
                }
            }
        }
        drop(bind);
        for key in used.iter().chain(&defined) {
            tx.prepare_cached("INSERT OR IGNORE INTO affected VALUES(?,?)")?
                .execute([key, id])?;
        }
        for key in &defined {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO affected SELECT key,project FROM sites WHERE key=?",
            )?
            .execute([key])?;
        }
        tx.execute_batch(include_str!("resolve.sql"))?;
        let nodes: i64 = tx.query_row(
            "SELECT count(*) FROM docs WHERE project=? AND mem=0",
            [id],
            |r| r.get(0),
        )?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM docs d JOIN edges e ON e.src=d.id WHERE d.project=? AND d.mem=0",
            [id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO graphs VALUES(?,?,?)",
            params![id, digest, rev],
        )?;
        tx.commit()?;
        Ok(
            json!({"project":id,"nodes":nodes,"updated_nodes":rows_by_id.len(),"edges":count,"occurrences":refs,"source":with_source,"revision":rev,"digest":digest}),
        )
    }
    pub fn index(
        &mut self,
        p: &Project,
        root: &Path,
        publish: bool,
        source: bool,
        scip: &[PathBuf],
        resume: bool,
    ) -> Result<Value> {
        ensure!(
            !publish || p.graph_store.is_none(),
            "external SQLiteCG feeds are read-only"
        );
        let file = self.dir.join(format!(
            "{}.native2-{}.db",
            p.id,
            if source { "source" } else { "metadata" }
        ));
        let guard = fs::File::options()
            .create(true)
            .append(true)
            .open(self.dir.join(format!("{}.lock", p.id)))?;
        guard.lock()?;
        let prior = self.dir.join(format!("{}.published", p.id));
        let publisher = if publish {
            Some(snapshot::Publisher::begin(
                Store::open(&self.cfg.graph_uri(p))?,
                p.repo.as_deref().context("configure repo to publish")?,
                &prior,
            )?)
        } else {
            None
        };
        let mut downloaded = 0;
        if resume
            && !file.try_exists()?
            && let Some(writer) = &publisher
        {
            downloaded = writer.seed(&file, source)?;
        }
        // Most runs change nothing, so hash the snapshot while the checkout is compared.
        let state =
            || Some(fs::metadata(&file).ok()?).and_then(|m| Some((m.len(), m.modified().ok()?)));
        let before = state();
        let (b, early) = std::thread::scope(|scope| {
            let hash = scope.spawn(|| before.and_then(|_| crate::store::file_sha(&file).ok()));
            let b = build(root, &file, source, scip);
            (b, hash.join().expect("hash thread panicked"))
        });
        let b = b?;
        let mut checked = false;
        let digest = match early {
            Some(digest) if !b.wrote && state() == before => digest,
            _ => std::thread::scope(|scope| {
                let check = scope.spawn(|| -> Result<bool> { intact(&open(&file)?) });
                let digest = crate::store::file_sha(&file)?;
                checked = check.join().expect("check thread panicked")?;
                Ok::<_, anyhow::Error>(digest)
            })?,
        };
        let rev = b.revision;
        let mut result = if b.files == b.reused
            && b.removed == 0
            && self.db.execute(
                "UPDATE graphs SET revision=? WHERE project=? AND digest=?",
                params![rev, p.id, digest],
            )? == 1
        {
            let nodes: i64 = self.db.query_row(
                "SELECT count(*) FROM docs WHERE project=? AND mem=0",
                [&p.id],
                |r| r.get(0),
            )?;
            json!({"project":p.id,"unchanged":true,"nodes":nodes,"updated_nodes":0,"revision":rev,"digest":digest,"source":source})
        } else {
            self.import(p, &file, &digest, rev.as_deref(), checked)?
        };
        result["files"] = json!(b.files);
        result["parsed"] = json!(b.files - b.reused);
        result["reused"] = json!(b.reused);
        result["removed"] = json!(b.removed);
        result["scip_documents"] = json!(b.scip_documents);
        if let Some(writer) = publisher {
            result["uploaded_bytes"] =
                json!(writer.publish(&file, rev, source, !scip.is_empty())?);
            result["seed_bytes"] = json!(downloaded);
        }
        Ok(result)
    }
    pub fn pull(&mut self, p: &Project) -> Result<Value> {
        let store = Store::open(&self.cfg.graph_uri(p))?;
        let repo = p.repo.as_deref().context("missing repo")?;
        let file = self.dir.join(format!("{}.snapshot", p.id));
        let guard = fs::File::options()
            .create(true)
            .append(true)
            .open(file.with_extension("lock"))?;
        guard.lock()?;
        let result = snapshot::pull(&store, repo, &file)?;
        {
            let db = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            ensure!(
                has(&db, "sqlitecg_source")? == result.source,
                "source policy differs from manifest"
            );
        }
        let current: Option<String> = self
            .db
            .query_row("SELECT digest FROM graphs WHERE project=?", [&p.id], |r| {
                r.get(0)
            })
            .optional()?;
        let mut summary = if current.as_ref() == Some(&result.hash) {
            self.db.execute(
                "UPDATE graphs SET revision=? WHERE project=? AND digest=?",
                params![result.revision, p.id, result.hash],
            )?;
            json!({"project":p.id,"unchanged":true})
        } else {
            self.import(p, &file, &result.hash, result.revision.as_deref(), false)?
        };
        summary["downloaded_bytes"] = json!(result.bytes);
        Ok(summary)
    }
}
