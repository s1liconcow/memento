-- Rebind a changed name only in the owning project and direct consumers.
-- The importer adds the names it inserts. These triggers see cascading deletes.
CREATE TEMP TABLE affected(key TEXT,project TEXT,PRIMARY KEY(key,project)) WITHOUT ROWID;
CREATE TEMP TRIGGER old_def BEFORE DELETE ON main.bindings BEGIN
    INSERT OR IGNORE INTO affected VALUES(old.key,old.project);
    INSERT OR IGNORE INTO affected SELECT old.key,project FROM sites WHERE key=old.key;
END;
CREATE TEMP TRIGGER old_use BEFORE DELETE ON main.sites BEGIN
    INSERT OR IGNORE INTO affected VALUES(old.key,old.project);
END;
