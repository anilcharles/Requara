#!/usr/bin/env bash
# Round trip against the dev S3 (SeaweedFS on localhost:9000): create a bucket,
# PUT an object, read it back, delete both. Uses the dev keys from
# dev/infra/seaweedfs/s3.json. Exits non-zero on the first failure.
#   S3_CHECK_KEEP=1  leave the bucket and object in place (to check they survive a restart)
set -euo pipefail
ENDPOINT="${S3_ENDPOINT:-http://localhost:9000}"
BUCKET="${S3_CHECK_BUCKET:-requara-s3-check}"
KEY="check.txt"
BODY="requara dev s3 check"
s3() { curl -sS --fail-with-body --aws-sigv4 "aws:amz:us-east-1:s3" --user "requara:requara-dev-s3" "$@"; }

# The master needs a few seconds after a (re)start before it serves requests.
for _ in $(seq 1 30); do
  s3 -o /dev/null "$ENDPOINT/" 2>/dev/null && break
  sleep 1
done

s3 -o /dev/null -X PUT "$ENDPOINT/$BUCKET" 2>/dev/null || true  # already there is fine
if [ -z "${S3_CHECK_READONLY:-}" ]; then
  s3 -o /dev/null -X PUT --data-binary "$BODY" "$ENDPOINT/$BUCKET/$KEY"
fi
got="$(s3 "$ENDPOINT/$BUCKET/$KEY")"
[ "$got" = "$BODY" ] || { echo "S3 check: read back '$got', want '$BODY'" >&2; exit 1; }
if [ -z "${S3_CHECK_KEEP:-}" ]; then
  s3 -o /dev/null -X DELETE "$ENDPOINT/$BUCKET/$KEY"
  s3 -o /dev/null -X DELETE "$ENDPOINT/$BUCKET"
fi
echo "S3 check: ok ($ENDPOINT, bucket $BUCKET)"
