# Deploy Locus on AWS

Run these commands from the repository root with AWS CLI v2 and the intended AWS profile and region. Use the existing VPC with an internet gateway, one public subnet and a private PostgreSQL server. Choose a free subnet range in a second availability zone. The application uses one ARM64 Fargate task by default.

## Prepare the shared resources once

Create an ECS cluster named `locus-prod`, an immutable ECR repository named `locus` and a CloudWatch log group named `/ecs/locus-prod` with a retention policy. If these resources already exist, reuse them.

```sh
aws ecs create-cluster --cluster-name locus-prod
aws ecr create-repository --repository-name locus --image-tag-mutability IMMUTABLE --image-scanning-configuration scanOnPush=true
aws logs create-log-group --log-group-name /ecs/locus-prod
aws logs put-retention-policy --log-group-name /ecs/locus-prod --retention-in-days 14
```

Set the five variables below for your VPC. The base stack adds the second subnet and its own route table, a public HTTPS security group and a task security group. It grants that task group access to PostgreSQL on port 5432 and creates scoped execution and build roles.

```sh
aws cloudformation deploy --stack-name locus-prod-base --template-file deploy/base.yaml \
  --capabilities CAPABILITY_IAM --parameter-overrides "Vpc=$VPC" "DatabaseGroup=$DB_GROUP" \
  "InternetGateway=$GATEWAY" "NewSubnetCidr=$CIDR" "NewSubnetZone=$ZONE"
```

## Build an image

```sh
bash deploy/build.sh HEAD
```

The script sends the selected Git revision's Docker build inputs and the local buildspec to a private S3 bucket. CodeBuild adds the regional RDS certificate bundle, checks both binaries and pushes the image to ECR under the full commit hash. The script deletes the ZIP on exit. The bucket also expires build inputs after one day. Use a new commit for each build. See `/ecs/locus-prod` for build logs.

Check the ECR scan for the image. To verify startup and database access before configuring DNS, run `python3 deploy/smoke.py "$REVISION"` with the full Git hash. This starts a temporary Fargate task with the database and key secrets and a loopback-only HTTP listener. The probe checks the dashboard, guide, health route and anonymous API rejection. It uses placeholder Google credentials and stops the task when finished.

## Configure the hosted service

Follow the [Google and PostgreSQL setup](../docs/hosted.md). Create three entries in Secrets Manager with the default AWS-managed key. Use a dedicated database and credentials. Keep secret values out of your shell history and Git.

| Secret name | Value |
| --- | --- |
| `locus/prod/database` | PostgreSQL URL including credentials and `sslmode=require` |
| `locus/prod/master-key` | 64 hexadecimal characters |
| `locus/prod/google` | JSON object with `client_id` and `client_secret` string fields |

Request a public ACM certificate in the same region for the chosen hostname. Publish the ACM validation CNAME at your DNS provider and wait for the certificate to be issued. Register the exact `https://<hostname>/auth/google/callback` URI in the Google web client.

```sh
bash deploy/service.sh "$DOMAIN" "$CERTIFICATE_ARN" "$PUBLIC_SUBNET" "$REVISION" "$HOSTED_ZONE_ID"
```

Set `REVISION` to the commit used to build the image. The final argument is optional. Supply it for a Route 53 zone where the hostname has no existing record. Otherwise point your DNS provider's CNAME or apex alias to the load balancer hostname printed by the script. The service accepts HTTPS on port 443 and keeps the task's port 8080 accessible only to the load balancer. A public task IP allows outbound HTTPS without a NAT gateway.

When DNS resolves, check the dashboard and health endpoint, then test sign-in and tenant isolation as described in the hosted guide.

```sh
curl -fsS "https://$DOMAIN/healthz"
curl -fsS "https://$DOMAIN/" | grep '<title>'
curl -sS -o /dev/null -w '%{http_code}\n' "https://$DOMAIN/api/v1/parameters"
```

The last request should return `401`. To scale, set `LOCUS_TASK_COUNT` to the desired number of tasks when rerunning `service.sh`. The service uses the digest of the selected revision. If you rotate a secret, force a fresh deployment so tasks pick up the new value.
