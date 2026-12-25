-- +goose Up
-- Version history of saved requests, and the deleted requests and collections
-- that can be brought back. Nothing here holds a secret value: auth fields,
-- credentials in headers, parameters, bodies and scripts, and the workspace's
-- stored secrets are masked before a row is written.
CREATE TABLE request_versions (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    seq             bigserial,
    workspace_id    uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    request_id      uuid NOT NULL,                 -- the request may be deleted
    doc             jsonb NOT NULL,
    files           text[] NOT NULL DEFAULT '{}',  -- version_files it refers to
    action          text NOT NULL DEFAULT 'saved' CHECK (action IN ('original','saved','restored')),
    secrets_changed boolean NOT NULL DEFAULT false,
    author_id       text REFERENCES users(id) ON DELETE SET NULL,
    author_name     text NOT NULL DEFAULT '',
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX request_versions_request ON request_versions(request_id, seq DESC);
CREATE INDEX request_versions_age ON request_versions(created_at);

CREATE TABLE deleted_items (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('request','collection')),
    item_id      uuid NOT NULL,
    name         text NOT NULL DEFAULT '',
    place        text NOT NULL DEFAULT '',     -- the collection or API a request was in
    request_ids  uuid[] NOT NULL DEFAULT '{}', -- whose versions are kept with it
    doc          jsonb NOT NULL,
    files        text[] NOT NULL DEFAULT '{}',
    deleted_by   text REFERENCES users(id) ON DELETE SET NULL,
    deleted_name text NOT NULL DEFAULT '',
    deleted_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX deleted_items_ws ON deleted_items(workspace_id, deleted_at DESC);

-- Files of requests (base64), stored once however many versions hold them.
CREATE TABLE version_files (
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    hash         text NOT NULL,
    data         text NOT NULL,
    PRIMARY KEY (workspace_id, hash)
);

-- +goose Down
DROP TABLE request_versions, deleted_items, version_files;
