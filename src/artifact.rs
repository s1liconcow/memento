//! Reusable results of agent work, such as a query extract or a generated table.
//!
//! The bytes and a manifest are immutable objects under the project's memory prefix.
//! A keyed `fact` in the project's memory names the manifest, so artifacts share the
//! ordering, expiry, references and search of notes, and older versions of Memento
//! still read the history.
use crate::{
    engine::{Engine, Project, now},
    store::{self, Store, hash_ok, label, sha},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Small enough to upload within one request timeout on a slow connection.
const PART: usize = 8 << 20;
const MAX_BYTES: u64 = 4 << 30;
const MANIFEST: usize = 1 << 20;
const MARK: &str = "artifact";
const DAY: u64 = 86_400;
/// Local copies that nobody opened for this long are removed.
const CACHE_DAYS: u64 = 14;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Save {
    pub name: String,
    pub description: String,
    /// A local file to upload.
    pub file: Option<PathBuf>,
    /// A result that already lives elsewhere, such as a BigQuery table.
    pub uri: Option<String>,
    /// How to build it again.
    pub recipe: Option<String>,
    /// Outside data it was built from, each with a version or timestamp.
    pub inputs: BTreeMap<String, String>,
    /// Checkout files it was built from.
    pub files: Vec<String>,
    /// UIDs of memories it relies on.
    pub refs: Vec<String>,
    pub days: Option<u32>,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Open {
    pub name: Option<String>,
    pub project: Option<String>,
    /// Current versions of the recorded inputs.
    pub inputs: BTreeMap<String, String>,
    /// Fetch it even if something it was built from has changed.
    pub allow_stale: bool,
}
#[derive(Serialize, Deserialize)]
struct Content {
    name: String,
    bytes: u64,
    sha256: String,
    parts: Vec<String>,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    v: u8,
    name: String,
    description: String,
    content: Option<Content>,
    uri: Option<String>,
    recipe: Option<String>,
    inputs: BTreeMap<String, String>,
    /// Checkout path to SHA-256.
    files: BTreeMap<String, String>,
    refs: Vec<String>,
}
struct Entry {
    uid: String,
    name: String,
    text: String,
    manifest: String,
    at: i64,
    expires: Option<i64>,
}

fn text(value: &str, limit: usize, what: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && !value.contains('\0') && value.len() <= limit,
        "{what} must be 1 to {limit} bytes"
    );
    Ok(())
}
fn key(name: &str) -> String {
    format!("artifact/{name}")
}
/// The digest of a checkout file, or None if it is missing or outside the checkout.
fn checkout_file(root: &Path, path: &str) -> Result<Option<String>> {
    let Ok(file) = root.join(path).canonicalize() else {
        return Ok(None);
    };
    if !file.starts_with(root.canonicalize()?) || !file.is_file() {
        return Ok(None);
    }
    store::file_sha(&file).map(Some)
}
fn file_name(path: &Path) -> String {
    let name: String = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    // Keep the end, since tools read the extension.
    let name = &name[name.len().saturating_sub(100)..];
    if label(name) {
        name.to_owned()
    } else {
        "data".into()
    }
}

impl Engine {
    fn artifact_store(&self, p: &Project) -> Result<(Store, String)> {
        let prefix = format!("am1-{}/artifacts", sha(self.cfg.scope(p)));
        Ok((Store::open(&self.cfg.objects)?, prefix))
    }
    fn artifact_project(&self, id: Option<&str>) -> Result<Project> {
        Ok(self.cfg.project(id.unwrap_or(&self.cfg.active))?.clone())
    }
    fn artifact_entries(&self, p: &Project, name: Option<&str>) -> Result<Vec<Entry>> {
        let rows = self
            .db
            .prepare_cached(
                "SELECT uid,substr(name,10),body,json_extract(meta,'$.verification'),
                        json_extract(meta,'$.at'),expires
                 FROM docs WHERE project=?1 AND mem=1 AND path=?2
                   AND name>='artifact/' AND name<'artifact0' AND (?3 IS NULL OR name=?3)
                   AND (expires IS NULL OR expires>?4) ORDER BY id DESC",
            )?
            .query_map(params![p.id, MARK, name.map(key), now()], |r| {
                Ok(Entry {
                    uid: r.get(0)?,
                    name: r.get(1)?,
                    text: r.get(2)?,
                    manifest: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    at: r.get(4)?,
                    expires: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter(|e| hash_ok(&e.manifest)).collect())
    }
    fn artifact_manifest(&self, store: &Store, prefix: &str, hash: &str) -> Result<Manifest> {
        let object = store
            .get(&format!("{prefix}/{hash}"), MANIFEST)?
            .context("the artifact is missing from storage, build it again")?;
        ensure!(sha(&object.bytes) == hash, "corrupt artifact manifest");
        let m: Manifest = serde_json::from_slice(&object.bytes)?;
        ensure!(m.v == 1, "this artifact needs a newer version of Memento");
        Ok(m)
    }

    /// `trusted` is set when a person named the file on the command line. Agents may
    /// only share files from a checkout or a temporary folder, so that a tool call
    /// can't publish keys or settings from elsewhere on the computer.
    pub fn save_artifact(&mut self, a: Save, trusted: bool) -> Result<Value> {
        ensure!(
            self.write,
            "saving is off for this project. Run memento setup --allow-write"
        );
        ensure!(
            label(&a.name),
            "name must be 1 to 128 letters, digits, dots, dashes or underscores"
        );
        text(&a.description, 2000, "description")?;
        ensure!(
            a.file.is_some() != a.uri.is_some(),
            "provide either file or uri"
        );
        if let Some(uri) = &a.uri {
            text(uri, 2048, "uri")?;
        }
        if let Some(recipe) = &a.recipe {
            text(recipe, 256 << 10, "recipe")?;
        }
        ensure!(
            a.inputs.len() <= 128 && a.files.len() <= 128,
            "at most 128 inputs and 128 files"
        );
        for (name, version) in &a.inputs {
            text(name, 1024, "input name")?;
            text(version, 1024, "input version")?;
        }
        if let Some(days) = a.days {
            ensure!((1..=3650).contains(&days), "days must be 1..3650");
        }
        let p = self.artifact_project(None)?;
        let mut files = BTreeMap::new();
        if !a.files.is_empty() {
            let root = self
                .roots
                .get(&p.id)
                .context("files needs a checkout enrolled with memento setup")?;
            for path in a.files {
                let digest = checkout_file(root, &path)?
                    .with_context(|| format!("no such file in the checkout: {path}"))?;
                files.insert(path, digest);
            }
        }
        let mut refs = a.refs;
        refs.sort();
        refs.dedup();
        let (store, prefix) = self.artifact_store(&p)?;
        let content = a
            .file
            .map(|f| self.upload(&store, &prefix, &f, trusted))
            .transpose()?;
        let manifest = Manifest {
            v: 1,
            name: a.name,
            description: a.description,
            content,
            uri: a.uri,
            recipe: a.recipe,
            inputs: a.inputs,
            files,
            refs,
        };
        let raw = serde_json::to_vec(&manifest)?;
        ensure!(raw.len() <= MANIFEST, "artifact details exceed 1 MiB");
        let hash = sha(&raw);
        store.immutable(&format!("{prefix}/{hash}"), &raw)?;

        let mut body = format!(
            "{}\nSaved artifact. Open it with the artifact tool, name {}.",
            manifest.description, manifest.name
        );
        if !manifest.inputs.is_empty() {
            let names: Vec<_> = manifest.inputs.keys().map(String::as_str).collect();
            body.push_str(&format!(" Built from {}.", names.join(", ")));
        }
        let body = crate::engine::truncate(&body, 8192);
        for attempt in 0..8 {
            self.memory(&p, None)?;
            let held: Option<(String, String)> = self
                .db
                .query_row(
                    "SELECT uid,path FROM docs WHERE project=? AND mem=1 AND name=?
                     AND (expires IS NULL OR expires>?)",
                    params![p.id, key(&manifest.name), now()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            ensure!(
                held.as_ref().is_none_or(|(_, path)| path == MARK),
                "a note already uses the key {}",
                key(&manifest.name)
            );
            // Saving the same thing again must not retire the notes that cite it.
            if a.days.is_none()
                && let Some(e) = self.artifact_entries(&p, Some(&manifest.name))?.first()
                && e.manifest == hash
                && e.expires.is_none()
            {
                return Ok(json!({"name":manifest.name,"uid":e.uid,"unchanged":true}));
            }
            let at = now();
            let mut row = json!({"kind":"fact","key":key(&manifest.name),"text":body,"source":MARK,"verification":hash});
            if let Some(days) = a.days {
                row["expires"] = json!(at + days as i64 * DAY as i64);
            }
            if !manifest.refs.is_empty() {
                row["refs"] = json!(manifest.refs);
            }
            let prior = held.map(|(uid, _)| uid);
            if let Some(uid) = &prior {
                row["expect"] = json!(uid);
            }
            let nonce = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(at);
            let batch = sha(format!("artifact:{nonce}:{}:{row}", std::process::id()));
            match self.memory(&p, Some((&batch, &[row]))) {
                Ok(receipt) => {
                    return Ok(json!({
                        "name":manifest.name,"uid":receipt["ids"][0],
                        "bytes":manifest.content.map(|c| c.bytes),"replaced":prior
                    }));
                }
                // The newest result wins, so take another session's save as the prior one.
                Err(e) if attempt < 7 && e.to_string().starts_with("key changed") => {}
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    fn upload(&self, store: &Store, prefix: &str, file: &Path, trusted: bool) -> Result<Content> {
        let path = file
            .canonicalize()
            .with_context(|| format!("no such file: {}", file.display()))?;
        if !trusted {
            let allowed = self
                .roots
                .values()
                .cloned()
                .chain([env::temp_dir(), PathBuf::from("/tmp")])
                .filter_map(|dir| dir.canonicalize().ok())
                .any(|dir| path.starts_with(dir));
            ensure!(
                allowed,
                "file must be inside a checkout or a temporary folder"
            );
        }
        let size = fs::metadata(&path)?;
        ensure!(size.is_file(), "file must be a regular file");
        ensure!(
            (1..=MAX_BYTES).contains(&size.len()),
            "file must be 1 byte to 4 GiB"
        );
        let mut input = File::open(&path)?.take(MAX_BYTES + 1);
        let (mut whole, mut parts, mut bytes) = (Sha256::new(), vec![], 0);
        let mut part = Vec::with_capacity(PART.min(size.len() as usize));
        loop {
            part.clear();
            if (&mut input).take(PART as u64).read_to_end(&mut part)? == 0 {
                break;
            }
            bytes += part.len() as u64;
            ensure!(bytes <= MAX_BYTES, "file must be 1 byte to 4 GiB");
            whole.update(&part);
            let hash = sha(&part);
            store.immutable(&format!("{prefix}/{hash}"), &part)?;
            parts.push(hash);
        }
        Ok(Content {
            name: file_name(file),
            bytes,
            sha256: format!("{:x}", whole.finalize()),
            parts,
        })
    }

    /// List a project's artifacts, or check one and fetch it.
    pub fn artifact(&mut self, a: Open) -> Result<Value> {
        let p = self.artifact_project(a.project.as_deref())?;
        self.memory(&p, None)?;
        let Some(name) = a.name else {
            ensure!(a.inputs.is_empty(), "inputs needs a name");
            let all = self.artifact_entries(&p, None)?;
            let rows: Vec<_> = all
                .iter()
                .take(50)
                .map(|e| {
                    json!({"name":e.name,"about":crate::engine::truncate(e.text.lines().next().unwrap_or(""), 240),
                           "saved":e.at,"expires":e.expires,"uid":e.uid})
                })
                .collect();
            return Ok(json!({"project":p.id,"total":all.len(),"artifacts":rows}));
        };
        let Some(e) = self.artifact_entries(&p, Some(&name))?.into_iter().next() else {
            return Ok(json!({"name":name,"status":"missing"}));
        };
        let (store, prefix) = self.artifact_store(&p)?;
        let m = self.artifact_manifest(&store, &prefix, &e.manifest)?;
        let (mut changed, mut unchecked) = (vec![], vec![]);
        for (path, digest) in &m.files {
            match self.roots.get(&p.id) {
                None => unchecked.push(path.clone()),
                Some(root) if checkout_file(root, path)?.as_ref() != Some(digest) => {
                    changed.push(path.clone())
                }
                _ => {}
            }
        }
        for (input, version) in &m.inputs {
            match a.inputs.get(input) {
                None => unchecked.push(input.clone()),
                Some(v) if v != version => changed.push(input.clone()),
                _ => {}
            }
        }
        changed.extend(
            a.inputs
                .keys()
                .filter(|k| !m.inputs.contains_key(*k))
                .cloned(),
        );
        let status = if !changed.is_empty() {
            "stale"
        } else if !unchecked.is_empty() {
            "unchecked"
        } else {
            "current"
        };
        let mut out = json!({
            "name":m.name,"status":status,"about":m.description,"saved":e.at,"uid":e.uid
        });
        if let Some(t) = e.expires {
            out["expires"] = json!(t);
        }
        if !changed.is_empty() {
            out["changed"] = json!(changed);
        }
        if !unchecked.is_empty() {
            out["unchecked"] = json!(unchecked);
        }
        if !m.inputs.is_empty() {
            out["inputs"] = json!(m.inputs);
        }
        if let Some(recipe) = m.recipe {
            out["recipe"] = json!(recipe);
        }
        if status != "stale" || a.allow_stale {
            if let Some(uri) = m.uri {
                out["uri"] = json!(uri);
            }
            if let Some(c) = m.content {
                out["path"] = json!(self.download(&store, &prefix, &c)?);
                out["bytes"] = json!(c.bytes);
            }
        }
        Ok(out)
    }

    fn download(&self, store: &Store, prefix: &str, c: &Content) -> Result<PathBuf> {
        ensure!(
            label(&c.name) && hash_ok(&c.sha256) && c.bytes <= MAX_BYTES,
            "invalid artifact manifest"
        );
        let cache = self.dir.join("artifacts");
        let dir = cache.join(&c.sha256);
        let path = dir.join(&c.name);
        if path.is_file()
            && fs::metadata(&path)?.len() == c.bytes
            && store::file_sha(&path)? == c.sha256
        {
            // The folder's age says when it was last opened.
            File::open(&dir)?.set_modified(SystemTime::now()).ok();
            return Ok(path);
        }
        store::private(&dir)?;
        let mut whole = Sha256::new();
        let mut bytes = 0;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        for hash in &c.parts {
            ensure!(hash_ok(hash), "invalid artifact manifest");
            let part = store
                .get(&format!("{prefix}/{hash}"), PART)?
                .context("part of the artifact is missing from storage, build it again")?
                .bytes;
            bytes += part.len() as u64;
            ensure!(
                sha(&part) == *hash && bytes <= c.bytes,
                "corrupt artifact, build it again"
            );
            whole.update(&part);
            temp.write_all(&part)?;
        }
        ensure!(
            bytes == c.bytes && format!("{:x}", whole.finalize()) == c.sha256,
            "corrupt artifact, build it again"
        );
        temp.persist(&path)?;
        for old in fs::read_dir(&cache)?.flatten() {
            let idle = old
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok());
            if old.path() != dir && idle > Some(Duration::from_secs(CACHE_DAYS * DAY)) {
                fs::remove_dir_all(old.path()).ok();
            }
        }
        Ok(path)
    }

    /// Delete stored files that no active artifact uses. A file less than a day old
    /// may belong to a save that is still running, so it stays.
    pub fn prune_artifacts(&mut self) -> Result<Value> {
        ensure!(self.write, "clean-up requires write access");
        let p = self.artifact_project(None)?;
        let (store, prefix) = self.artifact_store(&p)?;
        let objects = store.list(&prefix)?;
        // Read the history after the listing, so a save that finished in between counts.
        self.memory(&p, None)?;
        let mut used = HashSet::new();
        for e in self.artifact_entries(&p, None)? {
            let m = self.artifact_manifest(&store, &prefix, &e.manifest)?;
            used.insert(e.manifest);
            used.extend(m.content.into_iter().flat_map(|c| c.parts));
        }
        let limit = now() - DAY as i64;
        let (mut deleted, mut bytes) = (0, 0);
        for o in objects {
            if !hash_ok(&o.name) || used.contains(&o.name) || o.modified > limit {
                continue;
            }
            store.delete(&format!("{prefix}/{}", o.name))?;
            deleted += 1;
            bytes += o.bytes;
        }
        Ok(json!({"project":p.id,"deleted":deleted,"bytes":bytes}))
    }
}

/// Parse `name=version` from the command line.
pub fn pair(s: &str) -> Result<(String, String)> {
    match s.split_once('=') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => {
            Ok((name.into(), version.into()))
        }
        _ => bail!("expected NAME=VERSION"),
    }
}
