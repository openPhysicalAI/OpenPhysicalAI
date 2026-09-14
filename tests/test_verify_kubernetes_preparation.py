"""No cluster/SSH calls: verify ownership, redaction, read-only commands and bounds."""
import copy
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_kubernetes_preparation as verifier


def fixture():
    worker_source, bundle_digest = verifier.trusted_worker_source()
    image = "registry.example/opa/lerobot@sha256:" + "a" * 64
    runtime = {"pythonExecutable": "/usr/local/bin/python3", "containerImage": image, "cpu": 2, "memoryGiB": 8}
    spec = {"runId": "run-test", "task": "lerobot-prepare", "timeoutSeconds": 1800, "preparationFingerprint": "b" * 64, "bundleDigest": bundle_digest,
        "operator": {"id": "lerobot-prepare", "version": "1", "resultContract": "lerobot_preparation"},
        "preparationRuntime": runtime,
        "preparation": {"schema": "openphysicalai.lerobot-preparation/v1", "runtime": {"configuration": runtime},
            "outputFiles": ["manifest.json"], "recipe": {"episodeIndices": [10, 11, 12, 13]},
            "source": {"datasetId": "source", "version": "v1", "objects": {"meta/info.json": {"etag": "original"}}}}}
    resources = {"requests": {"cpu": "2", "memory": "8Gi", "ephemeral-storage": "1Gi"},
                 "limits": {"cpu": "2", "memory": "8Gi", "ephemeral-storage": "8Gi"}}
    execution = {"driver": "kubernetes", "task": "lerobot-prepare", "deadlineSeconds": 1800, "externalId": "opa-run-test", "externalUid": "job-uid",
        "planHash": "d" * 64, "namespace": "opa", "image": image, "pythonExecutable": "/usr/local/bin/python3", "spec": spec,
        "kubernetesResources": resources, "resultValidation": {"passed": True},
        "resourceSnapshot": {"id": "resource-k8s", "resourceType": "kubernetes_cluster",
            "connection": {"namespace": "opa", "sshGatewayResourceId": "resource-gateway", "context": "chosen", "apiServer": "https://api.example:6443"}},
        "gatewaySnapshot": {"id": "resource-gateway", "resourceType": "ssh_machine", "connection": {"host": "gateway.example", "username": "fixture-user", "port": 22}}}
    run = {"id": "run-test", "resourceId": "resource-k8s", "status": "completed", "execution": execution,
        "config": {"executor": {"task": "lerobot-prepare", "timeoutSeconds": 1800}, "preparationRuntime": runtime}}
    actual = copy.deepcopy(spec)
    actual["preparation"]["source"]["objects"]["meta/info.json"]["readUrl"] = "https://object.example/source?source-secret=read"
    actual["preparation"]["output"] = {"grants": {"manifest.json": {
        "getUrl": "https://object.example/manifest.json?get-secret=read", "putUrl": "https://object.example/manifest.json?put-secret=write"}}}
    job = {"metadata": {"name": "opa-run-test", "namespace": "opa", "uid": "job-uid", "labels": {"openphysicalai-run": "run-test"},
        "annotations": {"openphysicalai-plan": "d" * 64}}, "status": {"conditions": [{"type": "Complete", "status": "True"}]}}
    pod = {"metadata": {"name": "opa-run-test-x", "namespace": "opa", "uid": "pod-uid", "labels": {"openphysicalai-run": "run-test"},
        "ownerReferences": [{"kind": "Job", "uid": "job-uid", "name": "opa-run-test"}]},
        "spec": {"restartPolicy": "Never", "automountServiceAccountToken": False, "securityContext": {"runAsNonRoot": True, "runAsUser": 65532,
            "runAsGroup": 65532, "fsGroup": 65532, "seccompProfile": {"type": "RuntimeDefault"}},
            "volumes": [{"name": "scratch", "emptyDir": {"sizeLimit": "8Gi"}}],
            "containers": [{"name": "worker", "image": image, "workingDir": "/tmp", "command": ["/usr/local/bin/python3", "-u", "-c", worker_source.decode()],
                "resources": resources, "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True,
                    "capabilities": {"drop": ["ALL"]}}, "volumeMounts": [{"name": "scratch", "mountPath": "/tmp"}],
                "env": [{"name": "OPA_INPUT", "value": json.dumps(actual)}] + [
                    {"name": name, "value": value} for name, value in {"HOME": "/tmp", "TMPDIR": "/tmp", "XDG_CACHE_HOME": "/tmp/.cache",
                        "HF_HOME": "/tmp/.cache/huggingface", "HF_DATASETS_CACHE": "/tmp/.cache/huggingface/datasets",
                        "HF_HUB_OFFLINE": "1", "HF_DATASETS_OFFLINE": "1", "PYTHONDONTWRITEBYTECODE": "1",
                        "OMP_NUM_THREADS": "2", "MKL_NUM_THREADS": "2"}.items()]}]},
        "status": {"containerStatuses": [{"name": "worker", "imageID": "containerd://sha256:" + "a" * 64,
            "state": {"terminated": {"exitCode": 0, "message": "never-print-secret"}}}]}}
    job["spec"] = {"activeDeadlineSeconds": 1800, "backoffLimit": 0, "ttlSecondsAfterFinished": 86400,
                   "template": {"metadata": {"labels": {"openphysicalai-run": "run-test"}}, "spec": copy.deepcopy(pod["spec"])}}
    return run, job, {"items": [pod]}, actual


class IdentityTest(unittest.TestCase):
    def test_default_gateway_auth_mirrors_absent_env_path_fallback_only(self):
        with mock.patch.dict(verifier.os.environ, {}, clear=True):
            for reference in (None, "", "ssh-config://default", "env://DEV_MACHINE", "env://dev-machine"):
                gateway = {"credentialRef": reference, "connection": {"authMethod": "private_key"}}
                verifier.require_default_gateway_auth(gateway)
            verifier.require_default_gateway_auth({"connection": {"authMethod": "ssh_config"}})
            run, _, _, _ = fixture()
            run["execution"]["gatewaySnapshot"]["credentialRef"] = "env://DEV_MACHINE"
            verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
            for reference in ("file:///never-print-secret", "ssh-agent://default", "env://../DEV", "env://", "env://A/B"):
                with self.assertRaisesRegex(verifier.ReadbackError, "gateway_requires_default_local_ssh_auth") as caught:
                    verifier.require_default_gateway_auth({"credentialRef": reference})
                self.assertNotIn("secret", str(caught.exception))
            with self.assertRaises(verifier.ReadbackError):
                verifier.require_default_gateway_auth({"connection": {"authMethod": "ssh_agent"}})
        for value in ("/never-print-secret", ""):
            with mock.patch.dict(verifier.os.environ, {"DEV_MACHINE_PRIVATE_KEY_PATH": value}):
                with self.assertRaisesRegex(verifier.ReadbackError, "gateway_requires_default_local_ssh_auth") as caught:
                    verifier.require_default_gateway_auth({"credentialRef": "env://DEV_MACHINE"})
                self.assertNotIn("secret", str(caught.exception))

    def test_identity_frozen_resource_gateway_and_digest(self):
        run, _, _, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        self.assertEqual(identity["namespace"], "opa")
        changes = [lambda v: v.update(resourceId="other"), lambda v: v["execution"].update(externalId="another-job"),
            lambda v: v["execution"].update(externalUid=None), lambda v: v["execution"].update(image="registry/image:latest"),
            lambda v: v["execution"]["gatewaySnapshot"]["connection"].update(host="different-host"),
            lambda v: v["execution"]["kubernetesResources"]["limits"].update(secret="never-print-secret")]
        for change in changes:
            invalid = copy.deepcopy(run); change(invalid)
            with self.assertRaises(verifier.ReadbackError): verifier.run_identity(invalid, "run-test", "fixture-user@gateway.example")
        with self.assertRaisesRegex(verifier.ReadbackError, "gateway_host_mismatch"):
            verifier.run_identity(run, "run-test", "root@wrong")

    def test_tls_preserves_identity_and_rejects_bypasses(self):
        self.assertEqual(verifier.tls_target({"server": "https://api.example:6443"}), ("api.example", 6443, "api.example"))
        self.assertEqual(verifier.tls_target({"server": "https://10.0.0.1", "tls-server-name": "api.example"})[2], "api.example")
        for cluster in ({"server": "http://api.example"}, {"server": "https://api.example", "insecure-skip-tls-verify": True},
            {"server": "https://api.example", "proxy-url": "https://proxy"}, {"server": "https://user:secret@api.example"},
            {"server": "https://api.example/path"}, {"server": "https://api.example?token=secret"}):
            with self.assertRaises(verifier.ReadbackError): verifier.tls_target(cluster)

    def test_job_pod_ownership_and_security_fail_closed(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        mutations = [lambda j, p: j["metadata"].update(uid="replacement"),
            lambda j, p: j["metadata"]["annotations"].update({"openphysicalai-plan": "f" * 64}),
            lambda j, p: p["items"][0]["metadata"]["ownerReferences"][0].update(uid="foreign"),
            lambda j, p: p["items"].append(copy.deepcopy(p["items"][0])),
            lambda j, p: p["items"][0]["spec"].update(automountServiceAccountToken=True),
            lambda j, p: p["items"][0]["spec"].update(hostNetwork=True),
            lambda j, p: p["items"][0]["spec"]["securityContext"].update(runAsUser=0),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(privileged=True),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(readOnlyRootFilesystem=False),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(runAsUser=0),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(runAsGroup=0),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(runAsNonRoot=False),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["securityContext"].update(seccompProfile={"type": "Unconfined"}),
            lambda j, p: p["items"][0]["spec"].update(volumes=[{"hostPath": {"path": "/"}}])]
        for mutate in mutations:
            altered_job, altered_pods = copy.deepcopy(job), copy.deepcopy(pods)
            mutate(altered_job, altered_pods)
            with self.assertRaises(verifier.ReadbackError): verifier.evidence(run, identity, altered_job, altered_pods)

    def test_effective_container_security_can_only_restate_safe_pod_defaults(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        for spec in (job["spec"]["template"]["spec"], pods["items"][0]["spec"]):
            spec["containers"][0]["securityContext"].update(runAsUser=65532, runAsGroup=65532,
                runAsNonRoot=True, seccompProfile={"type": "RuntimeDefault"})
        report, _ = verifier.evidence(run, identity, job, pods)
        self.assertTrue(report["pod"]["securityVerified"])
        self.assertEqual(report["pod"]["effectiveRunAsUser"], 65532)
        self.assertEqual(report["pod"]["effectiveSeccomp"], "RuntimeDefault")

    def test_frozen_worker_job_policy_and_environment_are_verified(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        mutations = [
            lambda j, p: p["items"][0]["spec"]["containers"][0]["command"].__setitem__(3, "print('replacement worker')"),
            lambda j, p: j["spec"]["template"]["spec"]["containers"][0]["command"].__setitem__(3, "print('replacement worker')"),
            lambda j, p: p["items"][0]["spec"]["containers"][0].update(args=["unexpected"]),
            lambda j, p: j["spec"].update(activeDeadlineSeconds=86400),
            lambda j, p: j["spec"].update(backoffLimit=100),
            lambda j, p: j["spec"].update(parallelism=2),
            lambda j, p: j["spec"].update(completions=2),
            lambda j, p: p["items"][0]["spec"].update(restartPolicy="Always"),
            lambda j, p: p["items"][0]["spec"]["containers"][0]["env"].append({"name": "PYTHONPATH", "value": "/tmp/malicious"}),
        ]
        for mutate in mutations:
            altered_job, altered_pods = copy.deepcopy(job), copy.deepcopy(pods)
            mutate(altered_job, altered_pods)
            with self.assertRaises(verifier.ReadbackError): verifier.evidence(run, identity, altered_job, altered_pods)
        run["execution"]["spec"]["bundleDigest"] = "f" * 64
        with self.assertRaisesRegex(verifier.ReadbackError, "local_source_not_frozen_bundle"):
            verifier.evidence(run, identity, job, pods)

    def test_image_digest_must_match_frozen_image_or_explicit_parent_child_mapping(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        pods["items"][0]["status"]["containerStatuses"][0]["imageID"] = "containerd://sha256:" + "e" * 64
        with self.assertRaisesRegex(verifier.ReadbackError, "runtime_image_digest_mismatch"):
            verifier.evidence(run, identity, job, pods)
        mapping = "a" * 64 + "=" + "e" * 64
        report, _ = verifier.evidence(run, identity, job, pods, mapping)
        self.assertTrue(report["pod"]["runtimeImageVerified"])
        self.assertEqual(report["pod"]["explicitImageDigestMap"], mapping)
        for invalid in ("b" * 64 + "=" + "e" * 64, "e" * 64, "https://registry?secret=never-print"):
            with self.assertRaises(verifier.ReadbackError): verifier.evidence(run, identity, job, pods, invalid)

    def test_job_and_pod_cannot_add_executable_hooks_or_probes(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        for target in ("job", "pod"):
            for field, value in (("lifecycle", {"postStart": {"exec": {"command": ["sh", "-c", "true"]}}}),
                                 ("livenessProbe", {"exec": {"command": ["sh", "-c", "true"]}}),
                                 ("readinessProbe", {"exec": {"command": ["sh", "-c", "true"]}}),
                                 ("startupProbe", {"httpGet": {"path": "/", "port": 80}})):
                altered_job, altered_pods = copy.deepcopy(job), copy.deepcopy(pods)
                spec = altered_job["spec"]["template"]["spec"] if target == "job" else altered_pods["items"][0]["spec"]
                spec["containers"][0][field] = value
                with self.assertRaisesRegex(verifier.ReadbackError, "unexpected_container_hook_or_probe"):
                    verifier.evidence(run, identity, altered_job, altered_pods)

    def test_only_exact_one_vke_eni_may_be_added_to_actual_pod_resources(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        original = copy.deepcopy(pods["items"][0]["spec"]["containers"][0]["resources"])
        # Do not mutate the shared fixture's frozen execution resources.
        actual = copy.deepcopy(original)
        for group in ("requests", "limits"):
            actual[group]["vke.volcengine.com/eni-ip"] = "1"
        pods["items"][0]["spec"]["containers"][0]["resources"] = actual
        report, _ = verifier.evidence(run, identity, job, pods)
        self.assertEqual(report["pod"]["requestedResources"], original)
        self.assertEqual(report["pod"]["observedResources"], actual)
        self.assertEqual(report["pod"]["admittedNetworkResource"], {"name": "vke.volcengine.com/eni-ip", "requests": "1", "limits": "1"})
        changes = [lambda r: r["limits"].update({"vke.volcengine.com/eni-ip": "2"}),
                   lambda r: r["requests"].pop("vke.volcengine.com/eni-ip"),
                   lambda r: r["limits"].update({"nvidia.com/gpu": "1"}),
                   lambda r: r["limits"].update(cpu="3"),
                   lambda r: r["requests"].update(memory="9Gi"),
                   lambda r: r["limits"].update({"other.network/resource": "1"})]
        for change in changes:
            invalid = copy.deepcopy(pods)
            change(invalid["items"][0]["spec"]["containers"][0]["resources"])
            with self.assertRaises(verifier.ReadbackError): verifier.evidence(run, identity, job, invalid)
        job["spec"]["template"]["spec"]["containers"][0]["resources"] = copy.deepcopy(actual)
        with self.assertRaisesRegex(verifier.ReadbackError, "pod_resource_mismatch"):
            verifier.evidence(run, identity, job, pods)

    def test_evidence_redacts_env_and_projection_contains_only_output_get(self):
        run, job, pods, actual = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        report, projected = verifier.evidence(run, identity, job, pods)
        encoded = json.dumps(report)
        for forbidden in ("secret", "OPA_INPUT", "getUrl", "putUrl", "readUrl", "env", "trusted fixture"):
            self.assertNotIn(forbidden, encoded)
        serialized = json.dumps(projected)
        self.assertIn("get-secret", serialized)
        for forbidden in ("source-secret", "put-secret", "putUrl", "readUrl", "objects", "containerImage"):
            self.assertNotIn(forbidden, serialized)
        self.assertEqual(projected["preparation"]["source"], {"datasetId": "source", "version": "v1"})
        actual["preparation"]["recipe"]["episodeIndices"] = [1, 2, 3]
        with self.assertRaisesRegex(verifier.ReadbackError, "worker_input_snapshot_mismatch"):
            verifier.get_only_spec(actual, run["execution"]["spec"])

    def test_get_commands_are_read_only_exact_run_scoped_and_no_credentials_copied(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        view = {"clusters": [{"cluster": {"server": "https://api.example:6443"}}], "users": [{"user": {"token": "REDACTED"}}]}
        calls = []
        def output(command, **kwargs):
            calls.append(command)
            return json.dumps([view, job, pods][len(calls) - 1]).encode()
        @verifier.contextlib.contextmanager
        def gateway(*args):
            self.assertEqual(args, ("fixture-user@gateway.example", 22, "api.example", 6443))
            yield "https://127.0.0.1:43210"
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "kubeconfig"
            path.write_text("local-only-test-file")
            with mock.patch.object(verifier, "process", side_effect=output), mock.patch.object(verifier, "tunnel", gateway):
                self.assertEqual(verifier.get_objects(identity, path, "fixture-user@gateway.example"), (job, pods))
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0][-5:], ["config", "view", "--minify", "-o", "json"])
        self.assertEqual(calls[1][-5:], ["get", "job", "opa-run-test", "-o", "json"])
        self.assertEqual(calls[2][-6:], ["get", "pods", "-l", "job-name=opa-run-test", "-o", "json"])
        for command in calls[1:]:
            self.assertIn("--tls-server-name", command)
            self.assertIn("api.example", command)
            self.assertNotIn("--insecure-skip-tls-verify", command)
            self.assertNotIn("create", command)
            self.assertNotIn("exec", command)

    def test_pending_image_pull_reports_only_reason_not_registry_error(self):
        run, job, pods, _ = fixture()
        identity = verifier.run_identity(run, "run-test", "fixture-user@gateway.example")
        job["status"] = {}
        status = pods["items"][0]["status"]["containerStatuses"][0]
        status.update(imageID="", state={"waiting": {"reason": "ErrImagePull", "message": "signed-url=never-print-secret"}})
        report, _ = verifier.evidence(run, identity, job, pods)
        self.assertEqual(report["pod"]["waitingReason"], "ErrImagePull")
        self.assertIsNone(report["pod"]["runtimeImageDigest"])
        self.assertIsNone(report["pod"]["exitCode"])
        self.assertFalse(report["job"]["completed"])
        self.assertNotIn("secret", json.dumps(report))
        status["state"]["waiting"]["reason"] = "signed-url=never-print-secret"
        report, _ = verifier.evidence(run, identity, job, pods)
        self.assertEqual(report["pod"]["waitingReason"], "Other")

    def test_loader_projection_ignores_arbitrary_output_and_rejects_unverified(self):
        run, _, _, actual = fixture()
        projected = verifier.get_only_spec(actual, run["execution"]["spec"])
        value = {"passed": True, "runId": "run-test", "preparationFingerprint": "b" * 64,
            "splitIsolationVerified": True, "secret": "never-print-secret",
            "readback": {"method": "GET", "allArtifactDigestsVerified": True, "redirectsAllowed": False,
                         "manifestSha256": "a" * 64, "objects": 28, "bytes": 10000, "getUrl": "never-print-secret"},
            "loader": {name: {"passed": True, "package": "lerobot", "version": "0.4.4", "class": "LeRobotDataset",
                "batchValidated": True, "temporalWindow": {"passed": True}, "frames": 100, "sampleCount": 3,
                "batchSize": 2, "episodes": [0], "unexpected": "never-print-secret"} for name in ("all", "train", "validation", "test")}}
        report = verifier.safe_loader_result(value, projected, "a" * 64)
        self.assertNotIn("secret", json.dumps(report))
        self.assertTrue(report["verifiedRunManifestMatched"])
        with self.assertRaisesRegex(verifier.ReadbackError, "manifest_digest_differs_from_verified_run"):
            verifier.safe_loader_result(value, projected, "b" * 64)
        with self.assertRaisesRegex(verifier.ReadbackError, "missing_verified_manifest_digest"):
            verifier.safe_loader_result(value, projected, None)
        value["loader"]["all"]["version"] = "never-print-secret"
        with self.assertRaisesRegex(verifier.ReadbackError, "independent_loader_failed"):
            verifier.safe_loader_result(value, projected, "a" * 64)


class ProcessTest(unittest.TestCase):
    def test_bounded_stdio_and_stable_errors(self):
        value = verifier.process([sys.executable, "-c", "import sys;sys.stdout.buffer.write(sys.stdin.buffer.read())"], b"stdin-only", limit=100)
        self.assertEqual(value, b"stdin-only")
        with self.assertRaisesRegex(verifier.ReadbackError, "command_output_size_limit"):
            verifier.process([sys.executable, "-c", "print('x'*2000)"], limit=100)
        with self.assertRaisesRegex(verifier.ReadbackError, "command_failed") as caught:
            verifier.process([sys.executable, "-c", "import sys;sys.stderr.write('never-print-secret');sys.exit(1)"])
        self.assertNotIn("secret", str(caught.exception))

    def test_remote_command_is_get_only_stdin_not_argv_or_file(self):
        run, _, _, actual = fixture()
        projected = verifier.get_only_spec(actual, run["execution"]["spec"])
        with mock.patch.object(verifier, "process", return_value=b'{}') as command, \
             mock.patch.object(verifier, "safe_loader_result", return_value={"passed": True}):
            verifier.independent_loader(projected, "fixture-user@gateway.example", 22, "/safe/bin/python", "/safe/verify.py", "a" * 64)
        args, kwargs = command.call_args
        self.assertEqual(args[0][-2:], ["fixture-user@gateway.example", "/safe/bin/python /safe/verify.py --spec-stdin"])
        self.assertNotIn("secret", " ".join(args[0]))
        self.assertEqual(json.loads(kwargs["payload"]), projected)
        with self.assertRaises(verifier.ReadbackError):
            verifier.independent_loader(projected, "fixture-user@gateway.example", 22, "/safe/python;bad", "/safe/verify.py", "a" * 64)


if __name__ == "__main__":
    unittest.main()
