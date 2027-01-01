#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
if [[ $# -lt 4 || $# -gt 5 ]]; then
  echo "Usage: bash deploy/service.sh DOMAIN CERTIFICATE_ARN EXISTING_PUBLIC_SUBNET REVISION [HOSTED_ZONE_ID]" >&2
  exit 2
fi
domain=$1
certificate=$2
subnet=$3
revision=$(git rev-parse --verify "$4^{commit}")
zone=${5:-}
count=${LOCUS_TASK_COUNT:-1}
output() {
  aws cloudformation describe-stacks --stack-name "$1" \
    --query "Stacks[0].Outputs[?OutputKey=='$2'].OutputValue | [0]" --output text
}
secret() {
  aws secretsmanager describe-secret --secret-id "locus/prod/$1" --query ARN --output text
}
status=$(aws acm describe-certificate --certificate-arn "$certificate" --query Certificate.Status --output text)
[[ "$status" == ISSUED ]] || { echo "ACM certificate is not issued." >&2; exit 1; }
names=$(aws acm describe-certificate --certificate-arn "$certificate" \
  --query 'Certificate.SubjectAlternativeNames' --output text)
if ! printf '%s\n' "$names" | tr '\t' '\n' | grep -Fxq -e "$domain" -e "*.${domain#*.}"; then
  echo "The issued certificate does not cover $domain." >&2
  exit 1
fi
digest=$(aws ecr describe-images --repository-name locus --image-ids "imageTag=$revision" \
  --query 'imageDetails[0].imageDigest' --output text)
vpc=$(aws ec2 describe-subnets --subnet-ids "$subnet" --query 'Subnets[0].VpcId' --output text)
role=$(output locus-prod-base ExecutionRole)
public_subnet=$(output locus-prod-base Subnet)
load_balancer_group=$(output locus-prod-base LoadBalancerGroup)
task_group=$(output locus-prod-base TaskGroup)
database=$(secret database)
master_key=$(secret master-key)
google=$(secret google)
aws cloudformation deploy --stack-name locus-prod-service --template-file deploy/service.yaml \
  --parameter-overrides "Vpc=$vpc" "ExistingPublicSubnet=$subnet" "PublicSubnet=$public_subnet" \
  "ExecutionRole=$role" "LoadBalancerGroup=$load_balancer_group" "TaskGroup=$task_group" \
  "Domain=$domain" "CertificateArn=$certificate" "ImageDigest=$digest" "HostedZone=$zone" \
  "DatabaseArn=$database" "MasterKeyArn=$master_key" "GoogleArn=$google" "DesiredCount=$count" \
  --tags Application=locus Environment=prod --no-fail-on-empty-changeset
aws ecs wait services-stable --cluster locus-prod --services locus
target=$(output locus-prod-service TargetGroup)
healthy=$(aws elbv2 describe-target-health --target-group-arn "$target" \
  --query "length(TargetHealthDescriptions[?TargetHealth.State=='healthy'])" --output text)
[[ "$healthy" == "$count" ]] || { echo "Expected $count healthy targets, found $healthy." >&2; exit 1; }
echo "Load balancer DNS: $(output locus-prod-service LoadBalancerDns)"
