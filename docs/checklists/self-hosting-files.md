# Keeping the self-hosting files in sync

The self-host page and the Docker Compose and Helm docs show two files in full: a single-file
`docker-compose.yml` and an example `values.yaml`, both in `site/src/content/quickstart/`. They are
copies of what is in `server/deploy/`.

1. A change to `server/deploy/docker-compose.yml` or `server/deploy/openbao/` needs the same change
   in the single-file `docker-compose.yml`.
2. A new setting on the `requara` service, or in the chart, goes into both files by hand. Also
   update `server/deploy/.env.example`, the chart's `values.yaml`,
   `server/deploy/kubernetes/requara.yaml` and
   [the self-hosting guide](../../server/deploy/README.md) where they apply.
3. Both files show every choice: the default switched on, the others commented out. A link to
   another page does not count as showing them.
4. Run `npm test` in `site/`. It needs Docker Compose for the comparison of the two Compose setups.
   It does not compare the environment variables of the `requara` service, so check those
   yourself.
