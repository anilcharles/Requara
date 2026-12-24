-- +goose Up
-- API key scopes are independent from now on (#394): collections:read no
-- longer reads environments or History, and collections:write no longer
-- changes environments. So that no existing key loses access, keys that had
-- collections:read get environments:read and history:read, and keys that had
-- collections:write get environments:write. Scopes a key already has are not
-- added twice. Revoked and expired keys are updated too; they stay unusable.
UPDATE api_keys
SET scopes = scopes || ARRAY(
    SELECT s FROM unnest(ARRAY['environments:read', 'history:read']::text[]) AS s
    WHERE NOT s = ANY(scopes))
WHERE 'collections:read' = ANY(scopes);

UPDATE api_keys
SET scopes = scopes || ARRAY['environments:write']::text[]
WHERE 'collections:write' = ANY(scopes) AND NOT 'environments:write' = ANY(scopes);

-- +goose Down
-- The extra scopes can't be told apart from ones the owner chose, so they are
-- kept; the older server ignores them for keys that also have collections:*.
SELECT 1;
