PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA foreign_keys=ON;
PRAGMA trusted_schema=OFF;
PRAGMA temp_store=MEMORY;
PRAGMA cache_size=-65536;
PRAGMA mmap_size=268435456;
CREATE TABLE IF NOT EXISTS revisions(project TEXT PRIMARY KEY,seq INTEGER NOT NULL,head TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS graphs(project TEXT PRIMARY KEY,digest TEXT NOT NULL,revision TEXT);
CREATE TABLE IF NOT EXISTS batches(project TEXT,bid TEXT,digest TEXT,seq INTEGER,block TEXT,PRIMARY KEY(project,bid)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS seen(project TEXT,uid TEXT,PRIMARY KEY(project,uid)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS docs(
    id INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT NOT NULL, mem INTEGER NOT NULL,
    uid TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL, lo INTEGER, hi INTEGER,
    body TEXT NOT NULL, hints TEXT NOT NULL, meta TEXT, expires INTEGER, vec BLOB,
    UNIQUE(project,mem,uid)
);
CREATE UNIQUE INDEX IF NOT EXISTS active_key ON docs(project,name) WHERE mem=1 AND name<>'';
CREATE INDEX IF NOT EXISTS symbols ON docs(name COLLATE NOCASE,project,mem);
CREATE INDEX IF NOT EXISTS by_project ON docs(project,mem,id);
CREATE INDEX IF NOT EXISTS recent ON docs(mem,id);
CREATE INDEX IF NOT EXISTS episodes ON docs(id) WHERE kind='episode' AND mem=1;
CREATE INDEX IF NOT EXISTS snippets ON docs(id) WHERE mem=1 AND kind='code' AND name='' AND expires IS NULL;
CREATE INDEX IF NOT EXISTS embedded ON docs(id) WHERE vec IS NOT NULL;
CREATE INDEX IF NOT EXISTS expiry ON docs(expires) WHERE expires IS NOT NULL;
CREATE VIRTUAL TABLE IF NOT EXISTS ft USING fts5(
    name,hints,path,body,content='docs',content_rowid='id',tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS doc_added AFTER INSERT ON docs BEGIN
    INSERT INTO ft(rowid,name,hints,path,body) VALUES(new.id,new.name,new.hints,new.path,new.body);
END;
CREATE TRIGGER IF NOT EXISTS doc_removed AFTER DELETE ON docs BEGIN
    INSERT INTO ft(ft,rowid,name,hints,path,body) VALUES('delete',old.id,old.name,old.hints,old.path,old.body);
END;
-- Vectors of conversation turns, filled in when a conversation model is present.
CREATE TABLE IF NOT EXISTS turns(doc INTEGER PRIMARY KEY REFERENCES docs ON DELETE CASCADE,vec BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS edges(
    src INTEGER REFERENCES docs ON DELETE CASCADE,dst INTEGER REFERENCES docs ON DELETE CASCADE,
    relation TEXT,PRIMARY KEY(src,dst,relation)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS incoming ON edges(dst,src,relation);
-- Unresolved names survive project replacement. Resolve them against the current graph on demand.
CREATE TABLE IF NOT EXISTS mentions(
    src INTEGER REFERENCES docs ON DELETE CASCADE, name TEXT,
    PRIMARY KEY(src,name)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS mention_of ON mentions(name,src);
CREATE TABLE IF NOT EXISTS sources(project TEXT,path TEXT,body TEXT,PRIMARY KEY(project,path));
CREATE TABLE IF NOT EXISTS filemap(id INTEGER PRIMARY KEY, project TEXT, path TEXT, UNIQUE(project,path));
CREATE VIRTUAL TABLE IF NOT EXISTS map_fts USING fts5(
    path,names,words,content='',contentless_delete=1,tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS unmap AFTER DELETE ON filemap BEGIN
    DELETE FROM map_fts WHERE rowid=old.id;
END;
CREATE INDEX IF NOT EXISTS by_path ON docs(project,path) WHERE mem=0;
CREATE INDEX IF NOT EXISTS outlines ON docs(project,path) WHERE mem=0 AND kind='outline';

-- Native code. Definitions and occurrences are owned by their respective documents.
CREATE TABLE IF NOT EXISTS units(project TEXT,path TEXT,fingerprint TEXT,
    PRIMARY KEY(project,path)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS bindings(
    project TEXT, key TEXT, doc INTEGER REFERENCES docs ON DELETE CASCADE,
    PRIMARY KEY(key,project,doc)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS def_by_doc ON bindings(doc);
CREATE TABLE IF NOT EXISTS sites(
    project TEXT,key TEXT,src INTEGER REFERENCES docs ON DELETE CASCADE,
    kind TEXT,line INTEGER,col INTEGER,
    PRIMARY KEY(src,key,kind,line,col)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_symbol ON sites(key,project,src);
CREATE TABLE IF NOT EXISTS resolved(
    project TEXT,key TEXT,dst INTEGER REFERENCES docs ON DELETE CASCADE,
    PRIMARY KEY(key,project)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS resolution_target ON resolved(dst);
CREATE VIEW IF NOT EXISTS xref AS
    SELECT s.src,r.dst,s.kind AS relation,
        CASE substr(s.key,1,2) WHEN 's:' THEN 'scip' ELSE 'inferred' END AS origin,
        s.line,s.col
    FROM sites s JOIN resolved r USING(key,project);
CREATE TABLE IF NOT EXISTS project_names(token TEXT, id TEXT, PRIMARY KEY(token,id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS topic(doc INTEGER REFERENCES docs ON DELETE CASCADE, term TEXT,PRIMARY KEY(doc,term)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS topic_lookup ON topic(term,doc);
CREATE TABLE IF NOT EXISTS module_refs(project TEXT,path TEXT,token TEXT,PRIMARY KEY(project,path,token)) WITHOUT ROWID;
