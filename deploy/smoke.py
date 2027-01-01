"""Run a disposable Fargate task without a load balancer or public ingress."""
import json
import subprocess
import sys
import time


def aws(*args):
    data = subprocess.check_output(["aws", *args, "--output", "json"])
    return json.loads(data) if data else {}


def secret(name):
    return aws("secretsmanager", "describe-secret", "--secret-id", f"locus/prod/{name}")["ARN"]


def smoke(revision):
    stack = aws("cloudformation", "describe-stacks", "--stack-name", "locus-prod-base")
    outputs = {item["OutputKey"]: item["OutputValue"] for item in stack["Stacks"][0]["Outputs"]}
    image = aws("ecr", "describe-images", "--repository-name", "locus",
                "--image-ids", f"imageTag={revision}")["imageDetails"][0]
    repo = aws("ecr", "describe-repositories", "--repository-names", "locus")["repositories"][0]
    app = {
        "name": "locus",
        "image": repo["repositoryUri"] + "@" + image["imageDigest"],
        "essential": True,
        "command": ["hosted"],
        "linuxParameters": {"initProcessEnabled": True},
        "environment": [
            {"name": "LOCUS_URL", "value": "https://locus.invalid"},
            {"name": "LOCUS_BIND", "value": "127.0.0.1:8080"},
            {"name": "LOCUS_DATABASE_CA", "value": "/etc/locus/rds-ca.pem"},
            {"name": "LOCUS_GOOGLE_CLIENT_ID", "value": "smoke-test"},
            {"name": "LOCUS_GOOGLE_CLIENT_SECRET", "value": "smoke-test"},
        ],
        "secrets": [
            {"name": "LOCUS_DATABASE_URL", "valueFrom": secret("database")},
            {"name": "LOCUS_MASTER_KEY", "valueFrom": secret("master-key")},
        ],
        "logConfiguration": {"logDriver": "awslogs", "options": {
            "awslogs-group": "/ecs/locus-prod",
            "awslogs-region": repo["repositoryArn"].split(":")[3],
            "awslogs-stream-prefix": "app",
        }},
    }
    probe = """
import http.client
import time

def check(path, status):
    connection = http.client.HTTPConnection("127.0.0.1", 8080, timeout=3)
    connection.request("GET", path, headers={"Host": "locus.invalid"})
    response = connection.getresponse()
    assert response.status == status, (path, response.status)
    return response.read()

for attempt in range(30):
    try:
        check("/healthz", 200)
        break
    except OSError:
        time.sleep(1)
else:
    raise RuntimeError("Server startup timed out")
assert b"Locus" in check("/", 200)
assert b"ChatGPT Web" in check("/guide", 200)
check("/api/v1/parameters", 401)
"""
    sidecar = {
        "name": "probe",
        "image": "public.ecr.aws/docker/library/python:3.13-alpine",
        "essential": True,
        "dependsOn": [{"containerName": "locus", "condition": "START"}],
        "entryPoint": ["python3", "-c"],
        "command": [probe],
    }
    definition = {
        "family": "locus-prod-smoke",
        "executionRoleArn": outputs["ExecutionRole"],
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        "cpu": "256",
        "memory": "1024",
        "runtimePlatform": {"cpuArchitecture": "ARM64", "operatingSystemFamily": "LINUX"},
        "containerDefinitions": [app, sidecar],
    }
    network = {"awsvpcConfiguration": {
        "subnets": [outputs["Subnet"]],
        "securityGroups": [outputs["TaskGroup"]],
        "assignPublicIp": "ENABLED",
    }}
    arn = aws("ecs", "register-task-definition", "--cli-input-json",
              json.dumps(definition))["taskDefinition"]["taskDefinitionArn"]
    task = None
    try:
        run = aws("ecs", "run-task", "--cluster", "locus-prod", "--launch-type", "FARGATE",
                  "--task-definition", arn, "--network-configuration", json.dumps(network))
        if run["failures"]:
            raise RuntimeError(run["failures"])
        task = run["tasks"][0]["taskArn"]
        print("Smoke task", task, flush=True)
        for _ in range(36):
            state = aws("ecs", "describe-tasks", "--cluster", "locus-prod", "--tasks", task)["tasks"][0]
            if state["lastStatus"] == "STOPPED":
                break
            time.sleep(5)
        else:
            raise TimeoutError("Smoke task timed out")
        containers = {c["name"]: c for c in state["containers"]}
        if containers["probe"].get("exitCode") != 0:
            raise RuntimeError((state["stoppedReason"], {name: c.get("reason") for name, c in containers.items()}))
        print("Passed: /healthz, /, /guide and unauthenticated API rejection")
    finally:
        if task:
            aws("ecs", "stop-task", "--cluster", "locus-prod", "--task", task)
        aws("ecs", "deregister-task-definition", "--task-definition", arn)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 deploy/smoke.py FULL_GIT_REVISION")
    smoke(sys.argv[1])
