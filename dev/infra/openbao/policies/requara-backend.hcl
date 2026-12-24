# The Requara backend (AppRole). Reads its own platform secrets and uses
# Transit to encrypt/decrypt customer environment secrets.
path "secret/data/requara/dev/*" {
  capabilities = ["read"]
}
# The provider keys of Ask Requara, which admins set in the admin console.
path "secret/data/requara/dev/ask/*" {
  capabilities = ["create", "read", "update", "delete"]
}
path "secret/metadata/requara/dev/ask/*" {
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
