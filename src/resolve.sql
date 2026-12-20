-- Each affected name is rebound against the final set of definitions. This includes
-- callers in files and downstream projects that weren't themselves edited.
DELETE FROM resolved WHERE (key,project) IN (SELECT key,project FROM affected);
WITH uses AS (
    SELECT a.key,a.project FROM affected a WHERE EXISTS (SELECT 1 FROM sites s WHERE s.key=a.key AND s.project=a.project)
), candidates AS (
    SELECT u.key,u.project,b.doc,0 AS tier FROM uses u
      JOIN bindings b ON b.key=u.key AND b.project=u.project
    UNION ALL
    SELECT u.key,u.project,b.doc,1 FROM uses u JOIN deps d ON d.project=u.project
      JOIN bindings b ON b.key=u.key AND b.project=d.dependency WHERE substr(u.key,1,2)<>'l:'
), preferred AS (
    SELECT *,min(tier) OVER (PARTITION BY key,project) AS best FROM candidates
)
INSERT INTO resolved(key,project,dst)
SELECT key,project,min(doc) FROM preferred WHERE tier=best
GROUP BY key,project HAVING count(DISTINCT doc)=1;
DROP TRIGGER new_def;
DROP TRIGGER old_def;
DROP TRIGGER new_use;
DROP TRIGGER old_use;
DROP TABLE affected;
DROP TABLE deps;
