#!/usr/bin/env bash
# Run from the project root after docker compose build. Uses only fresh test volumes.
set -euo pipefail
set +x
export LOCUS_URL=https://localhost:8443
export LOCUS_PUBLISH=127.0.0.1:8443
mkdir -p target
work=$(mktemp -d target/compose-check-XXXXXXXX)
project="locus-smoke-${work##*-}"
project=${project,,}
compose_test() { docker compose --project-name "$project" --file compose.yaml "$@"; }
cleanup() {
  unset LOCUS_TOKEN
  compose_test down --volumes
}
trap cleanup EXIT
LOCUS_TOKEN=$(compose_test run --no-deps --rm -T locus init)
[[ $LOCUS_TOKEN == lc_owner_* ]]
export LOCUS_TOKEN
compose_test up -d --no-build
compose_test cp locus:/config/localhost-ca.pem "$work/ca.pem"
check_ready() {
  curl --silent --show-error --fail --retry 5 --retry-connrefused --retry-delay 1 \
    --cacert "$work/ca.pem" "$LOCUS_URL/app.js" -o "$work/app.js"
  cmp web/app.js "$work/app.js"
}
check_ready
locus_test() {
  compose_test exec -T -e LOCUS_TOKEN -e LOCUS_CA=/config/localhost-ca.pem locus locus "$@"
}
locus_test dimensions create career/projects
locus_test put career/projects/status active
compose_test restart locus
check_ready
locus_test get career/projects/status --json | grep -q '"active"'
echo 'Compose HTTPS, embedded assets, CLI and encrypted restart passed'
