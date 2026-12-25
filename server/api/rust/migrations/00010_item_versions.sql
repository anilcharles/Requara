-- +goose Up
-- Version history of environments and collection settings, and deleted environments among the
-- things that can be brought back. Nothing here holds a secret value.
CREATE TABLE item_versions (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    seq             bigserial,
    workspace_id    uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind            text NOT NULL CHECK (kind IN ('environment','collection')),
    item_id         uuid NOT NULL,                 -- the environment, collection or API
    doc             jsonb NOT NULL,
    action          text NOT NULL DEFAULT 'saved' CHECK (action IN ('original','saved','restored','script')),
    secrets_changed boolean NOT NULL DEFAULT false,
    author_id       text REFERENCES users(id) ON DELETE SET NULL,
    author_name     text NOT NULL DEFAULT '',
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX item_versions_item ON item_versions(item_id, seq DESC);
CREATE INDEX item_versions_age ON item_versions(created_at);

ALTER TABLE deleted_items DROP CONSTRAINT deleted_items_kind_check;
ALTER TABLE deleted_items ADD CONSTRAINT deleted_items_kind_check CHECK (kind IN ('request','collection','environment'));

-- +goose Down
DELETE FROM deleted_items WHERE kind = 'environment';
ALTER TABLE deleted_items DROP CONSTRAINT deleted_items_kind_check;
ALTER TABLE deleted_items ADD CONSTRAINT deleted_items_kind_check CHECK (kind IN ('request','collection'));
DROP TABLE item_versions;
