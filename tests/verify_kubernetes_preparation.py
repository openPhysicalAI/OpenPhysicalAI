#!/usr/bin/env python3
"""Read-only evidence for one platform-owned K8s LeRobot preparation run.

No submit, exec-in-pod, patch, database access, or credential copy occurs. A
short-lived loopback SSH tunnel preserves local kubeconfig/TLS validation.
--verify-loader sends only output GET grants over stdin to an already-installed
independent verifier on the same authorized gateway host. No input is saved.
"""
import argparse
import contextlib
import copy
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import shlex
import socket
import subprocess
import sys
import time
import urllib.parse
import urllib.request

from verify_preparation_run import MAX_INPUT, NoRedirect, ReadbackError, load_spec, parse_json, require

MAX_RESPONSE = 2 * 1024 * 1024
HEX = r"[a-f0-9]{64}"
ID = r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}"
IMAGE = r"[a-z0-9][a-z0-9.:-]*/[a-z0-9_./-]+@sha256:" + HEX


def trusted_worker_source():
    """Mirror executor.rs exactly; compare both frozen bundle and executed code."""
    root = Path(__file__).resolve().parents[1] / "apps/api/src"
    names = ("worker.py", "ssh_supervisor.py", "simulation_container.py", "lerobot_prepare.py", "operators.json",
             "simulation_engines.json", "indoor_capture.py", "indoor_scene.json", "isaac_humanoid.py")
    sources = {}
    try:
        for name in names:
            with (root / name).open("rb") as handle:
                payload = handle.read(256 * 1024 + 1)
            require(len(payload) <= 256 * 1024, "local_worker_source_limit")
            payload.decode("utf-8")
            sources[name] = payload
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("local_worker_source_unavailable") from None
    worker = b"\n".join(sources[name] for name in ("indoor_capture.py", "isaac_humanoid.py", "lerobot_prepare.py", "worker.py"))
    require(len(worker) <= 120 * 1024, "local_worker_source_limit")
    bundle = hashlib.sha256(b"".join(sources[name] for name in names)).hexdigest()
    return worker, bundle


def exact_string(value, pattern, code):
    require(isinstance(value, str) and re.fullmatch(pattern, value) is not None, code)
    return value


def process(command, payload=None, seconds=30, limit=MAX_RESPONSE, code="command_failed"):
    """Bound both input/output and time; never echo argv, stderr, or exception text."""
    require(payload is None or isinstance(payload, bytes) and len(payload) <= MAX_INPUT, "input_size_limit")
    child = None
    try:
        child = subprocess.Popen(command, stdin=subprocess.PIPE if payload is not None else subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        output, offset, deadline = bytearray(), 0, time.monotonic() + seconds
        with selectors.DefaultSelector() as selector:
            selector.register(child.stdout, selectors.EVENT_READ)
            if payload is not None:
                if payload:
                    selector.register(child.stdin, selectors.EVENT_WRITE)
                else:
                    child.stdin.close()
            while selector.get_map():
                require(time.monotonic() < deadline, "command_timeout")
                for key, _ in selector.select(0.2):
                    if key.fileobj is child.stdout:
                        chunk = os.read(child.stdout.fileno(), min(65536, limit + 1 - len(output)))
                        if not chunk:
                            selector.unregister(child.stdout)
                            continue
                        output.extend(chunk)
                        require(len(output) <= limit, "command_output_size_limit")
                    else:
                        offset += os.write(child.stdin.fileno(), payload[offset:offset + 4096])
                        if offset == len(payload):
                            selector.unregister(child.stdin)
                            child.stdin.close()
            require(child.wait(timeout=max(0.1, deadline - time.monotonic())) == 0, code)
        return bytes(output)
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError(code) from None
    finally:
        if child is not None:
            if child.poll() is None:
                child.kill()
                child.wait()
            if child.stdout:
                child.stdout.close()
            if child.stdin and not child.stdin.closed:
                child.stdin.close()


def fetch_run(api, run_id):
    exact_string(run_id, r"run-[A-Za-z0-9-]{1,80}", "invalid_run_id")
    try:
        parsed = urllib.parse.urlsplit(api)
        require(parsed.scheme in ("http", "https") and parsed.hostname in ("127.0.0.1", "localhost", "::1")
                and parsed.path in ("", "/") and not parsed.username and not parsed.password
                and not parsed.query and not parsed.fragment, "api_must_be_local_origin")
        request = urllib.request.Request(api.rstrip("/") + "/api/runs/" + run_id, method="GET")
        with urllib.request.build_opener(NoRedirect()).open(request, timeout=20) as response:
            require(response.status == 200, "platform_run_unavailable")
            payload = response.read(MAX_RESPONSE + 1)
        require(len(payload) <= MAX_RESPONSE, "platform_response_size_limit")
        value = parse_json(payload).get("run")
        require(isinstance(value, dict), "platform_run_unavailable")
        return value
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("platform_run_unavailable") from None


def require_default_gateway_auth(gateway):
    """Mirror the platform's absent env-key fallback, never borrow explicit keys."""
    auth_method = gateway.get("connection", {}).get("authMethod", "private_key")
    reference = gateway.get("credentialRef") or ""
    require(auth_method in ("private_key", "ssh_config") and isinstance(reference, str), "gateway_requires_default_local_ssh_auth")
    if reference in ("", "ssh-config://default"):
        return
    match = re.fullmatch(r"env://([A-Za-z_][A-Za-z0-9_-]{0,63})", reference)
    require(match is not None, "gateway_requires_default_local_ssh_auth")
    name = match.group(1).upper().replace("-", "_") + "_PRIVATE_KEY_PATH"
    # Presence alone matters, including an explicitly configured empty value.
    # Never read, use, or report the path/value; explicit credential modes are
    # intentionally unsupported by this read-only acceptance helper.
    require(name not in os.environ, "gateway_requires_default_local_ssh_auth")


def run_identity(run, run_id, ssh_host):
    execution, config = run.get("execution", {}), run.get("config", {})
    require(run.get("id") == run_id and config.get("executor", {}).get("task") == "lerobot-prepare"
            and execution.get("task") == "lerobot-prepare" and execution.get("driver") == "kubernetes", "unexpected_platform_run")
    spec, resource, gateway = execution.get("spec", {}), execution.get("resourceSnapshot", {}), execution.get("gatewaySnapshot", {})
    require(spec.get("runId") == run_id and spec.get("task") == "lerobot-prepare"
            and spec.get("operator", {}).get("id") == "lerobot-prepare"
            and spec.get("operator", {}).get("version") == "1"
            and spec.get("operator", {}).get("resultContract") == "lerobot_preparation", "unexpected_operator")
    require(resource.get("resourceType") == "kubernetes_cluster" and resource.get("id") == run.get("resourceId"), "resource_identity_mismatch")
    exact_string(resource.get("id"), ID, "invalid_resource_id")
    connection = resource.get("connection", {})
    require(gateway.get("resourceType") == "ssh_machine" and gateway.get("id") == connection.get("sshGatewayResourceId"), "gateway_identity_mismatch")
    g = gateway.get("connection", {})
    host = exact_string(g.get("host"), ID, "invalid_gateway_host")
    user = exact_string(g.get("username"), r"[A-Za-z_][A-Za-z0-9_-]{0,63}", "invalid_gateway_user")
    require(ssh_host == user + "@" + host, "gateway_host_mismatch")
    require(not g.get("jumpHost"), "nested_gateway_not_supported")
    require_default_gateway_auth(gateway)
    port = g.get("port", 22)
    require(type(port) is int and 1 <= port <= 65535, "invalid_gateway_port")
    require(execution.get("externalId") == "opa-" + run_id, "job_name_mismatch")
    exact_string(execution.get("externalUid"), ID, "missing_job_uid")
    exact_string(execution.get("planHash"), HEX, "invalid_plan_hash")
    namespace = execution.get("namespace") or "default"
    exact_string(namespace, r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", "invalid_namespace")
    require(namespace == (connection.get("namespace") or "default"), "namespace_mismatch")
    runtime = config.get("preparationRuntime", {})
    require(runtime == spec.get("preparationRuntime")
            and runtime == spec.get("preparation", {}).get("runtime", {}).get("configuration"), "runtime_snapshot_mismatch")
    require(execution.get("image") == runtime.get("containerImage"), "image_snapshot_mismatch")
    exact_string(execution.get("image"), IMAGE, "invalid_image_digest")
    cpu, memory = runtime.get("cpu"), runtime.get("memoryGiB")
    require(type(cpu) is int and 1 <= cpu <= 8 and type(memory) is int and 4 <= memory <= 32, "invalid_runtime_resources")
    expected_resources = {"requests": {"cpu": str(cpu), "memory": str(memory) + "Gi", "ephemeral-storage": "1Gi"},
                          "limits": {"cpu": str(cpu), "memory": str(memory) + "Gi", "ephemeral-storage": "8Gi"}}
    require(execution.get("kubernetesResources") == expected_resources, "invalid_runtime_resources")
    exact_string(spec.get("bundleDigest"), HEX, "invalid_bundle_digest")
    exact_string(spec.get("preparationFingerprint"), HEX, "invalid_recipe_fingerprint")
    return {"execution": execution, "resource": resource, "connection": connection, "sshPort": port, "namespace": namespace}


def tls_target(cluster, override=None):
    require(cluster.get("insecure-skip-tls-verify") is not True and not cluster.get("proxy-url"), "unsafe_kubeconfig_tls")
    try:
        url = urllib.parse.urlsplit(override or cluster.get("server", ""))
        require(url.scheme == "https" and url.hostname and not url.username and not url.password and not url.query
                and not url.fragment and url.path in ("", "/"), "invalid_kubernetes_server")
        host, port = url.hostname, url.port or 443
        exact_string(host, r"[A-Za-z0-9][A-Za-z0-9.:-]{0,252}", "invalid_kubernetes_host")
        tls = cluster.get("tls-server-name") or host
        exact_string(tls, r"[A-Za-z0-9][A-Za-z0-9.:-]{0,252}", "invalid_kubernetes_tls_name")
        return host, port, tls
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("invalid_kubernetes_server") from None


def ssh_base(ssh_host, port):
    return ["ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "StrictHostKeyChecking=yes",
            "-o", "ForwardAgent=no", "-o", "PermitLocalCommand=no", "-o", "ControlMaster=no",
            "-o", "ControlPath=none", "-o", "ForkAfterAuthentication=no", "-p", str(port)]


@contextlib.contextmanager
def tunnel(ssh_host, ssh_port, host, port):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        local_port = listener.getsockname()[1]
    destination = "[" + host + "]" if ":" in host else host
    command = ssh_base(ssh_host, ssh_port) + ["-N", "-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=10",
        "-o", "ServerAliveCountMax=2", "-L", f"127.0.0.1:{local_port}:{destination}:{port}", "--", ssh_host]
    child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 12
        while True:
            require(child.poll() is None, "ssh_gateway_failed")
            try:
                with socket.create_connection(("127.0.0.1", local_port), timeout=0.2):
                    break
            except OSError:
                require(time.monotonic() < deadline, "ssh_gateway_timeout")
                time.sleep(0.1)
        yield f"https://127.0.0.1:{local_port}"
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def get_objects(identity, kubeconfig, ssh_host):
    require(kubeconfig.is_absolute() and kubeconfig.is_file(), "kubeconfig_unavailable")
    base = ["kubectl", "--kubeconfig", str(kubeconfig)]
    context = identity["connection"].get("context")
    if context:
        require(isinstance(context, str) and len(context) <= 256 and not any(ord(c) < 32 for c in context), "invalid_kube_context")
        base += ["--context", context]
    view = parse_json(process(base + ["config", "view", "--minify", "-o", "json"], seconds=10, code="kubeconfig_unavailable"))
    require(len(view.get("clusters", [])) == 1, "ambiguous_kubeconfig_cluster")
    require(all(not user.get("user", {}).get("exec") and not user.get("user", {}).get("auth-provider") for user in view.get("users", [])), "kubeconfig_auth_plugins_not_supported")
    host, port, tls = tls_target(view["clusters"][0]["cluster"], identity["connection"].get("apiServer"))
    with tunnel(ssh_host, identity["sshPort"], host, port) as server:
        command = base + ["--namespace", identity["namespace"], "--server", server, "--tls-server-name", tls, "--request-timeout=15s"]
        job_name = identity["execution"]["externalId"]
        job = parse_json(process(command + ["get", "job", job_name, "-o", "json"], code="job_read_failed"))
        pods = parse_json(process(command + ["get", "pods", "-l", "job-name=" + job_name, "-o", "json"], code="pod_read_failed"))
    return job, pods


def get_only_spec(actual, expected):
    require(isinstance(actual, dict), "invalid_worker_input")
    redacted = copy.deepcopy(actual)
    preparation = redacted.get("preparation", {})
    require(isinstance(preparation, dict), "invalid_worker_input")
    objects = preparation.get("source", {}).get("objects", {})
    require(isinstance(objects, dict), "invalid_worker_input")
    for value in objects.values():
        require(isinstance(value, dict), "invalid_worker_input")
        value.pop("readUrl", None)
    preparation.pop("output", None)
    require(redacted == expected, "worker_input_snapshot_mismatch")
    p = actual["preparation"]
    grants = p.get("output", {}).get("grants")
    require(isinstance(grants, dict) and all(isinstance(value, dict) for value in grants.values()), "invalid_output_grants")
    projected = {key: actual[key] for key in ("runId", "task", "preparationFingerprint", "bundleDigest")}
    projected["preparation"] = {"schema": p["schema"], "outputFiles": p["outputFiles"],
        "source": {key: p["source"][key] for key in ("datasetId", "version")},
        "recipe": {"episodeIndices": p["recipe"]["episodeIndices"]},
        "output": {"grants": {name: {"getUrl": grant.get("getUrl")} for name, grant in grants.items()}}}
    import io
    payload = json.dumps(projected, allow_nan=False).encode()
    load_spec(stream=io.BytesIO(payload))
    return projected


def validate_pod_spec(spec, e, worker_digest, allow_admitted_network_resource=False):
    containers = spec.get("containers", [])
    require(len(containers) == 1 and containers[0].get("name") == "worker" and not spec.get("initContainers") and not spec.get("ephemeralContainers"), "unexpected_pod_containers")
    container = containers[0]
    require(all(not container.get(key) for key in ("lifecycle", "livenessProbe", "readinessProbe", "startupProbe")), "unexpected_container_hook_or_probe")
    require(container.get("image") == e["image"] and container.get("command", [])[:3] == [e["pythonExecutable"], "-u", "-c"], "pod_runtime_mismatch")
    require(len(container.get("command", [])) == 4 and isinstance(container["command"][3], str)
            and len(container["command"][3].encode()) <= 120 * 1024 and not container.get("args")
            and hashlib.sha256(container["command"][3].encode()).hexdigest() == worker_digest, "worker_code_digest_mismatch")
    security, policy = spec.get("securityContext", {}), container.get("securityContext", {})
    require(spec.get("automountServiceAccountToken") is False and not spec.get("hostNetwork") and not spec.get("hostPID")
            and not spec.get("hostIPC") and security.get("runAsNonRoot") is True
            and all(security.get(key) == 65532 for key in ("runAsUser", "runAsGroup", "fsGroup"))
            and security.get("seccompProfile") == {"type": "RuntimeDefault"}
            and all(policy.get(key, security.get(key)) == 65532 for key in ("runAsUser", "runAsGroup"))
            and policy.get("runAsNonRoot", security.get("runAsNonRoot")) is True
            and policy.get("seccompProfile", security.get("seccompProfile")) == {"type": "RuntimeDefault"}
            and policy.get("allowPrivilegeEscalation") is False and policy.get("readOnlyRootFilesystem") is True
            and not policy.get("privileged") and policy.get("capabilities", {}).get("drop") == ["ALL"]
            and not policy.get("capabilities", {}).get("add") and policy.get("procMount", "Default") == "Default"
            and not security.get("supplementalGroups"), "pod_security_mismatch")
    require(spec.get("restartPolicy") == "Never" and container.get("workingDir") == "/tmp", "pod_execution_policy_mismatch")
    observed_resources = container.get("resources")
    require(isinstance(observed_resources, dict), "pod_resource_mismatch")
    compared_resources = copy.deepcopy(observed_resources)
    network_key = "vke.volcengine.com/eni-ip"
    admitted_network = None
    if allow_admitted_network_resource and any(network_key in compared_resources.get(group, {}) for group in ("requests", "limits")):
        require(all(compared_resources.get(group, {}).get(network_key) == "1" for group in ("requests", "limits")), "unapproved_admitted_network_resource")
        for group in ("requests", "limits"):
            compared_resources[group].pop(network_key)
        admitted_network = {"name": network_key, "requests": "1", "limits": "1"}
    require(compared_resources == e["kubernetesResources"], "pod_resource_mismatch")
    require(spec.get("volumes") == [{"name": "scratch", "emptyDir": {"sizeLimit": "8Gi"}}]
            and container.get("volumeMounts") == [{"name": "scratch", "mountPath": "/tmp"}], "pod_storage_mismatch")
    env = container.get("env", [])
    expected_env = {"HOME": "/tmp", "TMPDIR": "/tmp", "XDG_CACHE_HOME": "/tmp/.cache",
        "HF_HOME": "/tmp/.cache/huggingface", "HF_DATASETS_CACHE": "/tmp/.cache/huggingface/datasets",
        "HF_HUB_OFFLINE": "1", "HF_DATASETS_OFFLINE": "1", "PYTHONDONTWRITEBYTECODE": "1",
        "OMP_NUM_THREADS": str(e["spec"]["preparationRuntime"]["cpu"]), "MKL_NUM_THREADS": str(e["spec"]["preparationRuntime"]["cpu"])}
    require(isinstance(env, list) and len(env) == len(expected_env) + 1
            and {item.get("name") for item in env} == {*expected_env, "OPA_INPUT"}
            and all(item.get("value") == expected_env[item["name"]] and not item.get("valueFrom")
                    for item in env if item.get("name") != "OPA_INPUT")
            and not container.get("envFrom"), "pod_environment_mismatch")
    values = [item.get("value") for item in env if item.get("name") == "OPA_INPUT"]
    require(len(values) == 1 and isinstance(values[0], str) and len(values[0].encode()) <= 120 * 1024, "worker_input_unavailable")
    projected = get_only_spec(parse_json(values[0]), e["spec"])
    return projected, admitted_network


def allowed_image_digests(image, explicit_map=None):
    parent = image.rsplit("@sha256:", 1)[-1]
    exact_string(parent, HEX, "invalid_image_digest")
    allowed = {parent}
    if explicit_map is not None:
        exact_string(explicit_map, HEX + "=" + HEX, "invalid_explicit_image_digest_map")
        source, destination = explicit_map.split("=")
        require(source == parent, "image_digest_map_parent_mismatch")
        allowed.add(destination)
    return allowed


def evidence(run, identity, job, pods, image_digest_map=None):
    e = identity["execution"]
    worker, bundle_digest = trusted_worker_source()
    require(e["spec"]["bundleDigest"] == bundle_digest, "local_source_not_frozen_bundle")
    worker_digest = hashlib.sha256(worker).hexdigest()
    allowed_digests = allowed_image_digests(e["image"], image_digest_map)
    meta = job.get("metadata", {})
    require(meta.get("name") == e["externalId"] and meta.get("namespace") == identity["namespace"]
            and meta.get("uid") == e["externalUid"] and meta.get("labels", {}).get("openphysicalai-run") == run["id"]
            and meta.get("annotations", {}).get("openphysicalai-plan") == e["planHash"], "job_ownership_mismatch")
    deadline = e.get("deadlineSeconds")
    require(type(deadline) is int and 5 <= deadline <= 1800 and e["spec"].get("timeoutSeconds") == deadline
            and run["config"]["executor"].get("timeoutSeconds") == deadline, "invalid_frozen_deadline")
    job_spec = job.get("spec", {})
    require(job_spec.get("activeDeadlineSeconds") == deadline and job_spec.get("backoffLimit") == 0
            and job_spec.get("parallelism", 1) == 1 and job_spec.get("completions", 1) == 1
            and job_spec.get("completionMode", "NonIndexed") == "NonIndexed" and not job_spec.get("suspend")
            and job_spec.get("ttlSecondsAfterFinished") == 86400, "job_execution_policy_mismatch")
    template = job_spec.get("template", {})
    require(template.get("metadata", {}).get("labels", {}).get("openphysicalai-run") == run["id"], "job_template_identity_mismatch")
    template_projection, _ = validate_pod_spec(template.get("spec", {}), e, worker_digest)
    owned = [pod for pod in pods.get("items", []) if any(ref.get("kind") == "Job" and ref.get("uid") == meta["uid"]
             and ref.get("name") == meta["name"] for ref in pod.get("metadata", {}).get("ownerReferences", []))]
    require(len(owned) == 1, "exactly_one_owned_pod_required")
    pod = owned[0]
    pod_meta, spec = pod.get("metadata", {}), pod.get("spec", {})
    require(pod_meta.get("namespace") == identity["namespace"] and pod_meta.get("labels", {}).get("openphysicalai-run") == run["id"], "pod_identity_mismatch")
    exact_string(pod_meta.get("name"), ID, "invalid_pod_name")
    exact_string(pod_meta.get("uid"), ID, "invalid_pod_uid")
    projected, admitted_network = validate_pod_spec(spec, e, worker_digest, allow_admitted_network_resource=True)
    require(projected == template_projection, "pod_job_input_mismatch")
    states = [value for value in pod.get("status", {}).get("containerStatuses", []) if value.get("name") == "worker"]
    require(len(states) == 1, "worker_status_unavailable")
    state = states[0]
    image_id = state.get("imageID", "")
    digest = re.search(r"(?:@|://)sha256:([a-f0-9]{64})$", image_id)
    waiting = state.get("state", {}).get("waiting")
    require(digest is not None or not image_id and isinstance(waiting, dict), "runtime_image_digest_unavailable")
    require(digest is None or digest.group(1) in allowed_digests, "runtime_image_digest_mismatch")
    waiting_reason = waiting.get("reason") if isinstance(waiting, dict) else None
    if waiting_reason not in (None, "ErrImagePull", "ImagePullBackOff", "ContainerCreating", "PodInitializing",
                              "CreateContainerConfigError", "CreateContainerError", "ErrImageNeverPull", "RunContainerError"):
        waiting_reason = "Other"
    terminated = state.get("state", {}).get("terminated", {})
    exit_code = terminated.get("exitCode")
    require(exit_code is None or type(exit_code) is int and 0 <= exit_code <= 255, "invalid_exit_code")
    completed = any(item.get("type") == "Complete" and item.get("status") == "True" for item in job.get("status", {}).get("conditions", []))
    result = {"runId": run["id"], "resourceId": run["resourceId"], "job": {"name": meta["name"], "uid": meta["uid"],
        "namespace": identity["namespace"], "planHash": e["planHash"], "completed": completed,
        "activeDeadlineSeconds": deadline, "backoffLimit": 0, "executionPolicyVerified": True},
        "pod": {"name": pod_meta["name"], "uid": pod_meta["uid"], "image": e["image"],
            "runtimeImageDigest": "sha256:" + digest.group(1) if digest else None, "exitCode": exit_code, "waitingReason": waiting_reason,
            "runtimeImageVerified": digest is not None, "explicitImageDigestMap": image_digest_map,
            "workerCodeSha256": worker_digest, "workerCodeVerified": True,
            "securityVerified": True, "effectiveRunAsUser": 65532, "effectiveRunAsGroup": 65532,
            "effectiveRunAsNonRoot": True, "effectiveSeccomp": "RuntimeDefault",
            "requestedResources": e["kubernetesResources"], "observedResources": spec["containers"][0]["resources"],
            "admittedNetworkResource": admitted_network, "scratchSizeLimit": "8Gi"},
        "tlsVerified": True, "kubeconfigCopied": False, "source": "read_only_platform_and_kubernetes_get", "loaderRequested": False}
    return result, projected


def safe_loader_result(value, spec, expected_manifest_sha):
    require(value.get("passed") is True and value.get("runId") == spec["runId"]
            and value.get("preparationFingerprint") == spec["preparationFingerprint"]
            and value.get("splitIsolationVerified") is True, "independent_loader_failed")
    readback = value.get("readback", {})
    require(readback.get("method") == "GET" and readback.get("allArtifactDigestsVerified") is True
            and readback.get("redirectsAllowed") is False, "independent_readback_failed")
    exact_string(readback.get("manifestSha256"), HEX, "invalid_manifest_digest")
    exact_string(expected_manifest_sha, HEX, "missing_verified_manifest_digest")
    require(readback["manifestSha256"] == expected_manifest_sha, "manifest_digest_differs_from_verified_run")
    require(type(readback.get("objects")) is int and 1 <= readback["objects"] <= 59
            and type(readback.get("bytes")) is int and 0 < readback["bytes"] <= 512 * 1024 * 1024, "invalid_readback_bounds")
    loaders = {}
    for name in ("all", "train", "validation", "test"):
        item = value.get("loader", {}).get(name, {})
        require(item.get("passed") is True and item.get("package") == "lerobot" and item.get("version") == "0.4.4"
                and item.get("class") == "LeRobotDataset" and item.get("batchValidated") is True
                and item.get("temporalWindow", {}).get("passed") is True, "independent_loader_failed")
        require(all(type(item.get(key)) is int and 0 < item[key] <= bound for key, bound in (("frames", 30000), ("sampleCount", 24), ("batchSize", 16))), "invalid_loader_counts")
        episodes = item.get("episodes")
        require(isinstance(episodes, list) and 1 <= len(episodes) <= 8 and all(type(n) is int and 0 <= n < 8 for n in episodes), "invalid_loader_episodes")
        loaders[name] = {"passed": True, "package": "lerobot", "version": "0.4.4", "class": "LeRobotDataset",
            "frames": item["frames"], "sampleCount": item["sampleCount"], "batchSize": item["batchSize"],
            "episodes": episodes, "batchValidated": True, "temporalWindowPassed": True}
    return {"passed": True, "verifiedRunManifestMatched": True, "readback": {key: readback[key] for key in ("method", "objects", "bytes", "manifestSha256", "allArtifactDigestsVerified")},
            "loader": loaders, "splitIsolationVerified": True}


def independent_loader(spec, ssh_host, ssh_port, python, verifier, expected_manifest_sha):
    exact_string(expected_manifest_sha, HEX, "missing_verified_manifest_digest")
    for path in (python, verifier):
        exact_string(path, r"/[A-Za-z0-9_./-]{1,511}", "invalid_remote_verifier_path")
        require(".." not in path.split("/"), "invalid_remote_verifier_path")
    command = ssh_base(ssh_host, ssh_port) + ["--", ssh_host, shlex.join([python, verifier, "--spec-stdin"])]
    output = process(command, payload=json.dumps(spec, allow_nan=False).encode(), seconds=1500, limit=128 * 1024, code="remote_loader_failed")
    return safe_loader_result(parse_json(output), spec, expected_manifest_sha)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--api", default="http://127.0.0.1:8080")
    parser.add_argument("--kubeconfig", type=Path, required=True)
    parser.add_argument("--ssh-host", required=True)
    parser.add_argument("--verify-loader", action="store_true")
    parser.add_argument("--image-digest-map", help="Explicitly verified OCI index-to-platform mapping: INDEX_SHA256=PLATFORM_SHA256 (bare lowercase hex)")
    parser.add_argument("--remote-python", default="/opt/workspace/.openphysicalai/runtimes/lerobot-0.4.4/bin/python")
    parser.add_argument("--remote-verifier", default="/opt/workspace/.openphysicalai/runtimes/wheelhouse-lerobot-0.4.4/verify_preparation_run.py")
    args = parser.parse_args()
    run = fetch_run(args.api, args.run_id)
    identity = run_identity(run, args.run_id, args.ssh_host)
    job, pods = get_objects(identity, args.kubeconfig, args.ssh_host)
    result, spec = evidence(run, identity, job, pods, args.image_digest_map)
    if args.verify_loader:
        require(result["job"]["completed"] and result["pod"]["exitCode"] == 0 and run.get("status") == "completed"
                and run["execution"].get("resultValidation", {}).get("passed") is True, "run_not_ready_for_loader")
        result["loaderRequested"] = True
        expected_manifest_sha = run["execution"].get("result", {}).get("preparation", {}).get("objects", {}).get("manifest.json", {}).get("sha256")
        result["independentVerification"] = independent_loader(spec, args.ssh_host, identity["sshPort"], args.remote_python, args.remote_verifier, expected_manifest_sha)
    print(json.dumps(result, allow_nan=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except ReadbackError as error:
        print(json.dumps({"passed": False, "error": str(error)}), file=sys.stderr)
        sys.exit(1)
    except Exception:
        print(json.dumps({"passed": False, "error": "kubernetes_readback_failed"}), file=sys.stderr)
        sys.exit(1)
