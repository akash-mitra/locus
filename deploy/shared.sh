#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
if [[ $# -ne 5 ]]; then
  echo "Usage: bash deploy/shared.sh DOMAIN CLUSTER PUBLIC_SUBNET PROXY_SECURITY_GROUP REVISION" >&2
  exit 2
fi
domain=$1
cluster=$2
subnet=$3
proxy_group=$4
revision=$(git rev-parse --verify "$5^{commit}")
count=${LOCUS_TASK_COUNT:-1}
base_output() {
  aws cloudformation describe-stacks --stack-name locus-prod-base \
    --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue | [0]" --output text
}
secret() {
  aws secretsmanager describe-secret --secret-id "locus/prod/$1" --query ARN --output text
}
status=$(aws ecs describe-clusters --clusters "$cluster" --query 'clusters[0].status' --output text)
[[ "$status" == ACTIVE ]] || { echo "Expected an active ECS cluster." >&2; exit 1; }
vpc=$(aws ec2 describe-subnets --subnet-ids "$subnet" --query 'Subnets[0].VpcId' --output text)
task_group=$(base_output TaskGroup)
groups=$(aws ec2 describe-security-groups --group-ids "$task_group" "$proxy_group" \
  --query "length(SecurityGroups[?VpcId=='$vpc'])" --output text)
[[ "$groups" == 2 ]] || { echo "Proxy and task groups must be distinct and in the subnet VPC." >&2; exit 1; }
role=$(base_output ExecutionRole)
digest=$(aws ecr describe-images --repository-name locus --image-ids "imageTag=$revision" \
  --query 'imageDetails[0].imageDigest' --output text)
database=$(secret database)
master_key=$(secret master-key)
google=$(secret google)
aws cloudformation deploy --stack-name locus-prod-shared --template-file deploy/shared.yaml \
  --parameter-overrides "Vpc=$vpc" "Cluster=$cluster" "PublicSubnet=$subnet" \
  "ProxyGroup=$proxy_group" "TaskGroup=$task_group" "ExecutionRole=$role" "Domain=$domain" \
  "ImageDigest=$digest" "DatabaseArn=$database" "MasterKeyArn=$master_key" "GoogleArn=$google" \
  "DesiredCount=$count" --tags Application=locus Environment=prod --no-fail-on-empty-changeset
aws ecs wait services-stable --cluster "$cluster" --services locus
current=$(aws ecs describe-services --cluster "$cluster" --services locus \
  --query 'services[0].runningCount' --output text)
[[ "$current" == "$count" ]] || { echo "Expected $count running tasks, found $current." >&2; exit 1; }
echo "Locus is running. Configure the HTTPS proxy for $domain to use app.locus.internal:8080."
