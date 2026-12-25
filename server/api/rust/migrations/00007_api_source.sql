-- +goose Up
-- Updating an API from its OpenAPI file (#1137): where the file is, and the
-- document as it was last taken from it, which tells what was edited in
-- Requara. Each published version keeps that document too, so that discarding
-- a draft goes back to it.
ALTER TABLE apis ADD COLUMN source_url text NOT NULL DEFAULT '';
ALTER TABLE apis ADD COLUMN source_spec jsonb;
ALTER TABLE api_versions ADD COLUMN source_spec jsonb;

-- +goose Down
ALTER TABLE api_versions DROP COLUMN source_spec;
ALTER TABLE apis DROP COLUMN source_spec;
ALTER TABLE apis DROP COLUMN source_url;
