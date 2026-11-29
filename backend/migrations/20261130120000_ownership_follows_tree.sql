-- A node belongs to the owner of its tree (the owner of its root ancestor),
-- whoever created it. Before, nodes created or moved by a sharee inside
-- someone else's folder stayed theirs, so revoking the share left them owner
-- access to those nodes and to everything later added below them.
ALTER TABLE nodes ADD COLUMN created_by UUID REFERENCES users(id);
UPDATE nodes SET created_by = owner_id;
ALTER TABLE nodes ALTER COLUMN created_by SET NOT NULL;

WITH RECURSIVE tree AS (
    SELECT id, owner_id AS tree_owner FROM nodes WHERE parent_id IS NULL
    UNION ALL
    SELECT c.id, t.tree_owner FROM nodes c JOIN tree t ON c.parent_id = t.id
)
UPDATE nodes n SET owner_id = t.tree_owner
FROM tree t
WHERE n.id = t.id AND n.owner_id <> t.tree_owner;
