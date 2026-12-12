#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
project_name="fdc-persist-smoke-$$"
postgres_host_port="${POSTGRES_HOST_PORT-}"
seaweedfs_host_port="${SEAWEEDFS_HOST_PORT-}"

export POSTGRES_HOST_PORT="$postgres_host_port"
export SEAWEEDFS_HOST_PORT="$seaweedfs_host_port"
export POSTGRES_DB=fdc_backend_smoke
export POSTGRES_USER=fdc
export POSTGRES_PASSWORD=fdc_local_password
export AWS_ACCESS_KEY_ID=fdc-local-access-key
export AWS_SECRET_ACCESS_KEY=fdc-local-secret-key
export AWS_DEFAULT_REGION=us-east-1

compose=(
  docker compose
  --project-name "$project_name"
  --project-directory "$repo_root"
  -f "$repo_root/compose.yaml"
)

cleanup() {
  "${compose[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
}
trap cleanup EXIT

run_aws() {
  "${compose[@]}" run --rm -T --no-deps aws-cli "$@"
}

"${compose[@]}" up --detach --wait --wait-timeout 120 postgres seaweedfs

bucket="fdc-persist-$project_name"

"${compose[@]}" exec -T postgres psql \
  -U "$POSTGRES_USER" \
  -d "$POSTGRES_DB" \
  -v ON_ERROR_STOP=1 \
  -c "CREATE TABLE persistence_probe (marker TEXT PRIMARY KEY)" \
  -c "INSERT INTO persistence_probe (marker) VALUES ('$project_name')" >/dev/null

run_aws s3api create-bucket --bucket "$bucket" >/dev/null
run_aws s3api put-object \
  --bucket "$bucket" \
  --key persistence-probe \
  --body /etc/hostname >/dev/null

"${compose[@]}" restart postgres seaweedfs
"${compose[@]}" up --detach --wait --wait-timeout 120 postgres seaweedfs

persisted_marker="$("${compose[@]}" exec -T postgres psql \
  -U "$POSTGRES_USER" \
  -d "$POSTGRES_DB" \
  -v ON_ERROR_STOP=1 \
  -Atc "SELECT marker FROM persistence_probe")"
if [[ "$persisted_marker" != "$project_name" ]]; then
  printf 'PostgreSQL data did not persist across restart.\n' >&2
  exit 1
fi

run_aws s3api head-object \
  --bucket "$bucket" \
  --key persistence-probe >/dev/null

printf 'Compose healthchecks and PostgreSQL/S3 persistence passed.\n'