//! SQLiteCG format 1/2/3 reader. The Rust publisher uses the same transport
//! under an independent namespace. See references/sqlitecg-LICENSE.
use crate::store::{Store, hash_ok, install, sha};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const WINDOW: usize = 256 * 1024;
const MAX: usize = 512 << 20;
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Identity {
    sha256: String,
    bytes: usize,
}
impl Identity {
    fn new(data: &[u8]) -> Self {
        Self {
            sha256: sha(data),
            bytes: data.len(),
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            hash_ok(&self.sha256) && (1..=MAX).contains(&self.bytes),
            "invalid object or exceeds 512 MiB"
        );
        Ok(())
    }
    fn check(&self, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() == self.bytes && sha(data) == self.sha256,
            "snapshot size or digest mismatch"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct Part {
    #[serde(flatten)]
    raw: Identity,
    gzip: Identity,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    id: String,
    format: u8,
    source: bool,
    scip: bool,
    published: String,
    revision: Option<String>,
    #[serde(flatten)]
    raw: Identity,
    #[serde(skip_serializing_if = "Option::is_none")]
    gzip: Option<Identity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<Part>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    deltas: Vec<Part>,
}
fn manifest_key(id: &str) -> String {
    format!("repos/{}.json", URL_SAFE_NO_PAD.encode(id))
}
fn parse(data: &[u8], id: &str) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(data)?;
    ensure!(
        m.id == id
            && m.deltas.len() <= 8
            && m.revision.as_ref().is_none_or(
                |s| (40..=64).contains(&s.len()) && s.bytes().all(|x| x.is_ascii_hexdigit())
            ),
        "invalid graph manifest"
    );
    m.raw.validate()?;
    for p in m.base.iter().chain(&m.deltas) {
        p.raw.validate()?;
        p.gzip.validate()?;
    }
    match m.format {
        1 if m.deltas.is_empty() && m.base.is_none() && m.gzip.is_none() => {}
        2 if m.deltas.is_empty() && m.base.is_none() => {
            m.gzip.as_ref().context("missing gzip")?.validate()?
        }
        3 if m.gzip.is_none()
            && m.base.is_some()
            && m.deltas.last().is_some_and(|d| d.raw == m.raw) => {}
        _ => bail!("invalid snapshot format"),
    }
    Ok(m)
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, rest) = input.split_at_checked(n).context("truncated delta")?;
    *input = rest;
    Ok(head)
}
fn int(input: &mut &[u8]) -> Result<i32> {
    Ok(i32::from_le_bytes(take(input, 4)?.try_into()?))
}
fn patch(source: &[u8], mut delta: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    for offset in (0..size).step_by(WINDOW) {
        let end = size.min(offset + WINDOW);
        let len = int(&mut delta)? as usize;
        if len == 0 {
            out.extend_from_slice(source.get(offset..end).context("missing unchanged bytes")?);
            continue;
        }
        ensure!(len <= end - offset + 4, "bad frame length");
        let mut frame = take(&mut delta, len)?;
        let start = offset.saturating_sub(WINDOW / 2).min(source.len());
        let dict = &source[start..source.len().min(offset + WINDOW + WINDOW / 2)];
        while !frame.is_empty() {
            let count = int(&mut frame)?;
            let n = count.unsigned_abs() as usize;
            ensure!(n > 0 && n <= end - out.len(), "invalid patch size");
            if count < 0 {
                out.extend_from_slice(take(&mut frame, n)?);
            } else {
                let from = (out.len() - offset)
                    .checked_add_signed(int(&mut frame)? as isize)
                    .context("invalid copy origin")?;
                out.extend_from_slice(dict.get(from..from + n).context("invalid copy bounds")?);
            }
        }
        ensure!(out.len() == end, "short delta frame");
    }
    ensure!(delta.is_empty(), "trailing delta");
    Ok(out)
}
fn encode_delta(prior: &[u8], target: &[u8]) -> Vec<u8> {
    // Copy unchanged 4 KiB SQLite pages; coalesce runs and encode only changed pages.
    let mut out = Vec::new();
    for (i, frame) in target.chunks(WINDOW).enumerate() {
        let offset = i * WINDOW;
        let header = out.len();
        out.extend_from_slice(&0i32.to_le_bytes());
        if prior.get(offset..offset + frame.len()) == Some(frame) {
            continue;
        }
        let mut pos = 0;
        let equal = |at: usize| {
            let end = frame.len().min(at + 4096);
            prior.get(offset + at..offset + end) == Some(&frame[at..end])
        };
        while pos < frame.len() {
            let start = pos;
            let copy = equal(pos);
            while pos < frame.len() && equal(pos) == copy {
                pos += 4096
            }
            pos = pos.min(frame.len());
            let n = (pos - start) as i32;
            if copy {
                out.extend_from_slice(&n.to_le_bytes());
                out.extend_from_slice(&(offset.min(WINDOW / 2) as i32).to_le_bytes());
            } else {
                out.extend_from_slice(&(-n).to_le_bytes());
                out.extend_from_slice(&frame[start..pos]);
            }
        }
        if out.len() - header > frame.len() + 8 {
            out.truncate(header + 4);
            out.extend_from_slice(&(-(frame.len() as i32)).to_le_bytes());
            out.extend_from_slice(frame);
        }
        let len = (out.len() - header - 4) as i32;
        out[header..header + 4].copy_from_slice(&len.to_le_bytes());
    }
    out
}
fn gzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    writer.write_all(data)?;
    Ok(writer.finish()?)
}
fn load(
    store: &Store,
    id: &Identity,
    ext: &str,
    limit: usize,
    total: &mut usize,
) -> Result<Vec<u8>> {
    let key = format!("objects/{}.{ext}", id.sha256);
    let data = store
        .get(&key, id.bytes)?
        .context("missing graph object")?
        .bytes;
    *total += data.len();
    id.check(&data)?;
    if ext == "sqlite" {
        return Ok(data);
    }
    let mut decoded = Vec::new();
    GzDecoder::new(&data[..])
        .take(limit as u64 + 1)
        .read_to_end(&mut decoded)?;
    ensure!(decoded.len() <= limit, "gzip expansion limit");
    Ok(decoded)
}
pub struct Restore {
    pub source: bool,
    pub revision: Option<String>,
    pub hash: String,
    pub bytes: usize,
}
/// The digest and Git revision of the published snapshot.
pub fn peek(store: &Store, id: &str) -> Result<(String, Option<String>)> {
    let raw = store
        .get(&manifest_key(id), 4096)?
        .context("missing graph manifest")?
        .bytes;
    let m = parse(&raw, id)?;
    Ok((m.raw.sha256, m.revision))
}
pub fn pull(store: &Store, id: &str, file: &Path) -> Result<Restore> {
    let raw = store
        .get(&manifest_key(id), 4096)?
        .context("missing graph manifest")?
        .bytes;
    restore(store, id, file, &raw)
}
fn restore(store: &Store, id: &str, file: &Path, raw: &[u8]) -> Result<Restore> {
    let m = parse(raw, id)?;
    let mut total = raw.len();
    let cached = if file.metadata().is_ok_and(|s| s.len() <= MAX as u64) {
        Some(fs::read(file)?)
    } else {
        None
    };
    let digest = cached.as_deref().map(Identity::new);
    if digest.as_ref() != Some(&m.raw) {
        let base = m.base.as_ref().map(|p| &p.raw).unwrap_or(&m.raw);
        let delta_idx = m
            .deltas
            .iter()
            .position(|p| Some(&p.raw) == digest.as_ref());
        let mut data = if delta_idx.is_some() || Some(base) == digest.as_ref() {
            cached.context("missing cache")?
        } else {
            drop(cached);
            let r = match m.format {
                1 => load(store, base, "sqlite", base.bytes, &mut total)?,
                _ => load(
                    store,
                    m.gzip
                        .as_ref()
                        .or_else(|| m.base.as_ref().map(|p| &p.gzip))
                        .context("missing base")?,
                    "sqlite.gz",
                    base.bytes,
                    &mut total,
                )?,
            };
            base.check(&r)?;
            r
        };
        for d in m.deltas.iter().skip(delta_idx.map_or(0, |i| i + 1)) {
            let delta = load(
                store,
                &d.gzip,
                "delta.gz",
                d.raw.bytes + d.raw.bytes.div_ceil(WINDOW) * 8,
                &mut total,
            )?;
            data = patch(&data, &delta, d.raw.bytes)?;
            d.raw.check(&data)?;
        }
        m.raw.check(&data)?;
        install(file, &data)?;
    }
    Ok(Restore {
        source: m.source,
        revision: m.revision,
        hash: m.raw.sha256,
        bytes: total,
    })
}
// Capture the precondition before the build. A racing CI job must never rebase
// its own publication onto a manifest it only observed after building.
pub struct Publisher<'a> {
    store: Store,
    id: &'a str,
    prior: &'a Path,
    old: Option<crate::store::Object>,
}
impl<'a> Publisher<'a> {
    pub fn begin(store: Store, id: &'a str, prior: &'a Path) -> Result<Self> {
        let old = store.get(&manifest_key(id), 4096)?;
        Ok(Self {
            store,
            id,
            prior,
            old,
        })
    }
    pub fn seed(&self, file: &Path, source: bool) -> Result<usize> {
        let Some(old) = &self.old else { return Ok(0) };
        if parse(&old.bytes, self.id)?.source != source {
            return Ok(0);
        }
        let out = restore(&self.store, self.id, self.prior, &old.bytes)?;
        let db = rusqlite::Connection::open_with_flags(
            self.prior,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        if app == 0x4d470002 {
            ensure!(
                db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? == "ok",
                "invalid builder base"
            );
            let data = fs::read(self.prior)?;
            ensure!(sha(&data) == out.hash, "builder base changed");
            install(file, &data)?;
        }
        Ok(out.bytes)
    }
    pub fn publish(
        self,
        file: &Path,
        revision: Option<String>,
        source: bool,
        scip: bool,
    ) -> Result<usize> {
        let Self {
            store,
            id,
            prior,
            old,
        } = self;
        let key = manifest_key(id);
        let previous = old.as_ref().map(|o| parse(&o.bytes, id)).transpose()?;
        ensure!(
            file.metadata()?.len() <= MAX as u64,
            "split snapshot at 512 MiB"
        );
        let data = fs::read(file)?;
        let raw = Identity::new(&data);
        if previous.as_ref().is_some_and(|p| {
            p.source == source && p.scip == scip && p.raw == raw && p.revision == revision
        }) {
            return Ok(0);
        }
        let mut m = Manifest {
            id: id.to_string(),
            format: 2,
            published: chrono::Utc::now().to_rfc3339(),
            raw: raw.clone(),
            source,
            scip,
            revision,
            base: None,
            deltas: vec![],
            gzip: None,
        };
        let mut written = 0;
        if let Some(prev) = previous.filter(|p| {
            p.source == source
                && p.format >= 2
                && p.deltas.len() < 8
                && p.raw.bytes <= raw.bytes * 2
        }) && prior
            .metadata()
            .is_ok_and(|s| s.len() == prev.raw.bytes as u64)
        {
            let old_data = fs::read(prior)?;
            if prev.raw.check(&old_data).is_ok() {
                let base = match prev.base {
                    Some(b) => b,
                    None => Part {
                        raw: prev.raw,
                        gzip: prev.gzip.context("missing gzip")?,
                    },
                };
                let patch = gzip(&encode_delta(&old_data, &data))?;
                if prev.deltas.iter().map(|d| d.gzip.bytes).sum::<usize>() + patch.len()
                    <= base.gzip.bytes / 2
                {
                    let gzip = Identity::new(&patch);
                    store.immutable(&format!("objects/{}.delta.gz", gzip.sha256), &patch)?;
                    written = patch.len();
                    m.format = 3;
                    m.base = Some(base);
                    m.deltas = prev.deltas;
                    m.deltas.push(Part { raw, gzip });
                }
            }
        }
        if written == 0 {
            let compressed = gzip(&data)?;
            let gzip = Identity::new(&compressed);
            gzip.validate()?;
            store.immutable(&format!("objects/{}.sqlite.gz", gzip.sha256), &compressed)?;
            written = compressed.len();
            m.gzip = Some(gzip);
        }
        let bytes = serde_json::to_vec(&m)?;
        ensure!(
            bytes.len() <= 4096 && store.cas(&key, &bytes, old.as_ref().map(|x| x.tag.as_str()))?,
            "graph publication raced, refresh before republishing"
        );
        install(prior, &data)?;
        Ok(written + bytes.len())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_publication_uses_pre_build_manifest() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let first_cache = root.join("first");
        let late_cache = root.join("late");
        let input = root.join("candidate");
        let store = || Store::Local(root.join("objects"));
        let first = Publisher::begin(store(), "test", &first_cache)?;
        let late = Publisher::begin(store(), "test", &late_cache)?;
        fs::write(&input, b"winning snapshot")?;
        first.publish(&input, None, false, false)?;
        fs::write(&input, b"stale snapshot")?;
        assert!(late.publish(&input, None, false, false).is_err());
        let reader = root.join("reader");
        pull(&store(), "test", &reader)?;
        assert_eq!(fs::read(reader)?, b"winning snapshot");
        Ok(())
    }
    #[test]
    fn deltas_grow_shrink_and_reject_bad_frames() {
        for n in [1, 4100, WINDOW - 1, WINDOW, WINDOW * 2 + 17] {
            let x = vec![8; WINDOW + 2];
            let mut y = vec![8; n];
            y[n - 1] = 7;
            let mut d = encode_delta(&x, &y);
            assert_eq!(patch(&x, &d, n).unwrap(), y);
            d.push(0);
            assert!(patch(&x, &d, n).is_err());
            assert!(patch(&x, &d[..d.len() - 2], n).is_err());
        }
    }
}
