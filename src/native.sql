-- Publisher-owned units. A removed unit retires all of its declarations and uses.
-- A separate file is used for each schema version and source policy.
PRAGMA foreign_keys=ON;
PRAGMA secure_delete=ON;
PRAGMA journal_mode=DELETE;
PRAGMA synchronous=FULL;
PRAGMA cache_size=-32768;
CREATE TABLE IF NOT EXISTS files(path TEXT PRIMARY KEY,content_hash TEXT,unit TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS nodes(
    id TEXT PRIMARY KEY,kind TEXT,name TEXT,qualified_name TEXT,
    file_path TEXT REFERENCES files ON DELETE CASCADE,
    start_line INTEGER,end_line INTEGER,signature TEXT,docstring TEXT
);
CREATE INDEX IF NOT EXISTS node_file ON nodes(file_path,start_line,id);
CREATE TABLE IF NOT EXISTS edges(
    source TEXT REFERENCES nodes ON DELETE CASCADE,
    target TEXT REFERENCES nodes ON DELETE CASCADE,kind TEXT,provenance TEXT
);
CREATE INDEX IF NOT EXISTS forward ON edges(source);
CREATE INDEX IF NOT EXISTS backward ON edges(target);
CREATE TABLE IF NOT EXISTS definitions(
    node TEXT REFERENCES nodes ON DELETE CASCADE,
    binding TEXT, PRIMARY KEY(node,binding)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS occurrences(
    source TEXT REFERENCES nodes ON DELETE CASCADE,
    binding TEXT, kind TEXT, line INTEGER, col INTEGER,
    PRIMARY KEY(source,binding,kind,line,col)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS imports(path TEXT REFERENCES files ON DELETE CASCADE,token TEXT,PRIMARY KEY(path,token)) WITHOUT ROWID;
