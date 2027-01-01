#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
revision=$(git rev-parse --verify "${1:-HEAD}^{commit}")
bucket=$(aws cloudformation describe-stacks --stack-name locus-prod-base \
  --query "Stacks[0].Outputs[?OutputKey=='SourceBucket'].OutputValue | [0]" --output text)
directory=$(mktemp -d)
archive="$directory/source.zip"
trap 'rm -f "$archive"; rmdir "$directory"' EXIT
# Build only the selected commit. Do not include working-tree files or credentials.
git archive --format=zip "$revision" Dockerfile .dockerignore Cargo.toml Cargo.lock src web \
  docs/clients.md docs/privacy.md docs/terms.md docs/start.md docs/contact.md docs/cli.md LICENSE > "$archive"
zip -q -j "$archive" deploy/buildspec.yml
unzip -tq "$archive" buildspec.yml
aws s3api put-object --bucket "$bucket" --key source.zip --body "$archive" \
  --if-none-match '*' --server-side-encryption AES256 >/dev/null
trap 'aws s3api delete-object --bucket "$bucket" --key source.zip >/dev/null; rm -f "$archive"; rmdir "$directory"' EXIT
id=$(aws codebuild start-build --project-name locus-prod \
  --environment-variables-override "name=REVISION,value=$revision,type=PLAINTEXT" \
  --query build.id --output text)
echo "Build $id"
while true; do
  status=$(aws codebuild batch-get-builds --ids "$id" --query 'builds[0].buildStatus' --output text)
  case "$status" in
    IN_PROGRESS) sleep 10 ;;
    SUCCEEDED) break ;;
    *) echo "Build $status. Check /ecs/locus-prod for the build log." >&2; exit 1 ;;
  esac
done
aws ecr describe-images --repository-name locus --image-ids "imageTag=$revision" \
  --query 'imageDetails[0].imageDigest' --output text
