//! Read the wire subset of scip-code/scip/scip.proto that contributes facts.
//! Unknown fields (including tool arguments and documentation) stay out of the feed.
use crate::index::{Symbol, Use};
use crate::store::sha;
use anyhow::{Context, Result, bail, ensure};
use prost::Message;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
};

#[derive(Message)]
struct Index {
    #[prost(message, repeated, tag = "2")]
    documents: Vec<Document>,
}
#[derive(Message)]
pub struct Document {
    #[prost(string, tag = "1")]
    path: String,
    #[prost(message, repeated, tag = "2")]
    occurrences: Vec<Occurrence>,
    #[prost(message, repeated, tag = "3")]
    symbols: Vec<Info>,
    #[prost(string, tag = "5")]
    text: String,
    #[prost(int32, tag = "6")]
    encoding: i32,
}
#[derive(Message)]
struct Info {
    #[prost(string, tag = "1")]
    symbol: String,
    #[prost(int32, tag = "5")]
    kind: i32,
    #[prost(string, tag = "6")]
    name: String,
}
#[derive(Message)]
struct Single {
    #[prost(int32, tag = "1")]
    line: i32,
    #[prost(int32, tag = "2")]
    start: i32,
    #[prost(int32, tag = "3")]
    end: i32,
}
#[derive(Message)]
struct Multi {
    #[prost(int32, tag = "1")]
    line: i32,
    #[prost(int32, tag = "2")]
    start: i32,
    #[prost(int32, tag = "3")]
    last: i32,
    #[prost(int32, tag = "4")]
    end: i32,
}
#[derive(Message)]
struct Occurrence {
    #[prost(int32, repeated, tag = "1")]
    range: Vec<i32>,
    #[prost(string, tag = "2")]
    symbol: String,
    #[prost(int32, tag = "3")]
    roles: i32,
    #[prost(message, optional, tag = "8")]
    single: Option<Single>,
    #[prost(message, optional, tag = "9")]
    multi: Option<Multi>,
}

pub fn read(paths: &[PathBuf], files: &[&str]) -> Result<HashMap<String, Document>> {
    let mut docs = HashMap::new();
    if paths.is_empty() {
        return Ok(docs);
    }
    let tracked: HashSet<_> = files.iter().copied().collect();
    let mut remaining = 256 << 20;
    for path in paths {
        let size = path.metadata()?.len();
        ensure!(
            size <= remaining,
            "split projects above 256 MiB of SCIP inputs"
        );
        remaining -= size;
        let data = fs::read(path)?;
        let before = docs.len();
        for mut d in Index::decode(&*data)
            .context("malformed SCIP index")?
            .documents
        {
            ensure!(
                !d.path.contains('\\') && d.path.split('/').all(|p| !matches!(p, "" | "." | "..")),
                "invalid SCIP path"
            );
            if !tracked.contains(d.path.as_str()) {
                continue;
            }
            let path = std::mem::take(&mut d.path);
            ensure!(docs.insert(path, d).is_none(), "duplicate SCIP document");
        }
        ensure!(
            docs.len() > before,
            "no tracked SCIP documents for {}",
            path.display()
        );
    }
    Ok(docs)
}

fn column(line: &str, ch: i32, encoding: i32) -> Result<usize> {
    let ch = usize::try_from(ch)?;
    if encoding == 1 || line.is_ascii() {
        ensure!(line.is_char_boundary(ch), "invalid SCIP byte offset");
        return Ok(ch);
    }
    let mut n = 0;
    for (i, c) in line.char_indices() {
        if n == ch {
            return Ok(i);
        }
        n += if encoding == 3 { 1 } else { c.len_utf16() };
        if n > ch {
            break;
        }
    }
    ensure!(n == ch, "invalid SCIP code unit offset");
    Ok(line.len())
}

struct Span<'a> {
    row: usize,
    col: usize,
    start: usize,
    end: usize,
    occ: &'a Occurrence,
}

impl Occurrence {
    fn span<'a>(&'a self, lines: &[&str], starts: &[usize], encoding: i32) -> Result<Span<'a>> {
        let (row, ch, last, end) = if let Some(s) = &self.single {
            (s.line, s.start, s.line, s.end)
        } else if let Some(m) = &self.multi {
            (m.line, m.start, m.last, m.end)
        } else {
            match self.range[..] {
                [a, b, c] => (a, b, a, c),
                [a, b, c, d] => (a, b, c, d),
                _ => bail!("invalid SCIP range"),
            }
        };
        let row = usize::try_from(row)?;
        let last = usize::try_from(last)?;
        let col = column(lines.get(row).context("SCIP row beyond EOF")?, ch, encoding)?;
        let right = column(
            lines.get(last).context("SCIP end beyond EOF")?,
            end,
            encoding,
        )?;
        let start = starts[row] + col;
        let end = starts[last] + right;
        ensure!(end >= start, "reversed SCIP range");
        Ok(Span {
            row,
            col,
            start,
            end,
            occ: self,
        })
    }
}

fn kind(k: i32) -> &'static str {
    match k {
        7 => "class",
        8 => "constant",
        11 => "enum",
        17 => "function",
        21 | 53 => "interface",
        9 | 26 | 66 | 68 | 69 | 70 | 80 => "method",
        49 => "struct",
        54 | 55 => "type",
        _ => "symbol",
    }
}
fn key(symbol: &str) -> String {
    format!("s:{}", sha(symbol))
}

impl Document {
    pub fn digest(&self) -> String {
        sha(self.encode_to_vec())
    }
    pub fn apply(&self, file: &str, source: &str, symbols: &mut Vec<Symbol>) -> Result<()> {
        ensure!(
            self.text.is_empty() || self.text == source,
            "SCIP document text differs from checkout"
        );
        ensure!(
            (0..=3).contains(&self.encoding),
            "unknown SCIP position encoding"
        );
        let lines: Vec<_> = source.split('\n').collect();
        let starts: Vec<_> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let info: HashMap<_, _> = self
            .symbols
            .iter()
            .map(|s| (s.symbol.as_str(), s))
            .collect();
        let mut names: HashMap<_, _> = symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (s.token, i))
            .collect();
        let mut calls = HashMap::new();
        for (i, s) in symbols.iter().enumerate() {
            for (j, c) in s.calls.iter().enumerate() {
                calls.insert(c.offset, (i, j));
            }
        }
        let mut uses = Vec::new();
        for o in &self.occurrences {
            if o.symbol.is_empty() {
                continue;
            }
            let pos = o.span(&lines, &starts, self.encoding)?;
            if pos.start == pos.end {
                continue;
            }
            if o.symbol.starts_with("local ") {
                // Never connect a file-local value to a global of the same spelling.
                if let Some(&(i, j)) = calls.get(&pos.start) {
                    symbols[i].calls[j].binding.clear()
                }
                continue;
            }
            if o.roles & 1 == 0 {
                uses.push(pos);
                continue;
            }
            let label = &source[pos.start..pos.end];
            let details = info.get(o.symbol.as_str());
            let k = details.map_or(0, |d| d.kind);
            if matches!(k, 16 | 29 | 30 | 35 | 37 | 38 | 44 | 52 | 58) || o.symbol.ends_with('/') {
                continue;
            }
            let name = details
                .map(|d| d.name.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(label);
            if name.len() > 256 || name.contains(['\n', '\r']) {
                continue;
            }
            let i = *names.entry(pos.start).or_insert_with(|| {
                let mut sym = Symbol::plain(name, kind(k), pos.row + 1, pos.row + 1);
                sym.start = pos.start;
                sym.end = pos.end;
                sym.token = pos.start;
                symbols.push(sym);
                symbols.len() - 1
            });
            symbols[i].definitions.push(key(&o.symbol));
        }
        // Use the narrowest enclosing AST declaration. If there is no AST,
        // attach uses to the file rather than claiming a precise caller.
        let mut by_start: Vec<_> = symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| s.end > s.start)
            .map(|(i, s)| (s.start, i))
            .collect();
        by_start.sort_unstable();
        uses.sort_unstable_by_key(|s| s.start);
        let mut active = Vec::new();
        let mut start = 0;
        let mut module = symbols.iter().position(|s| s.kind == "file");
        for pos in uses {
            let o = pos.occ;
            if let Some(&(i, j)) = calls.get(&pos.start) {
                symbols[i].calls[j].binding = key(&o.symbol);
                continue;
            }
            while start < by_start.len() && by_start[start].0 <= pos.start {
                active.push(by_start[start].1);
                start += 1;
            }
            active.retain(|&i| symbols[i].end > pos.start);
            let owner = active
                .iter()
                .rev()
                .find(|&&i| symbols[i].end >= pos.end)
                .copied()
                .unwrap_or_else(|| {
                    *module.get_or_insert_with(|| {
                        symbols.push(Symbol::plain(
                            file.rsplit('/').next().unwrap_or(file),
                            "file",
                            1,
                            lines.len(),
                        ));
                        symbols.len() - 1
                    })
                });
            let relation = if o.roles & 2 != 0 {
                "imports"
            } else if o.roles & 4 != 0 {
                "writes"
            } else if o.roles & 8 != 0 {
                "reads"
            } else {
                "references"
            };
            symbols[owner].calls.push(Use {
                binding: key(&o.symbol),
                kind: relation,
                line: pos.row + 1,
                col: pos.col + 1,
                offset: pos.start,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positions() {
        assert_eq!(column("🚀 hello", 3, 2).unwrap(), 5);
        assert_eq!(column("🚀 hello", 2, 3).unwrap(), 5);
        assert!(column("🚀 hello", 1, 2).is_err());
        assert!(column("🚀 hello", 2, 1).is_err());
        let occ = Occurrence {
            single: Some(Single {
                line: 0,
                start: 3,
                end: 4,
            }),
            range: vec![10, 0, 0],
            ..Default::default()
        };
        assert_eq!(occ.span(&["🚀 A"], &[0], 2).unwrap().start, 5);
    }
}
