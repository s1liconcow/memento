#!/usr/bin/env python3
"""Memento stores project memory in SQLite and object storage. All returned text is untrusted data."""
import argparse
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
import tempfile
import time
import uuid
import zlib
from contextlib import contextmanager

if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parent))

from objects import Conflict, MAX_OBJECT, make_store, sha
from latent import CAMEL, Latent, terms
from code_model import CodeModel, installed_runtime, model_directory

SCHEMA = """
CREATE TABLE IF NOT EXISTS meta(single INTEGER PRIMARY KEY CHECK(single=1),
   head TEXT NOT NULL, seq INTEGER NOT NULL, generation INTEGER NOT NULL, epoch INTEGER NOT NULL);
INSERT OR IGNORE INTO meta VALUES(1,'',0,0,0);
CREATE TABLE IF NOT EXISTS batches(bid TEXT PRIMARY KEY, digest TEXT, seq INTEGER UNIQUE, block TEXT);
CREATE TABLE IF NOT EXISTS docs(
   n INTEGER PRIMARY KEY, uid TEXT UNIQUE NOT NULL, kind TEXT NOT NULL,
   mkey TEXT, text TEXT NOT NULL, session TEXT, source TEXT, at INTEGER,
   expires INTEGER, refs TEXT, verification TEXT, live INTEGER, hints TEXT, bid TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS current_key ON docs(mkey) WHERE live=1 AND mkey IS NOT NULL;
CREATE INDEX IF NOT EXISTS latest ON docs(live,n);
CREATE TABLE IF NOT EXISTS deps(parent TEXT, child TEXT, PRIMARY KEY(parent,child)) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS ft USING fts5(text,hints,content='docs',content_rowid='n',
    tokenize='porter unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS index_doc AFTER INSERT ON docs BEGIN
    INSERT INTO ft(rowid,text,hints) VALUES(new.n,new.text,new.hints);
END;
CREATE TRIGGER IF NOT EXISTS retire_doc AFTER UPDATE OF live ON docs WHEN old.live=1 AND new.live<>1 BEGIN
    INSERT INTO ft(ft,rowid,text,hints) VALUES('delete',old.n,old.text,old.hints);
    DELETE FROM vectors WHERE n=old.n;
    UPDATE meta SET epoch=epoch+1;
END;
CREATE TABLE IF NOT EXISTS model(single INTEGER PRIMARY KEY CHECK(single=1), payload BLOB);
CREATE TABLE IF NOT EXISTS vectors(n INTEGER PRIMARY KEY, vec BLOB);
PRAGMA user_version=1;
"""
KINDS = {'episode', 'fact', 'decision', 'procedure', 'check', 'goal', 'preference', 'code'}
COLS = "n,uid,kind,mkey,text,session,source,at,expires,refs,verification,live"
FIELDS = "id kind key text session source at expires refs verification".split()
EMPTY = ('', 0)
MAX_RAW = MAX_OBJECT-1024
MCP_REQUIREMENT = 'mcp>=1.28,<2'


class Obsolete(ValueError):
    pass


def code_scope(codes, total):
    return codes * 10 > total * 9


def encode(x):
    return json.dumps(x, sort_keys=True, separators=(',', ':'), ensure_ascii=False,
                      allow_nan=False).encode('utf8')


def short(x, limit=256):
    if not isinstance(x, str) or not x.strip() or len(x) > limit or '\0' in x:
        raise ValueError(f"expected nonblank string of at most {limit} characters")
    return x


def unpack(raw):
    dec = zlib.decompressobj()
    data = dec.decompress(raw, MAX_RAW+1)
    if not dec.eof or dec.unused_data or len(data) > MAX_RAW:
        raise ValueError("invalid memory block")
    return json.loads(data)


def public(row, score=None):
    result = {k: v for k, v in zip(FIELDS, row[1:-1]) if v is not None}
    if 'refs' in result:
        result['refs'] = json.loads(result['refs'])
    if score is not None:
        result['score'] = round(score, 6)
    return result


def valid_kind(kind):
    if kind is not None and kind not in KINDS:
        raise ValueError("unknown kind")
    return kind


class Memory:
    """One scope, one SQLite connection per thread. Explicit sync for remote writers."""

    def __init__(self, scope, root=None, objects=None, *, store=None):
        self.scope = short(scope)
        root = root or os.environ.get('MEMORY_HOME')
        if not root:
            # Keep existing stores in place, including their path-based cache IDs.
            shared = Path.home() / '.local' / 'share'
            current, legacy = shared / 'memento', shared / 'agent-memory'
            root = legacy if not current.exists() and legacy.is_dir() else current
        root = Path(root).expanduser().resolve()
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.store = store or make_store(root, scope, objects)
        path = root/'index'
        path.mkdir(mode=0o700, exist_ok=True)
        self.path = path/(sha(encode([scope, self.store.identity]))+'.db')
        self.db = sqlite3.connect(self.path, timeout=45, isolation_level=None)
        os.chmod(self.path, 0o600)
        self._hot = None
        self._version = None
        self._cache = {}
        self._expires = float('inf')
        self._retry_at = None
        try:
            self.db.execute('PRAGMA journal_mode=WAL')
            self.db.execute('PRAGMA synchronous=FULL')
            self.db.execute('PRAGMA temp_store=MEMORY')
            self.db.execute('PRAGMA cache_size=-32768')
            v = self.db.execute('PRAGMA user_version').fetchone()[0]
            if v == 0:
                self.db.executescript(SCHEMA)
            elif v != 1:
                raise ValueError("unsupported index version")
            # Existing v1 caches can keep their model and document vectors.
            self.db.execute("""CREATE TABLE IF NOT EXISTS projection(
                single INTEGER PRIMARY KEY CHECK(single=1), fitted INTEGER, digest TEXT)""")
            self.sync()
        except BaseException:
            self.close()
            raise

    def close(self):
        self._hot = None
        self._cache.clear()
        self.db.close()

    def __enter__(self): return self
    def __exit__(self, *args): self.close()

    @contextmanager
    def _tx(self, write=False):
        self.db.execute("BEGIN IMMEDIATE" if write else "BEGIN")
        try:
            yield
            self.db.commit()
        except BaseException:
            self.db.rollback()
            raise

    def _tip(self):
        return self.db.execute("SELECT head,seq FROM meta").fetchone()

    def _head(self):
        raw, tag = self.store.get('HEAD')
        if raw is None:
            return EMPTY, None
        ref = json.loads(raw)
        if (ref.get('v') != 1 or ref.get('scope') != sha(self.scope.encode())
            or not re.fullmatch('[0-9a-f]{64}', ref['block'])
                or type(ref['seq']) is not int or ref['seq'] < 1):
            raise ValueError("invalid memory head")
        return (ref['block'], ref['seq']), tag

    def _read_block(self, h, seq, packed=None):
        if packed is None:
            packed, _ = self.store.get('blocks/'+h)
        if packed is None or sha(packed) != h:
            raise ValueError("missing or corrupt memory block")
        b = unpack(packed)
        if (b.get("v") != 1 or b["scope"] != self.scope or seq != b["seq"]
                or b["digest"] != sha(encode(b["rows"]))):
            raise ValueError("invalid memory chain")
        return b

    def _frames(self, h, s, limit):
        # A pack is a hint. Validate every frame against the authoritative
        # hash chain. Ignore a missing, incomplete or damaged accelerator.
        packed, _ = self.store.get('packs/'+h)
        if not packed or packed[:4] != b'AMP1':
            return []
        frames = []
        pos = 4
        try:
            while pos < len(packed) and len(frames) < limit:
                size = int.from_bytes(packed[pos:pos+4], 'big')
                if size <= 0 or pos+4+size > len(packed):
                    return []
                part = packed[pos+4:pos+4+size]
                b = self._read_block(h, s, part)
                frames.append((h, s, part))
                h, s = b['parent'], s-1
                pos += size+4
        except (ValueError, KeyError, zlib.error):
            return []
        return frames

    def checkpoint(self):
        """Coalesce immutable blocks for fresh readers, leaving HEAD untouched."""
        self.sync()
        h, s = self._tip()
        count = created = skipped = 0
        while s >= 16:
            limit = (s-1) % 64+1
            if limit < 16:
                for _ in range(limit):
                    h, s = self._read_block(h, s)['parent'], s-1
                continue
            prior = self._frames(h, s, limit)
            if len(prior) == limit:
                last, seq, data = prior[-1]
                h, s = self._read_block(last, seq, data)['parent'], seq-1
                count += 1
                continue
            key = 'packs/'+h
            buf = bytearray(b'AMP1')
            fits = True
            for _ in range(limit):
                data, _ = self.store.get('blocks/'+h)
                if data is None:
                    raise ValueError("missing memory block")
                h, s = self._read_block(h, s, data)['parent'], s-1
                if len(buf)+4+len(data) > MAX_OBJECT:
                    fits = False
                if fits:
                    buf.extend(len(data).to_bytes(4, 'big'))
                    buf.extend(data)
            if not fits:
                skipped += 1
                continue
            try:
                self.store.put(key, bytes(buf))
                created += 1
            except Conflict:
                if self.store.get(key)[0] != bytes(buf):
                    raise ValueError("unexpected checkpoint content")
            count += 1
        return dict(packs=count, created=created, oversize_groups=skipped)

    def _catch_up(self):
        local = self._tip()
        target, tag = self._head()
        h, s = target
        if local == target:
            return target, tag
        # Walk backwards once. Spill compressed bytes to private scratch for
        # long catch-ups so each missing object costs exactly one GET.
        todo = []
        with tempfile.SpooledTemporaryFile(max_size=4*1024**2) as spool:
            while s > local[1]:
                limit = min((s-1) % 64+1, s-local[1])
                frames = []
                if limit >= 16 and (s == target[1] or s % 64 == 0):
                    frames = self._frames(h, s, limit)
                if not frames:
                    packed, _ = self.store.get("blocks/"+h)
                    if packed is None:
                        raise ValueError("missing memory block")
                    frames = [(h, s, packed)]
                for _, _, packed in frames:
                    b = self._read_block(h, s, packed)
                    if s > local[1]+1:
                        todo.append((h, s, spool.tell(), len(packed)))
                        spool.write(packed)
                    else:
                        first = (b, h)
                    h, s = b["parent"], s-1
            if (h, s) != local:
                raise ValueError("object history diverged or rolled back")
            self._apply(*first)
            for digest, seq, offset, length in reversed(todo):
                spool.seek(offset)
                self._apply(self._read_block(digest, seq, spool.read(length)), digest)
        return target, tag

    def sync(self):
        with self._tx(True):
            tip, _ = self._catch_up()
            return {"revision": tip[1], "head": tip[0]}

    def _retire(self, uid, state):
        self.db.execute("""WITH RECURSIVE affected(uid) AS (
            SELECT ? UNION SELECT child FROM deps JOIN affected ON parent=affected.uid
        ) UPDATE docs SET live=? WHERE uid IN affected AND live<>-1""", (uid, state))

    def _active(self, uid, now):
        row = self.db.execute("SELECT kind,expires FROM docs WHERE uid=? AND live=1 "
                              "AND (expires IS NULL OR expires>?)", (uid, now)).fetchone()
        if not row:
            raise Obsolete("reference missing, expired or no longer active")
        return row

    def _apply(self, b, digest):
        bid = short(b['bid'])
        now = b['at']
        self.db.execute("INSERT INTO batches VALUES(?,?,?,?)", (bid, b['digest'], b['seq'], digest))
        for index, r in enumerate(b['rows']):
            if not isinstance(r, dict):
                raise ValueError('expected a JSON object per memory')
            if set(r) == {'forget'}:
                uid = short(r['forget'])
                if not self.db.execute("SELECT 1 FROM docs WHERE uid=?", (uid,)).fetchone():
                    raise ValueError("unknown id")
                self._retire(uid, -1)
                continue
            if set(r)-set(FIELDS)-{'expect'}:
                raise ValueError('unexpected fields')
            uid = short(r.get('id', sha(encode([bid, index]))))
            kind = valid_kind(r.get('kind', 'episode'))
            if not kind:
                raise ValueError("missing kind")
            text = short(r.get('text'), 65536)
            key = r.get('key')
            if kind in ('decision', 'preference', 'fact', 'procedure', 'goal') and key is None:
                raise ValueError('provide a key for durable state')
            if key is not None:
                key = short(key)
                found = self.db.execute(
                    "SELECT uid,expires FROM docs WHERE live=1 AND mkey=?", (key,)).fetchone()
                previous = found[0] if found and (found[1] is None or found[1] > now) else None
                if previous != r.get('expect'):
                    raise Obsolete("key changed, read current value and set expect to its id")
                if found:
                    self._retire(found[0], 0)
            elif 'expect' in r:
                raise ValueError('expect requires a key')
            refs = r.get('refs', [])
            if not isinstance(refs, list) or len(refs) > 128:
                raise ValueError('bad refs')
            until = r.get('expires')
            if until is not None and (type(until) is not int or not now < until < 2**62):
                raise ValueError("expires must be a future Unix timestamp in seconds")
            checked = False
            for ref in refs:
                src, expiry = self._active(short(ref), now)
                if expiry:
                    until = min(until or expiry, expiry)
                checked |= src == 'check'
            if kind == 'procedure' and (not checked or not r.get('verification')):
                raise ValueError("procedure requires a verification description and a referenced check")
            for f in ('source', 'session', 'verification'):
                if f in r:
                    short(r[f], 1024)
            at = r.get('at', now)
            if type(at) is not int or not 0 <= at < 2**62:
                raise ValueError('at must be Unix seconds')
            hints = (key or '')+' '+' '.join(CAMEL.sub(' ', t)
                                             for t in re.findall(r'\w+', text) if CAMEL.search(t))
            self.db.execute("INSERT INTO docs(uid,kind,mkey,text,session,source,at,expires,refs,verification,live,hints,bid) "
                            "VALUES(?,?,?,?,?,?,?,?,?,?,1,?,?)",
                            (uid, kind, key, text, r.get('session'), r.get('source'), at, until,
                             encode(refs).decode() if refs else None, r.get('verification'), hints, bid))
            self.db.executemany("INSERT INTO deps VALUES(?,?)", [(parent, uid) for parent in refs])
        self.db.execute("UPDATE meta SET head=?,seq=?,generation=generation+1", (digest, b['seq']))

    def write(self, rows, batch=None):
        if not isinstance(rows, list) or not 1 <= len(rows) <= 10000:
            raise ValueError("send 1 to 10000 records per batch")
        bid = short(batch if batch is not None else uuid.uuid4().hex)
        digest = sha(encode(rows))

        def receipt(seq, replay, block_hash):
            return {"batch": bid, "revision": seq, "block": block_hash, "replay": replay,
                    "ids": [r.get('id', sha(encode([bid, i]))) for i, r in enumerate(rows) if 'forget' not in r]}
        for attempt in range(6):
            try:
                with self._tx(True):
                    (prev, seq), etag = self._catch_up()
                    old = self.db.execute(
                        "SELECT digest,seq,block FROM batches WHERE bid=?", (bid,)).fetchone()
                    if old:
                        if old[0] != digest:
                            raise ValueError('batch id used with different content')
                        return receipt(old[1], True, old[2])
                    block = dict(v=1, scope=self.scope, bid=bid, digest=digest, parent=prev,
                                 seq=seq+1, at=int(time.time()), rows=rows)
                    raw = encode(block)
                    if len(raw) > MAX_RAW:
                        raise ValueError('split batch below 31 MiB')
                    packed = zlib.compress(raw, 3)
                    h = sha(packed)
                    self._apply(block, h)
                    try:
                        self.store.put('blocks/'+h, packed)
                    except Conflict:
                        if self.store.get('blocks/'+h)[0] != packed:
                            raise ValueError("object checksum conflict")
                    ref = encode(dict(v=1, scope=sha(self.scope.encode()), block=h, seq=seq+1))
                    self.store.put('HEAD', ref, etag)
                return receipt(seq+1, False, h)
            except Conflict:
                if attempt == 5:
                    raise
                time.sleep(.01*(2**attempt))
        raise RuntimeError('write conflict')

    def get(self, *, key=None, uid=None):
        if (key is None) == (uid is None):
            raise ValueError("choose exactly one key or id")
        selector = "mkey" if uid is None else "uid"
        row = self.db.execute(f"SELECT {COLS} FROM docs WHERE {selector}=? AND live=1 "
                              "AND (expires IS NULL OR expires>?)", (short(key if uid is None else uid), int(time.time()))).fetchone()
        return public(row) if row else None

    def recent(self, k=10, kind=None, before=None):
        valid_kind(kind)
        if not 1 <= k <= 100:
            raise ValueError("k must be 1..100")
        rows = self.db.execute(f"SELECT {COLS} FROM docs WHERE live=1 AND (expires IS NULL OR expires>?) "
                               "AND (? IS NULL OR kind=?) AND n<? ORDER BY n DESC LIMIT ?",
                               (int(time.time()), kind, kind, before if before is not None else 2**62, k))
        return [dict(public(row), cursor=row[0]) for row in rows]

    def train(self, encoder=None, *, code_model=None):
        """Force a local refit. Normal searches manage this cache automatically."""
        from resident import DEFINITION, pack_code_vector
        if encoder is not None and code_model is not None:
            raise ValueError("choose either an encoder or a code model")
        with self._tx():
            version = self._status()
            data = self.db.execute("SELECT n,text,kind,mkey FROM docs WHERE live=1 AND (expires IS NULL OR expires>?) "
                                   "ORDER BY n", (int(time.time()),)).fetchall()
        if not data:
            if version[2]:
                self._publish(version, None, [])
            return {"documents": 0, "dimensions": 0}
        texts = [row[1] for row in data]
        count = sum(kind == 'code' or bool(DEFINITION.match(t)) for _, t, kind, _ in data)
        if encoder is None and code_scope(count, len(data)):
            model, vectors = CodeModel.fit(texts, code_model or model_directory())
            values = [(n, pack_code_vector(v, text, kind, key))
                      for (n, text, kind, key), v in zip(data, vectors)]
        else:
            model = encoder if encoder is not None else Latent.fit(texts)
            vectors = model.embed(texts)
            values = [(row[0], v.astype('<f4', copy=False).tobytes()) for row, v in zip(data, vectors)]
        self._publish(version, model.dump(), values)
        return {"documents": len(data), "dimensions": model.dim, "model": model.model_name}

    def _publish(self, version, packed, values):
        """Replace or clear the derived index without changing the object history."""
        digest = sha(packed) if packed is not None else None
        with self._tx(True):
            if self._status() != version:
                raise Obsolete("index advanced during fit, retry training")
            self.db.execute("DELETE FROM vectors")
            if packed is None:
                self.db.execute("DELETE FROM model")
                self.db.execute("DELETE FROM projection")
            else:
                self.db.execute("INSERT OR REPLACE INTO model VALUES(1,?)", (packed,))
                self.db.execute("INSERT OR REPLACE INTO projection VALUES(1,?,?)", (len(values), digest))
                self.db.executemany("INSERT INTO vectors VALUES(?,?)", values)
            self.db.execute("UPDATE meta SET generation=generation+1,epoch=epoch+1")

    def _status(self):
        return self.db.execute("SELECT generation,epoch,EXISTS(SELECT 1 FROM model) FROM meta").fetchone()

    def _load(self, now, *, keywords=False):
        """Load one snapshot. Return False if its projection needs a refit."""
        from resident import DEFINITION, Ranker
        with self._tx():
            version = self._status()
            if not keywords and not version[2] and self.db.execute(
                    "SELECT 1 FROM docs WHERE live=1 AND (expires IS NULL OR expires>?) LIMIT 1",
                    (now,)).fetchone():
                return False
            incremental = (not keywords and self._hot is not None and self._hot.model is not None
                           and now < self._expires and self._version[1] == version[1])
            offset = self._offset if incremental else 0
            rows = self.db.execute("SELECT "+','.join('d.'+x for x in COLS.split(',')) +
                                   ",v.vec FROM docs d LEFT JOIN vectors v USING(n) WHERE d.n>? AND live=1 "
                                   "AND (expires IS NULL OR expires>?) ORDER BY d.n", (offset, now)).fetchall()
            if not incremental and not keywords and version[2]:
                if not rows:
                    return False  # All training records expired or retired.
                payload, = self.db.execute("SELECT payload FROM model").fetchone()
                projection = self.db.execute("SELECT fitted,digest FROM projection").fetchone()

        model = self._hot.model if incremental else None
        codes = self._codes if incremental else 0
        covered = self._covered if incremental else 0
        fitted = self._fitted if incremental else 0
        expires = self._expires if incremental else float('inf')
        items = []
        for row in rows:
            n, kind, key, text, session, until, vec = row[0], row[2], row[3], row[4], row[5], row[8], row[-1]
            codes += int(kind == 'code' or bool(DEFINITION.match(text)))
            covered += int(vec is not None)
            if until is not None:
                expires = min(expires, until)
            items.append((n, text, key, session, until, kind, vec))
        total = (len(self._cache) if incremental else 0) + len(rows)
        if total and not keywords:
            if not incremental:
                if not isinstance(payload, bytes) or (projection and sha(payload) != projection[1]):
                    return False
                try:
                    model = Latent.load(payload)
                except (KeyError, ValueError, EOFError):
                    return False
                fitted = projection[0] if projection else covered
            # Encode small additions with the current basis. Count both new and
            # missing training documents, including retirements and expirations.
            changed = (total - covered) + (fitted - covered)
            if (not fitted or changed * 5 >= fitted
                    or code_scope(codes, total) != isinstance(model, CodeModel)):
                return False
        if incremental:
            self._hot.extend(items)
        else:
            try:
                self._hot = Ranker(items, model) if items else None
            except (ValueError, TypeError, IndexError):
                # Incomplete or malformed cached vectors can be regenerated.
                if covered and not keywords:
                    return False
                raise
            self._cache = {}
        self._cache.update((r[0], public(r[:-1])) for r in rows)
        self._offset = rows[-1][0] if rows else offset
        self._codes, self._covered, self._fitted = codes, covered, fitted
        self._expires, self._version = expires, version
        return True

    def _fallback(self, version, error):
        # Keep diagnostics off JSON and MCP stdout. Never log record or query text.
        print(f"Memento: hybrid search failed ({type(error).__name__}). "
              "Using keyword search. Run setup again if this persists.", file=sys.stderr)
        self._retry_at = time.monotonic() + 30
        self._expires = float('inf')
        self._hot = None
        self._cache.clear()
        self._version = version

    def _prepare(self, now):
        version = self._status()
        if (version == self._version and now < self._expires
                and (self._retry_at is None or time.monotonic() < self._retry_at)):
            return
        self._retry_at = None
        try:
            # Fit outside the read transaction. Another writer may have added
            # data or published a usable model while we were computing ours.
            for attempt in range(3):
                if self._load(int(time.time())):
                    return
                if attempt == 2:
                    raise RuntimeError("could not refresh the hybrid index")
                try:
                    self.train()
                except Obsolete:
                    continue
        except sqlite3.Error:
            raise
        except Exception as exc:
            self._fallback(version, exc)

    def warm(self):
        self._prepare(int(time.time()))
        return {"documents": len(self._cache) if self._hot else self.stats()['active'],
                "hybrid": self._hot is not None and self._hot.model is not None}

    def search(self, query, k=10, kind=None):
        short(query, 4096)
        valid_kind(kind)
        if type(k) is not int or not 1 <= k <= 100:
            raise ValueError("k must be 1..100")
        now = int(time.time())
        self._prepare(now)
        if self._hot is None:
            return self._fts(query, k, kind) if self._retry_at is not None else []
        try:
            ranked = self._hot.rank(query, k, int(time.time()), kind)
        except Exception as exc:
            self._fallback(self._version, exc)
            return self._fts(query, k, kind)
        result = []
        for n, s in ranked:
            hit = dict(self._cache[n], score=round(s, 6))
            if 'refs' in hit:
                hit['refs'] = list(hit['refs'])
            result.append(hit)
        return result

    def _fts(self, query, k=10, kind=None):
        words = dict.fromkeys(terms(query)[:40])
        if not words:
            return []
        expr = ' OR '.join('"'+w+'"' for w in words)
        now = int(time.time())
        with self._tx():
            pairs = self.db.execute("""SELECT rowid,-rank FROM ft WHERE ft MATCH ? AND
                rank MATCH 'bm25(1.0, 2.5)' AND EXISTS(SELECT 1 FROM docs
                WHERE n=ft.rowid AND live=1 AND (expires IS NULL OR expires>?)
                AND (? IS NULL OR kind=?)) ORDER BY rank LIMIT ?""",
                                    (expr, now, kind, kind, k)).fetchall()
            if not pairs:
                return []
            ids = [n for n, _ in pairs]
            ph = ','.join('?' for _ in ids)
            hits = {r[0]: r for r in self.db.execute(f"SELECT {COLS} FROM docs WHERE n IN ({ph}) AND live=1 "
                    "AND (expires IS NULL OR expires>?)", (*ids, now))}
            return [public(hits[n], s) for n, s in pairs if n in hits]

    def stats(self):
        row = self.db.execute("""SELECT seq,head,EXISTS(SELECT 1 FROM model),
              (SELECT count(*) FROM docs WHERE live=1 AND (expires IS NULL OR expires>?)),
              (SELECT count(*) FROM docs) FROM meta""", (int(time.time()),)).fetchone()
        return dict(zip(('revision', 'head', 'trained', 'active', 'recorded'), row))

    def verify(self):
        """Read and hash every reachable object. Never trust an incomplete chain."""
        with self._tx(True):
            (block, seq), _ = self._catch_up()
            count = seq
            while seq:
                b = self._read_block(block, seq)
                found = self.db.execute(
                    'SELECT bid,digest,block FROM batches WHERE seq=?', (seq,)).fetchone()
                if found != (b['bid'], b['digest'], block):
                    raise ValueError("batch ledger mismatch")
                block, seq = b["parent"], seq-1
            if block or self.db.execute('PRAGMA integrity_check').fetchone() != ('ok',):
                raise ValueError("broken chain or SQLite integrity failure")
            self.db.execute("INSERT INTO ft(ft) VALUES('integrity-check')")
            return {"blocks": count, "ok": True}


def dispatch(mem, request):
    op = request['op']
    args = {k: v for k, v in request.items() if k != 'op'}
    if op == "get" and "id" in args:
        if "uid" in args:
            raise ValueError("provide only one id")
        args["uid"] = args.pop("id")
    commands = {'write': mem.write, 'get': mem.get, 'search': mem.search, 'recent': mem.recent,
                'sync': mem.sync, 'stats': mem.stats, 'verify': mem.verify, 'warm': mem.warm,
                'checkpoint': mem.checkpoint, 'train': lambda code_model=None: mem.train(code_model=code_model)}
    if op not in commands:
        raise ValueError('unknown operation')
    return commands[op](**args)


def output(x):
    print(json.dumps(x, ensure_ascii=False, separators=(',', ':')), flush=True)


def use_search_runtime(command):
    # Keep exact lookups and writes lightweight. A manually installed MCP
    # server keeps its own interpreter until setup has installed the SDK.
    if command not in ('serve', 'train', 'search', 'mcp'):
        return
    for key in ('OPENBLAS_NUM_THREADS', 'OMP_NUM_THREADS', 'MKL_NUM_THREADS'):
        os.environ.setdefault(key, '1')
    runtime = installed_runtime(require_mcp=command == 'mcp')
    if not runtime or Path(sys.prefix) == runtime or runtime.is_symlink():
        return
    python = runtime / 'bin/python'
    if python.is_file() and (runtime / 'pyvenv.cfg').is_file() and Path(sys.executable) != python:
        try:
            os.execv(python, [str(python), '-I', '-B', *sys.argv])
        except OSError:
            pass  # The host interpreter can still serve SQLite queries.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--scope', required=True, help='stable user/project namespace')
    parser.add_argument('--root', help='private local directory (MEMORY_HOME)')
    sub = parser.add_subparsers(required=True, dest='command')
    for cmd in ('stats', 'verify', 'sync', 'serve', 'checkpoint'):
        sub.add_parser(cmd)
    p = sub.add_parser('train')
    p.add_argument('--code-model', metavar='DIR', help='local Potion Code v2 files for code-heavy stores')
    p = sub.add_parser('mcp', help='serve the project over Model Context Protocol stdio')
    p.add_argument('--read-only', action='store_true', help='expose retrieval and sync tools only')
    for cmd in ('search', 'recent'):
        p = sub.add_parser(cmd)
        p.add_argument('-k', type=int, default=8)
        p.add_argument('--kind', choices=sorted(KINDS))
        if cmd == 'search':
            p.add_argument('query')
        else:
            p.add_argument('--before', type=int)
    p = sub.add_parser('get')
    group = p.add_mutually_exclusive_group(required=True)
    group.add_argument('--key')
    group.add_argument('--id')
    p = sub.add_parser('write', help="read a JSON object, array or JSON Lines on stdin")
    p.add_argument('--batch', required=True)
    p = sub.add_parser('forget', help="logical retirement only, with dependent records")
    p.add_argument('id')
    p.add_argument('--batch', required=True)
    a = parser.parse_args()
    use_search_runtime(a.command)
    if a.command == 'mcp':
        short(a.scope)
        try:
            from mcp_server import serve
        except ModuleNotFoundError as exc:
            if exc.name != 'mcp':
                raise
            raise RuntimeError(f"MCP requires the Python SDK. Install {MCP_REQUIREMENT!r}.") from None
        serve(lambda: Memory(a.scope, a.root), read_only=a.read_only)
        return
    with Memory(a.scope, a.root) as m:
        cmd = a.command
        if cmd == 'serve':
            for line in sys.stdin:
                try:
                    output({"result": dispatch(m, json.loads(line))})
                except Exception as exc:
                    output({"error": str(exc), "type": type(exc).__name__})
            return
        if cmd == 'write':
            raw = sys.stdin.read(MAX_RAW+1)
            if len(raw) > MAX_RAW:
                raise ValueError("batch too large")
            try:
                rows = json.loads(raw)
            except json.JSONDecodeError:
                rows = [json.loads(s) for s in raw.splitlines() if s.strip()]
            result = m.write(rows if isinstance(rows, list) else [rows], a.batch)
        elif cmd == 'forget':
            result = m.write([{'forget': a.id}], a.batch)
        elif cmd == 'train':
            result = m.train(code_model=a.code_model)
        elif cmd == 'search':
            result = m.search(a.query, a.k, a.kind)
        elif cmd == 'get':
            result = m.get(key=a.key, uid=a.id)
        elif cmd == 'recent':
            result = m.recent(a.k, a.kind, a.before)
        else:
            result = dispatch(m, {"op": cmd})
        output(result)


if __name__ == '__main__':
    try:
        main()
    except Exception as exc:
        print(json.dumps({'error': str(exc), 'type': type(exc).__name__}), file=sys.stderr)
        sys.exit(1)
