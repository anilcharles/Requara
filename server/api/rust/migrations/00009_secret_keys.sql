-- +goose Up
-- Keys for the secret providers other than OpenBao and Vault (REQUARA_SECRETS_PROVIDER). Both
-- tables stay empty with OpenBao or Vault.

-- Data keys that encrypt the secrets, each wrapped by the cloud key service; the key itself is
-- never stored.
CREATE TABLE secret_data_keys (
  id         bigserial PRIMARY KEY,
  provider   text        NOT NULL,
  kek        text        NOT NULL,
  wrapped    bytea       NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);

-- Values the server itself was given (Ask Requara provider keys), encrypted.
CREATE TABLE secret_values (
  path       text        PRIMARY KEY,
  sealed     text        NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- +goose Down
DROP TABLE secret_values;
DROP TABLE secret_data_keys;
