# The Requara API (AppRole). Reads its own settings and uses Transit to
# encrypt/decrypt the secrets people keep in environments.
path "secret/data/requara/prod/*" {
  capabilities = ["read"]
}
# The provider keys of Ask Requara, which admins set in the admin console.
path "secret/data/requara/prod/ask/*" {
  capabilities = ["create", "read", "update", "delete"]
}
path "secret/metadata/requara/prod/ask/*" {
  capabilities = ["create", "read", "update", "delete"]
}
path "transit/keys/ws-*" {
  capabilities = ["create", "read", "update"]
}
path "transit/keys/sessions" {
  capabilities = ["create", "read", "update"]
}
path "transit/encrypt/*" {
  capabilities = ["update"]
}
path "transit/decrypt/*" {
  capabilities = ["update"]
}
