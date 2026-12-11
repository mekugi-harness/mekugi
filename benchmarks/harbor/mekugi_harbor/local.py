"""Restrict native login transfer to a local Docker daemon."""
import os
import subprocess


def require_local_docker():
    if os.environ.get("DOCKER_HOST") and not os.environ["DOCKER_HOST"].startswith("unix://"):
        raise ValueError("Remote Docker hosts are unsupported with subscription credentials.")
    context = subprocess.check_output(["docker", "context", "show"], text=True).strip()
    endpoint = subprocess.check_output(
        ["docker", "context", "inspect", context, "--format", "{{.Endpoints.docker.Host}}"],
        text=True,
    ).strip()
    if not endpoint.startswith("unix://"):
        raise ValueError("Use a local Unix Docker context for subscription credentials.")
