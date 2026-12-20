//! Offline native publisher. Only CLI accepts repository roots. Never follow paths from a query.
use crate::{
    engine::{Doc, Engine, Project, truncate},
    snapshot,
    store::{Store, sha},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::Path,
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
struct Symbol {
    name: String,
    kind: &'static str,
    lo: usize,
    hi: usize,
    signature: String,
    calls: BTreeSet<String>,
    parent: Option<usize>,
}
fn tail(mut n: Node<'_>, data: &str) -> Option<String> {
    for _ in 0..10 {
        if matches!(
            n.kind(),
            "identifier"
                | "type_identifier"
                | "field_identifier"
                | "property_identifier"
                | "private_property_identifier"
        ) {
            return data.get(n.byte_range()).map(ToOwned::to_owned);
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
        && let Some(name) = n
            .child_by_field_name("name")
            .or_else(|| n.child_by_field_name("declarator"))
            .or_else(|| n.child_by_field_name("left"))
            .and_then(|x| tail(x, text))
        && name.len() <= 256
    {
        let end = n
            .child_by_field_name("body")
            .map_or_else(|| n.end_byte(), |v| v.start_byte());
        let signature = truncate(text[n.start_byte()..end].trim(), 512).to_owned();
        let index = symbols.len();
        symbols.push(Symbol {
            name,
            kind,
            lo: n.start_position().row + 1,
            hi: n.end_position().row + 1,
            signature,
            calls: BTreeSet::new(),
            parent,
        });
        parent = Some(index)
    }
    if let Some(i) = parent
        && matches!(
            n.kind(),
            "call"
                | "call_expression"
                | "method_invocation"
                | "new_expression"
                | "object_creation_expression"
        )
        && let Some(name) = ["function", "name", "constructor", "type"]
            .iter()
            .find_map(|k| n.child_by_field_name(k))
            .and_then(|x| tail(x, text))
        && name.len() <= 256
        && symbols[i].calls.len() < 512
    {
        symbols[i].calls.insert(name);
    }
    let mut cursor = n.walk();
    for child in n.named_children(&mut cursor) {
        extract(child, text, symbols, parent, depth + 1);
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
    source: String,
    symbols: Vec<Symbol>,
}
fn parse(root: &Path, file: &str) -> Result<Option<Parsed>> {
    let path = root.join(file);
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let lang = grammar(ext);
    if lang.is_none()
        && !matches!(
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
    {
        return Ok(None);
    }
    if file.split('/').any(|s| {
        matches!(
            s,
            ".git" | "vendor" | "node_modules" | "target" | "dist" | "third_party" | "build"
        )
    }) {
        return Ok(None);
    }
    if !path.try_exists()? {
        return Ok(None);
    }
    let info = fs::symlink_metadata(&path)?;
    if !info.is_file() || info.len() > 2 << 20 || path.canonicalize()? != path {
        return Ok(None);
    }
    let data = fs::read(&path)?;
    if data.contains(&0) {
        return Ok(None);
    }
    let hash = sha(&data);
    let Ok(source) = String::from_utf8(data) else {
        return Ok(None);
    };
    let Some(lang) = lang else {
        let signature = outline(&source, ext);
        let name = file.rsplit('/').next().unwrap_or(file).to_string();
        return Ok(Some(Parsed {
            file: file.to_string(),
            hash,
            source: String::new(),
            symbols: vec![Symbol {
                name,
                kind: "outline",
                lo: 1,
                hi: 1,
                signature,
                parent: None,
                calls: Default::default(),
            }],
        }));
    };
    let mut parser = Parser::new();
    parser.set_language(&lang)?;
    let tree = parser.parse(&source, None).context("parser cancelled")?;
    let mut symbols = Vec::new();
    extract(tree.root_node(), &source, &mut symbols, None, 0);
    if symbols.is_empty() {
        symbols.push(Symbol {
            name: file.rsplit('/').next().unwrap_or(file).to_string(),
            kind: "file",
            lo: 1,
            hi: source.lines().count().max(1),
            signature: String::new(),
            parent: None,
            calls: Default::default(),
        });
    }
    Ok(Some(Parsed {
        file: file.to_string(),
        hash,
        source,
        symbols,
    }))
}
fn build(root: &Path, out: &Path, source: bool) -> Result<(Option<String>, usize)> {
    let root = root.canonicalize()?;
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(&root).output();
    let listed = git(&["ls-files", "--cached", "-z", "--"])?;
    ensure!(listed.status.success(), "index requires a git checkout");
    let files: Vec<_> = std::str::from_utf8(&listed.stdout)?
        .split_terminator('\0')
        .collect();
    let rev = git(&["rev-parse", "--verify", "HEAD"])?;
    let clean = git(&["diff", "--quiet", "--no-ext-diff", "HEAD", "--"])?
        .status
        .success();
    let revision = (rev.status.success() && clean)
        .then(|| String::from_utf8_lossy(&rev.stdout).trim().to_owned());
    let mut db = Connection::open(out)?;
    db.execute_batch("PRAGMA journal_mode=OFF;PRAGMA synchronous=OFF;
    CREATE TABLE nodes(id TEXT PRIMARY KEY,kind TEXT,name TEXT,qualified_name TEXT,file_path TEXT,start_line INTEGER,end_line INTEGER,signature TEXT,docstring TEXT);
    CREATE TABLE edges(source TEXT,target TEXT,kind TEXT,provenance TEXT);
    CREATE TABLE files(path TEXT PRIMARY KEY,content_hash TEXT);
    CREATE TABLE call_names(src TEXT,name TEXT,PRIMARY KEY(src,name)) WITHOUT ROWID;")?;
    if source {
        db.execute(
            "CREATE TABLE sqlitecg_source(path TEXT PRIMARY KEY,body TEXT)",
            [],
        )?;
    }
    let tx = db.transaction()?;
    let mut count = 0;
    for chunk in files.chunks(64) {
        let batch: Vec<_> = chunk
            .par_iter()
            .map(|f| parse(&root, f))
            .collect::<Result<_>>()?;
        for f in batch.into_iter().flatten() {
            count += 1;
            tx.prepare_cached("INSERT INTO files VALUES(?,?)")?
                .execute([&f.file, &f.hash])?;
            if source && !f.source.is_empty() {
                tx.prepare_cached("INSERT INTO sqlitecg_source VALUES(?,?)")?
                    .execute([&f.file, &f.source])?;
            }
            let mut ids = Vec::<String>::new();
            let mut qual = Vec::<String>::new();
            for (i, s) in f.symbols.iter().enumerate() {
                let name = s
                    .parent
                    .map_or_else(|| s.name.clone(), |j| format!("{}.{}", qual[j], s.name));
                let id = sha(format!("{}\0{}", f.file, i))[..32].to_string();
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
                for callee in &s.calls {
                    tx.prepare_cached("INSERT INTO call_names VALUES(?,?)")?
                        .execute(params![id, callee])?;
                }
                ids.push(id);
                qual.push(name);
            }
        }
    }
    ensure!(count > 0, "no supported tracked source files");
    tx.execute_batch("CREATE INDEX symbol_name ON nodes(name);
        CREATE TEMP TABLE unambiguous AS SELECT name,min(id) AS id FROM nodes
         WHERE kind IN ('function','method','class') GROUP BY name HAVING count(*)=1;
        CREATE UNIQUE INDEX once_per_name ON unambiguous(name);
        INSERT INTO edges SELECT c.src,n.id,'calls','inferred' FROM call_names c JOIN unambiguous n USING(name)
        WHERE c.src<>n.id;
        DELETE FROM call_names WHERE name IN (SELECT name FROM unambiguous);")?;
    tx.commit()?;
    Ok((revision, count))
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
    ) -> Result<Value> {
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
        let snap = db.transaction()?;
        ensure!(
            snap.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? == "ok"
                && has(&snap, "nodes")?
                && has(&snap, "edges")?,
            "damaged graph snapshot"
        );
        let with_source = has(&snap, "sqlitecg_source")?;
        let native = has(&snap, "call_names")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = &p.id;
        tx.execute("DELETE FROM docs WHERE project=? AND mem=0", [id])?;
        tx.execute("DELETE FROM sources WHERE project=?", [id])?;
        tx.execute("DELETE FROM filemap WHERE project=?", [id])?;
        let mut rows_by_id = HashMap::new();
        let mut stmt=snap.prepare("SELECT id,kind,name,qualified_name,file_path,start_line,end_line,coalesce(signature,''),coalesce(docstring,'') FROM nodes ORDER BY file_path,start_line,id")?;
        let mut rows = stmt.query([])?;
        let mut current: Option<String> = None;
        let mut names = String::new();
        let mut text = String::new();
        let mut starts = vec![];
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
            rows_by_id.insert(uid, n);
        }
        if let Some(prev) = current.as_ref() {
            map_file(&tx, id, prev, &names, &text)?;
        }
        ensure!(!rows_by_id.is_empty(), "empty graph");
        let mut stmt = snap.prepare("SELECT source,target,kind FROM edges")?;
        let mut rows = stmt.query([])?;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            let (a, b, rel): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if let (Some(src), Some(dst)) = (rows_by_id.get(&a), rows_by_id.get(&b)) {
                ensure!(rel != "evidence", "reserved edge label");
                count += tx
                    .prepare_cached("INSERT OR IGNORE INTO edges VALUES(?,?,?)")?
                    .execute(params![src, dst, rel])?;
            }
        }
        if native {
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
        tx.execute(
            "INSERT OR REPLACE INTO graphs VALUES(?,?,?)",
            params![id, digest, rev],
        )?;
        tx.commit()?;
        Ok(
            json!({"project":id,"nodes":rows_by_id.len(),"edges":count,"source":with_source,"revision":rev,"digest":digest}),
        )
    }
    pub fn index(
        &mut self,
        p: &Project,
        root: &Path,
        publish: bool,
        source: bool,
    ) -> Result<Value> {
        ensure!(
            !publish || p.graph_store.is_none(),
            "external SQLiteCG feeds are read-only"
        );
        let tmp = tempfile::tempdir_in(&self.dir)?;
        let file = tmp.path().join("native.db");
        let (rev, count) = build(root, &file, source)?;
        let digest = sha(fs::read(&file)?);
        let mut result = self.import(p, &file, &digest, rev.as_deref())?;
        result["files"] = json!(count);
        if publish {
            let store = Store::open(&self.cfg.graph_uri(p))?;
            let bytes = snapshot::publish(
                &store,
                p.repo.as_deref().context("configure repo to publish")?,
                &file,
                &self.dir.join(format!("{}.published", p.id)),
                rev,
                source,
            )?;
            result["uploaded_bytes"] = json!(bytes);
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
            self.import(p, &file, &result.hash, result.revision.as_deref())?
        };
        summary["downloaded_bytes"] = json!(result.bytes);
        Ok(summary)
    }
}
