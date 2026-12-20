-- Rebind a changed name only in the owning project and direct consumers.
CREATE TEMP TABLE affected(key TEXT,project TEXT,PRIMARY KEY(key,project)) WITHOUT ROWID;
CREATE TEMP TABLE deps(project TEXT,dependency TEXT,PRIMARY KEY(project,dependency)) WITHOUT ROWID;
CREATE INDEX temp.dependents ON deps(dependency,project);
CREATE TEMP TRIGGER new_def AFTER INSERT ON main.bindings BEGIN
    INSERT OR IGNORE INTO affected VALUES(new.key,new.project);
    INSERT OR IGNORE INTO affected SELECT new.key,project FROM deps WHERE dependency=new.project;
END;
CREATE TEMP TRIGGER old_def BEFORE DELETE ON main.bindings BEGIN
    INSERT OR IGNORE INTO affected VALUES(old.key,old.project);
    INSERT OR IGNORE INTO affected SELECT old.key,project FROM deps WHERE dependency=old.project;
END;
CREATE TEMP TRIGGER new_use AFTER INSERT ON main.sites BEGIN
    INSERT OR IGNORE INTO affected VALUES(new.key,new.project);
END;
CREATE TEMP TRIGGER old_use BEFORE DELETE ON main.sites BEGIN
    INSERT OR IGNORE INTO affected VALUES(old.key,old.project);
END;
