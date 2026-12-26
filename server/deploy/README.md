# Self-hosting Requara

Runs the whole server on one machine with Docker Compose: the web UI, the API,
Postgres, OpenBao (secrets, unless you [choose another store](#choosing-where-secrets-are-kept)) and SeaweedFS (S3 storage; or use your own, see [Response storage](#response-storage)). People sign in with the
providers you enable: Google, Microsoft, GitHub, GitLab, your company's own
SSO (any OpenID Connect or SAML 2.0 provider) or one-time email links, several
at once if you like. For Kubernetes, use the Helm chart in [helm/requara](helm/requara/values.yaml)
(published as `oci://ghcr.io/anilcharles/charts/requara`), or adapt [kubernetes/requara.yaml](kubernetes/requara.yaml).

The desktop app works without a server. People connect it to this server when
they want to collaborate, and pick one of the sign-in options you enabled.

## 1. Choose sign-in providers

Every provider uses the same callback URL: **`<REQUARA_URL>/auth/callback`**.
Register Requara as a web application at each provider with that URL, then put
the client ID and secret in `.env` and list the provider in `REQUARA_AUTH_PROVIDERS`.

| Provider | Where to register | `.env` |
|---|---|---|
| Google | Google Cloud console → APIs & Services → Credentials → OAuth client ID (Web application) | `REQUARA_AUTH_GOOGLE_CLIENT_ID`, `_CLIENT_SECRET` |
| Microsoft Entra ID | Entra admin center → App registrations → New (Web platform) | `REQUARA_AUTH_MICROSOFT_CLIENT_ID`, `_CLIENT_SECRET`, `_TENANT` (your tenant ID; default `organizations` = any work account) |
| GitHub | Settings → Developer settings → OAuth Apps (or your org's settings) | `REQUARA_AUTH_GITHUB_CLIENT_ID`, `_CLIENT_SECRET`, optional `_ALLOWED_ORGS`, `_URL` for GitHub Enterprise Server |
| GitLab | User or group settings → Applications (scopes `openid profile email`) | `REQUARA_AUTH_GITLAB_CLIENT_ID`, `_CLIENT_SECRET`, `_URL` for self-managed |
| Okta, Auth0, Keycloak, Authentik, Zitadel, Dex, … | Create an OIDC web app | Pick an id (e.g. `okta`): `REQUARA_AUTH_OKTA_ISSUER`, `_CLIENT_ID`, `_CLIENT_SECRET`, `_NAME` |
| SAML 2.0 (Okta, Entra ID, Google Workspace, ADFS, OneLogin, JumpCloud, Keycloak, …) | Create a SAML app with ACS URL `<REQUARA_URL>/auth/saml/<id>/acs` and entity ID `<REQUARA_URL>/auth/saml/<id>/metadata` | Pick an id (e.g. `corp`): `REQUARA_AUTH_CORP_TYPE=saml`, `_METADATA_URL` (or `_METADATA_FILE`, or `_SSO_URL` + `_IDP_CERT_FILE`), `_NAME` |
| Email links | Nothing to register; needs `SMTP_ADDR` | Add `email` to `REQUARA_AUTH_PROVIDERS` |

**Provider ids.** An id in `REQUARA_AUTH_PROVIDERS` is made of lower-case letters, digits, `-`
and `_`, starts with a letter or digit, and is at most 40 characters long (`okta`, `corp`,
`company-sso`). Upper-case letters are lower-cased. The id is part of the setting names
(`company-sso` reads `REQUARA_AUTH_COMPANY_SSO_*`) and of the SAML addresses, so the server
refuses to start with any other id, or with two ids that read the same settings (`my-idp` and
`my_idp`).

Provider settings, all optional except the client ID (and ISSUER for generic OIDC):
`_NAME` (button text; by default the provider's own name, recognized from its address: Keycloak, Okta, Microsoft Entra ID, Auth0, authentik, ZITADEL, OneLogin, JumpCloud, Ping, Cognito, AD FS, Dex, …), `_SCOPES`, `_ROLES_CLAIM` and `_GROUPS_CLAIM` (claim paths such as
`realm_access.roles`), `_ACCOUNT_URL`, `_DISCOVERY_URL`, `_TYPE` (`oidc`, `github`, `saml` or
`email`), `_TRUST_EMAIL` (`true` treats the provider's email as verified even without an
`email_verified` claim).

**SAML details.** Requara reads the email from the `email`, `mail` or Microsoft `emailaddress`
attribute (or an email-format NameID), the name from `displayName`, and groups from `groups`,
`memberOf` or Microsoft's `groups` claim; change them with `_EMAIL_ATTR`, `_NAME_ATTR` and
`_GROUPS_ATTR`. Sign-ins must start in Requara (IdP-initiated sign-ins are refused), and each
response is accepted once. To sign requests or receive encrypted assertions, give Requara a
certificate and key with `_SP_CERT_FILE` and `_SP_KEY_FILE` (put files in `./saml`, mounted at
`/etc/requara/saml`). The admin console's Overview shows the exact ACS URL and entity ID.

**Email links.** People enter their address and get a link that works once for 15 minutes.
The link opens a page with a Continue button, so mail scanners that open links can't use it
up. Links are only sent to addresses that may join, and the page answers the same way either
way.

If a setting is missing, the API container stops at start and its log names it.

### Who may join

Google, GitHub (without `ALLOWED_ORGS`), GitLab.com and Microsoft `organizations` let
anyone with an account sign in. Limit who joins:

- `REQUARA_ALLOWED_DOMAINS=your-company.com` — email domains that may join. Unset, it is `*`:
  anyone the provider lets sign in may join, so set it unless the provider itself limits who
  gets in,
- `REQUARA_AUTH_GITHUB_ALLOWED_ORGS=acme` — only members of your GitHub organization,
- invites — anyone an owner or admin invites can join, whatever their domain,
- SCIM — people your directory provisions can join (see below).

`REQUARA_ADMIN_GROUPS` makes people workspace owners and `REQUARA_PUBLISHER_GROUPS` lets them
publish API versions. They match role or group names from the provider (or the last part of
a group path such as `/engineering/requara-admin`; GitHub groups are `org` and `org/team`).

The same person signing in with two different providers gets two separate accounts.

**Which workspaces new people join.** Someone who may join gets an account, plus the
workspaces they were invited to with the invite's role. A workspace an admin marks **Everyone
joins** (admin console → Workspaces; off for every new workspace) also takes in everyone who
signs in, on their first sign-in and on later ones:

- as **viewer**: they can see and send its requests but not change them; an owner can give them
  another role,
- as **owner** when their roles or groups match `REQUARA_ADMIN_GROUPS`.

Turn it off on the same page; people who already joined stay members until an owner removes
them (while it is on, someone removed joins again at their next sign-in). Nobody joins a
workspace this way unless an admin turned it on.

### Instance admins

Admins run the admin console at `<REQUARA_URL>/admin`: users (deactivate, reactivate, sign out
everywhere, delete), invites, workspaces and their members, the audit log, SCIM provisioning,
admin tokens, the banner and request-history settings. **Admins are named on the server, never
in the browser**, so nobody can make themselves admin:

- `admins.txt` next to `docker-compose.yml`, mounted as a Docker secret
  (`REQUARA_ADMIN_EMAILS_FILE=/run/secrets/requara_admins`); one email per line,
- `REQUARA_ADMIN_EMAILS=ana@acme.com,ops@acme.com` in `.env`,
- on Kubernetes, a Secret mounted as a file or passed as an env var (see
  [kubernetes/requara.yaml](kubernetes/requara.yaml)),
- or the secret store's `admins` secret (OpenBao: `secret/requara/prod/admins`), key `emails`. The secret is optional, but the
  server's OpenBao or Vault policy must allow `read` on `secret/data/requara/prod/admins` even when you
  list admins another way: if the read fails, the server does not start, because an unreadable
  list would take admin rights away. The same goes for `secret/data/requara/prod/auth`, the
  sign-in providers' client secrets (`oidc` instead when `REQUARA_AUTH_PROVIDERS` is not set).
  The policy in this bundle allows both.

The lists add up. Someone is an admin when they sign in with a listed email that their provider
has verified (GitHub's verified primary email, an `email_verified` claim, a SAML IdP, an email
link, or a provider with `_TRUST_EMAIL=true`). Microsoft's multi-tenant `organizations` setting
doesn't verify emails, so use your tenant ID there. Admins always may sign in, can't be
deactivated from the console or by SCIM, and lose admin rights at the next restart after you
remove them. Workspace owners (`REQUARA_ADMIN_GROUPS`) are a different thing: they manage one
workspace.

### SCIM provisioning

Your identity provider can create and deactivate accounts with SCIM 2.0:

- base URL `<REQUARA_URL>/scim/v2`, bearer token: an admin token (admin console → Admin tokens),
- users only (create, update, deactivate, delete; filters on `userName`, `externalId`, email).

An active provisioned person may sign in whatever `REQUARA_ALLOWED_DOMAINS` says. Deactivating
or deleting them in the directory deactivates their Requara account and signs them out. Workspace
membership is managed in Requara (new people join workspaces marked "Everyone joins").

### Audit log

Sign-ins (and failed ones), sign-outs, account, invite, membership, workspace, API key, admin
token, SCIM, settings and publishing events are kept in Postgres for
`REQUARA_AUDIT_RETENTION_DAYS` (default 365, `0` keeps them forever). Admins filter and export
them as CSV in the console, or read them with `GET /api/admin/audit` and an admin token.

### Version history

Team workspaces keep earlier versions of saved requests, environments and collection settings,
and deleted requests, collections and environments, in Postgres. Admins choose how long in the console (Settings, Version history): 90 days by
default, `0` keeps them for good. Versions hold no secret values. Uploaded files are stored once
each, so a request with large files saved often does not multiply them.

### Ask Requara

Ask Requara is a chat about the open workspace: it reads requests, environments and History, and
proposes changes that are made only when the person clicks Apply. It is off until an admin sets up
a provider and turns it on in the console under Settings. Any of these can answer:

- Anthropic or OpenRouter, with a key;
- a model on your own network, such as Ollama (`http://ollama:11434/v1`), or any other address
  that speaks the OpenAI chat API. With one of these, nothing leaves your network.

The admin chooses which models people may use. Everyone uses the organization's provider and key.
The key is kept by the [secrets provider](#choosing-where-secrets-are-kept) (with OpenBao,
`secret/requara/prod/ask/<provider>`) and is never shown again.
Before anything goes to the provider, the server hides every secret value of the workspace, and
values that look like credentials. People can read and change what their role allows, and nothing
more. An applied change is in the audit log with the client `chat`.

The server's OpenBao policy must let it keep those keys. The bundle and the Helm chart do this by
themselves. With your own OpenBao, add this to the policy:

```hcl
path "secret/data/requara/prod/ask/*" {
  capabilities = ["create", "read", "update", "delete"]
}
path "secret/metadata/requara/prod/ask/*" {
  capabilities = ["create", "read", "update", "delete"]
}
```

A reverse proxy in front of Requara must not buffer `/api/ask`, or answers appear all at once.

### Admin API

Everything in the console is an API under `/api/admin` (users, invites, workspaces, members,
audit, settings, history purge), usable with `Authorization: Bearer sa_…`. Admin tokens can't
create or revoke admin tokens.

## Response storage

Response bodies over 64 KB are kept in object storage, so the database stays small.
`REQUARA_STORAGE_PROVIDER` (Helm: `storage.provider`) says which kind, and the settings are read
from your [secret store](#choosing-where-secrets-are-kept), like the rest.

**`s3` (default)**: any S3-compatible service that takes an access key and a secret key, addressed
path-style. The secret `s3` holds `endpoint`, `access_key`, `secret_key` and `bucket`. `endpoint`
is `host:port` (plain HTTP, for storage next to the server) or `https://host` for TLS. The Compose
bundle and the Helm chart write this setting themselves, to the SeaweedFS they start. To use AWS S3
or another service instead, put its settings in the `s3` secret of your own secret store, and with
Helm also set `bundled.enabled=false`. The bundled OpenBao can't point elsewhere: it sets `s3` to
SeaweedFS at every start.

**`azure`**: Azure Blob Storage. The secret `blob` holds:

| Key | Value |
|---|---|
| `url` | the account's blob endpoint, `https://<account>.blob.core.windows.net` |
| `container` | optional, default `requara-bodies`; made at start when it is not there |
| `account_key` | the account's access key; leave it out to sign in with an identity |

Without `account_key`, the server signs in as it does [for Key Vault](#aws-azure-and-google):
workload identity (`AZURE_FEDERATED_TOKEN_FILE`), a client secret (`AZURE_CLIENT_SECRET`), else the
managed identity of the machine or pod (`AZURE_CLIENT_ID` names a user-assigned one). Give it
**Storage Blob Data Contributor** on the container, or on the account if the server should make the
container. A SAS token is not supported.

- **Docker Compose** with its bundled OpenBao: set `REQUARA_STORAGE_PROVIDER=azure`,
  `REQUARA_AZURE_BLOB_URL` and, unless you use an identity, `REQUARA_AZURE_BLOB_KEY` in `.env`.
  SeaweedFS still starts, unused, and `S3_SECRET_KEY` is still needed. In the website's single
  Compose file, the `REQUARA_AZURE_BLOB_` settings are under the `openbao` service and
  `REQUARA_STORAGE_PROVIDER` goes under `requara`.
- **Helm**: set `bundled.enabled=false` and `storage.provider=azure`, with your own Postgres and
  secret store. For an identity, `secrets.azure.clientId` and `tenantId` with the service account
  and pod label shown [below](#aws-azure-and-google) apply to storage too.

**Google Cloud Storage** has no provider of its own: use `s3` with its
[S3 interoperability](https://cloud.google.com/storage/docs/interoperability), with `endpoint`
`https://storage.googleapis.com` and an HMAC key. Create the bucket first, and let the key's service
account read the bucket itself as well as its objects (for example Storage Object User and Storage
Legacy Bucket Reader on the bucket). This follows Google's documentation; it has not been tested
against Cloud Storage.

Changing storage does not move what is already saved. Copy the `history/` objects under the same
names, or older large responses open without their body.

## Choosing where secrets are kept

Requara keeps two kinds of secret: its own settings (database, storage, email, session and backup
keys), and what people save in it (secret environment values and the Ask Requara keys). One
setting, `REQUARA_SECRETS_PROVIDER` (Helm: `secrets.provider`), decides where both live. Every
choice does the same job; take the one your company already runs.

| Provider | Settings are read from | Saved secrets are encrypted by |
|---|---|---|
| `openbao` (default) | OpenBao KV v2 | OpenBao Transit |
| `vault` | HashiCorp Vault KV v2 | Vault Transit |
| `kubernetes` | a mounted Secret | a key in that Secret |
| `aws` | Secrets Manager, or a mounted Secret | a KMS key |
| `azure` | Key Vault secrets, or a mounted Secret | a Key Vault key |
| `google` | Secret Manager, or a mounted Secret | a Cloud KMS key |

Choose at install. Secrets saved with one provider can't be read with another until you
[move them](#moving-to-another-provider).

### The settings

The other providers read the same names OpenBao does: `postgres` (`url`), `s3` (`endpoint`,
`access_key`, `secret_key`, `bucket`), `smtp` (`addr`, `from`), `session` (`hash_key`, 32
characters or more), and when you use them `auth` (`<id>_client_secret`), `oidc`, `admins`
(`emails`) and `backup`. All of `postgres`, `s3`, `smtp` and `session` must exist; with Azure Blob
Storage, `blob` takes the place of `s3`.

`s3` (or `blob`) is the storage for large response bodies, see [Response storage](#response-storage).

- **A mounted Secret** (`REQUARA_SECRETS_DIR`, Helm: `secrets.existingSecret`): one key per value,
  named `<name>.<key>`, such as `postgres.url` and `session.hash_key`. A plain Secret, Sealed
  Secrets and the External Secrets Operator all work.
- **A cloud secret manager** (no `REQUARA_SECRETS_DIR`): one secret per name, holding a JSON
  object such as `{"url": "postgres://…"}`. The secrets are named `requara/prod/<name>` on AWS
  and `requara-prod-<name>` on Azure and Google (`REQUARA_SECRETS_PREFIX` changes the prefix).

### OpenBao or Vault

`vault` works as `openbao` does: set `BAO_ADDR` (Helm: `openbao.addr`), an AppRole in
`BAO_ROLE_ID` and `BAO_SECRET_ID`, the KV v2 engine at `secret/`, the Transit engine, and the
policy in [openbao/](openbao). With Helm, `vault` needs `bundled.enabled=false`. With Docker
Compose, put `REQUARA_BAO_ADDR`, `BAO_ROLE_ID` and `BAO_SECRET_ID` in `.env`; the bundled OpenBao
still starts, unused.

### The variables

Helm sets these from `secrets.*`. Elsewhere, such as with Docker Compose, set them yourself (with
Compose, in `.env`). `kubernetes` is meant for Helm: the Compose file mounts no Secret.

| Variable | For |
|---|---|
| `REQUARA_SECRETS_PROVIDER` | `openbao` (default), `vault`, `kubernetes`, `aws`, `azure` or `google` |
| `REQUARA_SECRETS_DIR` | the folder of a mounted Secret; unset, a cloud reads its secret manager |
| `REQUARA_SECRETS_PREFIX` | the secret manager's name prefix (optional) |
| `REQUARA_ENCRYPTION_KEY_FILE` | `kubernetes`: the key file, default `encryption.keys` in `REQUARA_SECRETS_DIR` |
| `REQUARA_KMS_KEY` | `aws`: a KMS key id, ARN or `alias/…`. `google`: `projects/…/locations/…/keyRings/…/cryptoKeys/…` |
| `AWS_REGION` | `aws`: the region |
| `REQUARA_AZURE_VAULT_URL`, `REQUARA_AZURE_KEY` | `azure`: `https://<name>.vault.azure.net` and the name of an RSA key in it |
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID` | `azure`: which identity (see below) |
| `REQUARA_GCP_PROJECT` | `google`: the project of the settings secrets, when they come from Secret Manager |

### Kubernetes Secrets

```yaml
secrets:
  provider: kubernetes
  existingSecret: requara-settings   # leave empty with the bundled Postgres and S3
```

The Secret also holds `encryption.keys`: one line, `1:<key>`, where the key is
`openssl rand -base64 32`. To replace the key, add a new line above the old one with a new id;
keep the old line, or what it encrypted can't be read. **Back up this key**, apart from the
Postgres backups: without it the saved secrets are lost, and with both anyone can read them. With
the bundled services the chart makes the Secret `<release>-settings`.

Whoever can read Secrets in this namespace can read the key. Kubernetes keeps Secrets unencrypted
in etcd unless your cluster turns on
[encryption at rest](https://kubernetes.io/docs/tasks/administer-cluster/encrypt-data/).

### AWS, Azure and Google

Set `bundled.enabled=false` and run your own Postgres and [object storage](#response-storage). The server makes a data key,
has your cloud key wrap it, and stores only the wrapped key in Postgres. Rotating the cloud key
is fine; don't delete or replace the key it was wrapped with. Give the server's
identity these permissions:

| | On the key | On the secrets (only when settings come from them) |
|---|---|---|
| AWS | `kms:Encrypt`, `kms:Decrypt` | `secretsmanager:GetSecretValue` |
| Azure (RBAC) | Key Vault Crypto Service Encryption User | Key Vault Secrets User |
| Google | Cloud KMS CryptoKey Encrypter/Decrypter | Secret Manager Secret Accessor |

Give them on this one key and on Requara's own secrets, not on the whole account or project. On
AWS, that is the key's ARN and `arn:aws:secretsmanager:<region>:<account>:secret:requara/prod/*`
(secrets encrypted with a KMS key of your own also need `kms:Decrypt` on that key). On Azure, a
key vault for Requara alone is the simplest. On Google, grant the role on each secret. The server
reads `auth`, `oidc` and `admins` at every start, and a cloud can answer "denied" for a secret that
isn't there: create the ones you don't use with the value `{}`.

```yaml
# AWS: IRSA or EKS Pod Identity
secrets: { provider: aws, aws: { kmsKey: alias/requara, region: eu-west-1 } }
serviceAccount:
  create: true
  annotations: { eks.amazonaws.com/role-arn: "arn:aws:iam::123456789012:role/requara" }
```

```yaml
# Azure: workload identity. A user-assigned managed identity on a VM works
# with clientId alone.
secrets:
  provider: azure
  azure:
    vaultUrl: https://mycompany.vault.azure.net
    key: requara            # an RSA key
    clientId: <client id>
    tenantId: <tenant id>
serviceAccount:
  create: true
  annotations: { azure.workload.identity/client-id: "<client id>" }
podLabels: { azure.workload.identity/use: "true" }
```

```yaml
# Google: GKE Workload Identity
secrets:
  provider: google
  google:
    kmsKey: projects/p/locations/europe-west1/keyRings/r/cryptoKeys/requara
    project: p              # where the settings secrets are
serviceAccount:
  create: true
  annotations: { iam.gke.io/gcp-service-account: "requara@p.iam.gserviceaccount.com" }
```

Outside Kubernetes the usual credentials are picked up: the AWS SDK's chain;
`AZURE_CLIENT_ID` with a managed identity, `AZURE_CLIENT_SECRET` or
`AZURE_FEDERATED_TOKEN_FILE`; `GOOGLE_APPLICATION_CREDENTIALS` or the metadata server.

### Moving to another provider

Back up Postgres first. Configure the new provider, add `REQUARA_SECRETS_FROM` naming the old
one with whatever that one needs to be reached, then run once, inside the server's container:

```sh
/requara migrate-secrets
```

It re-encrypts the saved environment secrets and moves the Ask Requara keys. It can run while the
server does, and can be run again. It does not copy the settings: create those in the new place
yourself. The old provider must still be running and reachable. An Ask Requara key is deleted from
the old provider once the new one holds it. Postgres backups from before the move still need the old
provider and its key, so keep both as long as you keep those backups.

- From OpenBao or Vault: it signs in with `REQUARA_FROM_BAO_ADDR`, `REQUARA_FROM_BAO_ROLE_ID`
  and `REQUARA_FROM_BAO_SECRET_ID`, or the `BAO_` settings.
- Between AWS and Google Cloud, which both use `REQUARA_KMS_KEY`: `REQUARA_FROM_KMS_KEY` names the
  old key.
- From the OpenBao the Helm chart runs, to `kubernetes`: upgrade with `secrets.provider=kubernetes`
  and `secrets.migrateFrom=openbao` (the bundled OpenBao stays up), run
  `kubectl exec deploy/<release> -- /requara migrate-secrets`, then upgrade again without
  `migrateFrom`.

## 2. Start

```sh
tar xzf requara-selfhost-<version>.tar.gz && cd requara
cp .env.example .env
# edit .env: URL, organization, providers, who may join, and every "change-me" secret
docker compose up -d
```

Open `REQUARA_URL` (default http://localhost:8080) and sign in.

The website's [Docker Compose docs](https://anilcharles.github.io/Requara/docs/docker-compose/) have the same setup as
one `docker-compose.yml` to copy. There, the settings this guide puts in `.env` go under the `requara`
service's `environment`, and admins are listed in `REQUARA_ADMIN_EMAILS`. The website's copy (those docs and the Self-host page) lives in
`site/src/content/quickstart/`; change it together with this bundle (`npm test` in `site/` checks it).

## Production

- Put `REQUARA_URL` behind HTTPS (Caddy, Traefik or your load balancer) and use the `https://`
  URL in `.env` and at your providers. Sign-in cookies are marked Secure automatically.
- Pin `REQUARA_VERSION` to a release instead of `latest`.
- Back up the volumes: `pgdata`, `s3data` (or your own [object storage](#response-storage)),
  `openbao-data` **and** `openbao-keys`.
  Losing `openbao-keys` makes the encrypted environment secrets unreadable.
- OpenBao unseals itself with a key stored in the `openbao-keys` volume. That keeps the
  install unattended; for stricter setups use OpenBao auto-unseal (cloud KMS/HSM) or an
  existing OpenBao/Vault cluster.
- Provider client secrets can live in OpenBao instead of `.env`: put
  `<id>_client_secret` keys in `secret/requara/prod/auth`.

## Upgrade

```sh
# set REQUARA_VERSION in .env to the new release
docker compose pull && docker compose up -d
```

Database migrations run when the API starts.

### Upgrading to 1.0.0: the server is now the Rust one

From 1.0.0 the image runs the server rewritten in Rust. You upgrade as always: the address, `.env`
and Helm settings, sign-in, database, stored secrets and files stay as they are. The Go server was
published once more, as `1.0.0-go`, so you can go back from 1.0.0 (next section).

**Before you upgrade, take a database dump.** The automatic backup below runs only when the
database has to be migrated, and coming from 0.3.0 nothing has to be. In the install folder:

```sh
docker compose exec -T postgres pg_dump -U requara -Fc requara > before-1.0.0.dump
```

On Kubernetes, with the bundled Postgres of a release named `requara`:

```sh
kubectl -n requara exec requara-postgres-0 -- pg_dump -U requara -Fc requara > before-1.0.0.dump
```

With Helm, don't upgrade from 0.3.0 with `--reuse-values`: that keeps the old chart's default
`image.server: go`, so 1.0.0 goes on running the Go server and later charts refuse to install. Use
`--reset-then-reuse-values` (Helm 3.14 or later) or your values file, and take `image.server: go` out of that file if it is there.

What is different:

- A request that sets no `Accept` header is now sent with `Accept: */*`; the Go server sent none.
  Set the header on the request to send something else. The order of the headers in a sent request
  can differ too.
- The server refuses to start with `BAO_AGENT_ADDR`, `BAO_PROXY_ADDR`, `BAO_HTTP_PROXY` or
  `BAO_SRV_LOOKUP` set (or the same names with `VAULT_`), and says which one. Unset it and set
  `BAO_ADDR` to the address of OpenBao itself. The bundle and the chart set none of them.
- `BAO_MAX_RETRIES` and `BAO_RATE_LIMIT` are no longer read: a failed read from OpenBao at start is
  not tried again.
- Some error texts are worded differently, for example the reason after "not a Postman collection:"
  when an imported file is broken.

### Going back to the Go server

If something doesn't work on 1.0.0, run the Go server on the same data. Both 1.0.0 servers use the same
database schema, so nothing is migrated and you keep what was added since the upgrade. Take a dump
first, as above.

With Docker Compose, set this in `.env`:

```sh
REQUARA_VERSION=1.0.0-go
```

then

```sh
docker compose pull requara && docker compose up -d requara
```

With Helm, set `image.server=go`, which runs the image `1.0.0-go`, and leave `image.tag` empty:

```sh
helm upgrade requara oci://ghcr.io/anilcharles/charts/requara --version 1.0.0 \
  --namespace requara --reset-then-reuse-values --set image.server=go
```

To return to the Rust server, set `REQUARA_VERSION=1.0.0`, or `image.server=rust`, the same way.
Please [open an issue](https://github.com/anilcharles/requara/issues) saying what went wrong: the Go
image is there for that one release, and later releases have only the Rust server.

### Upgrading from a bundle with the project name `requara`

Bundles up to 0.1.6-beta.1 have `name: requara` at the top of `docker-compose.yml`, the same
Compose project name as Requara's development stack. Now the project is `requara-selfhost`, so
its containers and volumes are new (`requara-selfhost_pgdata`, `requara-selfhost_s3data`, …).
**Your existing data is not moved:** a plain `docker compose up -d` with the new file starts an
empty install, and the old volumes
(`requara_pgdata`, `requara_s3data`, `requara_openbao-data`, `requara_openbao-keys`,
`requara_openbao-creds`, `requara_backups`) stay untouched on disk.

To keep your data:

1. In the install folder, with the **old** `docker-compose.yml` still in place, stop the stack
   and keep its volumes (no `-v`):

   ```sh
   docker compose down
   ```

2. Back up every volume (run in the install folder; writes `*.tgz` files there):

   ```sh
   for v in pgdata s3data openbao-data openbao-keys openbao-creds backups; do
     docker run --rm -v "requara_$v:/v:ro" -v "$PWD:/b" debian:bookworm-slim \
       tar czf "/b/requara_$v.tgz" -C /v .
   done
   ```

3. Replace only `docker-compose.yml` and the `openbao/` folder with the new bundle's copies.
   Keep your `.env`, `admins.txt` and `saml/` (the bundle ships `admins.txt` as an empty
   template and would overwrite your admins). Then keep using the old volumes by adding a
   `docker-compose.override.yml` next to `docker-compose.yml` (Compose reads it automatically):

   ```yaml
   volumes:
     pgdata:        { external: true, name: requara_pgdata }
     s3data:        { external: true, name: requara_s3data }
     openbao-data:  { external: true, name: requara_openbao-data }
     openbao-keys:  { external: true, name: requara_openbao-keys }
     openbao-creds: { external: true, name: requara_openbao-creds }
     backups:       { external: true, name: requara_backups }
   ```

   Leave out any line whose volume doesn't exist (`docker volume ls`), for example `backups`
   if you set `REQUARA_BACKUP_VOLUME` to a host folder.

4. `docker compose pull && docker compose up -d`, then sign in and check your workspaces.

Keep the override file for later upgrades. If you develop Requara on the same machine, its dev
stack also uses the project `requara` and the volumes `requara_pgdata` and `requara_s3data`:
don't run both against the same volumes.

### Backups before upgrades

When the new version has to migrate an older database, it backs the database up first. If the
backup fails, the server stops without migrating, so you can always go back. Choose the method
with `REQUARA_BACKUP_METHOD`:

| Method | What it does | Restore |
|---|---|---|
| `file` (default) | `pg_dump` custom-format archive in `REQUARA_BACKUP_DIR` (`/var/lib/requara/backups`, the `backups` volume; a PVC in Helm), named `<db>_backup_v<schema>_<UTC time>.dump` | stop Requara, `pg_restore --clean --if-exists --no-owner -d <database url> <file>`, start the previous image |
| `database` | a copy on the same Postgres server (`CREATE DATABASE … TEMPLATE`); needs `CREATEDB` and no other server connected | rename the databases (the log gives the SQL) |
| `s3` | `pg_dump` streamed straight to S3-compatible object storage (AWS S3, SeaweedFS, R2), as `<prefix>/<db>_backup_v<schema>_<UTC time>.dump`; nothing is written to disk | stop Requara, download the object, `pg_restore --clean --if-exists --no-owner -d <database url> <file>`, start the previous image |
| `sftp` | `pg_dump` streamed to a remote host over SFTP (SSH key login), as `<dir>/<db>_backup_v<schema>_<UTC time>.dump`; nothing is written to local disk | stop Requara, download the file (`scp`; the log gives the command), `pg_restore --clean --if-exists --no-owner -d <database url> <file>`, start the previous image |
| `off` | no backup | — |

The image ships `pg_dump` 17, matching the bundled `postgres:17`; it can't dump a newer server.
The backup folder must be writable by uid 65532. A `backups` volume created by this version is;
one created earlier (or a host folder) may need `chown 65532:65532`. If the server can't write
there, it says so and stops before migrating.
The log line `database backup taken` says where the backup is and how to restore it. Backups
are kept up to `REQUARA_BACKUP_KEEP` (default 5) per database: after a new file backup
succeeds, the oldest beyond that number are deleted, never the one just taken; `0` keeps them
all. A failed backup deletes nothing. Copies made by the `database` method are never deleted;
drop old ones yourself. `REQUARA_BACKUP_KEEP` does not
apply to `s3` or `sftp`: Requara only uploads there; expire old objects with a bucket lifecycle rule (s3) or delete old files on the host (sftp).

For `s3`, set where the backup goes:

| Variable | Example |
|---|---|
| `REQUARA_BACKUP_S3_ENDPOINT` | `https://s3.eu-west-1.amazonaws.com`, `http://seaweedfs:8333` (`http://` turns TLS off); scheme and host only, a URL with a path is refused |
| `REQUARA_BACKUP_S3_REGION` | `eu-west-1` (`auto` for R2) |
| `REQUARA_BACKUP_S3_BUCKET` | `requara-backups` (must exist) |
| `REQUARA_BACKUP_S3_PREFIX` | `requara/` (optional) |
| `REQUARA_BACKUP_S3_PATH_STYLE` | `true` for SeaweedFS |

The keys are not environment variables: put them in the secret store's `backup` secret. With OpenBao,
`bao kv put -mount=secret requara/prod/backup access_key=… secret_key=…`. The key needs
permission to upload (`s3:PutObject`, including multipart uploads, and `s3:AbortMultipartUpload`) to the bucket. When `REQUARA_BACKUP_S3_REGION` is empty, the client first asks the bucket for its region, so the key also needs `s3:GetBucketLocation`; set the region to avoid that. The dump is
uploaded in 16 MiB parts held in memory. If pg_dump or the upload fails, the unfinished upload
is aborted and the server stops before migrating.

For `sftp`, set where the backup goes (Helm: `backup.sftp.host`, `port`, `user`, `dir`):

| Variable | Example |
|---|---|
| `REQUARA_BACKUP_SFTP_HOST` | `backup.example.com` |
| `REQUARA_BACKUP_SFTP_PORT` | `22` (default) |
| `REQUARA_BACKUP_SFTP_USER` | `requara` |
| `REQUARA_BACKUP_SFTP_DIR` | `/srv/backups/requara` (must exist and be writable by that user; empty is the login directory) |

The key is not an environment variable: put a private key without a passphrase (OpenSSH or
PEM; add its public key to the user's `authorized_keys`) and the host's key in known_hosts
format in the secret store's `backup` secret. With OpenBao:
`bao kv put -mount=secret requara/prod/backup private_key=@id_ed25519 known_hosts="$(ssh-keyscan -p 22 backup.example.com)"`.
Host-key checking is always on: a host key not in `known_hosts` stops the backup (and so the
migration). Hashed known_hosts entries are not supported; `ssh-keyscan` without `-H` prints
plain ones. For a port other than 22 the entry starts with `[host]:port`, as `ssh-keyscan -p`
prints it. A key on a `@revoked` line is refused, on every port when the line names only the host.
Host certificates are not supported: a `@cert-authority` line for the backup host stops the start.
The dump is written as `<name>.dump.partial` and renamed when complete; if pg_dump or
the copy fails, the partial file is deleted and the server stops before migrating. The server
needs only SFTP (an `internal-sftp` chroot works), not a shell. `REQUARA_BACKUP_KEEP` does not
apply to `sftp`; delete old files on the host (e.g. a cron job).

## Collections, runner, monitors and the CLI

- **Collections** work like Postman's: variables, auth and pre-request/test scripts on the
  collection apply to every request in it. Import Postman (v2.0/v2.1), Bruno
  and Insomnia collections and cURL commands, export as Postman v2.1 or as files (YAML, for Git). Scripts written for Postman (`pm.test`, `pm.expect`,
  `pm.response`, `pm.environment`, …) run unchanged.
- **Collection Runner** sends a collection in order, any number of iterations, with CSV or JSON
  data files whose columns become variables.
- **Monitors** run a collection on the server on a schedule (every 5 minutes to every week) and
  email the addresses you give when a test fails or a request errors (needs SMTP). A server runs up
  to 8 scheduled monitors at once, a run is stopped as failed after 10 minutes, and a monitor that
  is still running is not started a second time.
- **requara-cli** runs collections in CI, like Newman: create an API key with
  `collections:read`, `runs:write` and, to use `--env`, `environments:read`, then

  ```sh
  REQUARA_URL=https://requara.acme.com REQUARA_API_KEY=rk_live_… \
    requara-cli run "Orders API" --env Staging --data users.csv --reporter junit --out results.xml
  ```

  It exits with 1 when a test fails. Download it from your own server, which sends you to the
  file on its own [server release](https://github.com/anilcharles/Requara/releases?q=server-v&expanded=true),
  so the CLI matches the server:

  ```sh
  curl -fLO https://requara.acme.com/api/downloads/requara-cli-linux-amd64.tar.gz
  ```

  The files are `requara-cli-darwin-arm64.tar.gz`, `requara-cli-darwin-amd64.tar.gz`,
  `requara-cli-linux-amd64.tar.gz`, `requara-cli-linux-arm64.tar.gz` and `requara-cli-windows-amd64.zip`;
  check the file against `requara-cli-checksums.txt` (same path), which also covers
  `requara-selfhost-X.Y.Z.tar.gz`. To check only the files you downloaded:

  ```sh
  shasum -a 256 -c --ignore-missing requara-cli-checksums.txt
  ```

  Server releases after 0.1.5 carry them.
  GitHub's `releases/latest` link doesn't work for these: it points at the newest desktop release.

  In GitHub Actions, the repository's action downloads `requara-cli`, checks it and runs the collection
  (inputs: [`action.yml`](https://github.com/anilcharles/Requara/blob/main/action.yml); the runner must be able to reach your server):

  ```yaml
  - uses: anilcharles/Requara@main   # or a server-vX.Y.Z tag, from 1.2.0 on
    with:
      server-url: https://requara.acme.com
      api-key: ${{ secrets.REQUARA_API_KEY }}
      collection: Orders API
  ```
- **requara-agent** lets My workspace (in the browser) send requests without CORS limits, cookie
  restrictions or localhost blocks, like the Postman Agent. Run it on your computer, paste the
  token it prints in Preferences → Local agent. It listens on 127.0.0.1 only, and only paired
  pages can use it. Install it with
  `cargo install --locked --git https://github.com/anilcharles/Requara requara-agent`.

## Notes

- People can use Requara without signing in: **My workspace** keeps their APIs, requests,
  environments, history and mock servers in their own browser, and runs the same engine as the
  server (OpenAPI design, lint, docs, mocks, scripts and tests) as WebAssembly. Signing in adds
  the organization's team workspaces; "Copy to team workspace" moves personal work over. Requests
  from My workspace are sent by the browser, so APIs that don't allow other websites (CORS) can
  only be reached from a team workspace or the desktop app. The engine (`/core/`, about 1.3 MB
  compressed) downloads once and is cached; the OpenAPI lint and change list are a second
  download (about 15 MB) on first use.

- An install starts with no workspaces. Only a development server (`REQUARA_ENV=dev`) seeds the
  demo "Fieldline Logistics" workspace (a "Shipments API" and five more sample APIs), with
  "Everyone joins" off; the instance admins are invited to it as owners. Installs from before this kept their "Acme Payments" demo as it
  was: if it is marked "Everyone joins", new people join it (as viewers now). Turn that off, or
  delete the workspace, in the admin console. People can create their own workspaces unless an
  admin turns that off.
- `REQUARA_ALLOW_PRIVATE_NETWORK=true` lets the request runner, importing an API from a URL, and
  Update from file in Design call private and internal addresses. Besides 10.x, 172.16.x, 192.168.x and localhost, these include the shared range
  100.64.0.0/10, which some clouds and private networks use for internal services. Only turn it on
  when your APIs are internal: it lets every user reach anything this server can. Only the addresses
  where a cloud machine or pod gets its own identity (such as 169.254.169.254) stay refused.
