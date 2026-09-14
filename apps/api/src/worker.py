"""Bounded, platform-owned worker. Never eval dataset instructions or run user code."""
import json
import os
import platform
import re
import signal
import subprocess
import sys
import time
import hashlib
import math
import importlib.metadata
import urllib.request
import urllib.error
import urllib.parse
from pathlib import Path


HAWOR_CHECK = r'''
import json, pathlib, torch, importlib.util
paths = ["/opt/hawor/app/weights/hawor/checkpoints/hawor.ckpt", "/opt/hawor/app/weights/hawor/checkpoints/infiller.pt", "/opt/hawor/app/_DATA/data/mano/MANO_RIGHT.pkl", "/opt/hawor/app/_DATA/data_left/mano_left/MANO_LEFT.pkl", "/opt/hawor/bin/hawor-native-env"]
files = {p: pathlib.Path(p).is_file() and pathlib.Path(p).stat().st_size > 0 for p in paths}
modules = {n: importlib.util.find_spec(n) is not None for n in ["cv2", "numpy", "smplx", "pytorch3d", "boto3"]}
cuda = torch.cuda.is_available()
if cuda:
    torch.ones(1, device="cuda").cpu()
result = {"schema":"openphysicalai.hawor-runtime/v1", "torch":torch.__version__, "cudaAvailable":cuda, "gpuName":torch.cuda.get_device_name(0) if cuda else None, "files":files, "modules":modules, "weightsLoaded":False, "inferenceExecuted":False}
result["readyForModelValidation"] = cuda and all(files.values()) and all(modules.values())
print("OPA_HAWOR_RUNTIME=" + json.dumps(result), flush=True)
'''


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def check_dataset_access(spec):
    """Only four platform-issued short-lived URLs; never return URLs or HTTP error bodies."""
    grant = spec.get("objectGrant", {})
    if not all(isinstance(grant.get(k), str) and grant[k].startswith(("https://", "http://"))
               for k in ("readUrl", "putUrl", "getUrl", "deleteUrl")):
        raise ValueError("missing scoped object grants")
    opener = urllib.request.build_opener(NoRedirect())

    def request(key, method="GET", data=None, headers=None, limit=1024):
        req = urllib.request.Request(grant[key], data=data, headers=headers or {}, method=method)
        try:
            with opener.open(req, timeout=15) as response:
                content = response.read(limit + 1)
                if len(content) > limit:
                    return 0, b""
                return response.status, content
        except urllib.error.HTTPError as error:
            return error.code, b""
        except Exception:
            return 0, b""

    payload = ("OpenPhysicalAI access probe " + spec["runId"]).encode("utf-8")
    status, content = request("readUrl", headers={"Range": "bytes=0-31"}, limit=32)
    read = status == 206 and bool(content)
    put_status, get_status, cleaned, matches = 0, 0, False, False
    try:
        if read:
            put_status, _ = request("putUrl", "PUT", data=payload)
            if 200 <= put_status < 300:
                get_status, returned = request("getUrl", limit=len(payload))
                matches = get_status == 200 and returned == payload
    finally:
        # Even a timed-out PUT may have committed. Delete only this run's probe key.
        if read:
            delete_status, _ = request("deleteUrl", "DELETE")
            cleaned = 200 <= delete_status < 300 or delete_status == 404
    return {"schema": "openphysicalai.dataset-access/v1", "scope": "execution_resource",
            "sourceKey": spec.get("accessBinding", {}).get("sourceKey"),
            "readHttpStatus": status, "bytesRead": len(content),
            "headerSha256": hashlib.sha256(content).hexdigest() if read else None,
            "inputReadVerified": read, "outputWriteVerified": matches,
            "putHttpStatus": put_status, "getHttpStatus": get_status,
            "probeObjectRemoved": cleaned, "fullVideoRead": False,
            "passed": read and matches and cleaned}


def check_hawor_runtime(spec):
    image = spec.get("runtimeImage", "")
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._:/-]*@sha256:[a-fA-F0-9]{64}", image):
        raise ValueError("HaWoR image must be pinned by the platform")
    run_id = spec["runId"]
    if not re.fullmatch(r"run-[a-zA-Z0-9-]+", run_id):
        raise ValueError("invalid run ID")
    name = "opa-check-" + run_id
    # No pulls, mounts, credentials, or user-provided commands. Check existing authorized image only.
    command = ["docker", "run", "--rm", "--pull=never", "--name", name,
               "--network", "none", "--read-only", "--tmpfs", "/tmp:rw,nosuid,nodev,noexec,size=128m,mode=1777",
               "--gpus", "device=0", "--cpus", "2", "--memory", "4g",
               "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--user", "65532:65532",
               "--entrypoint", "/opt/hawor/venv/bin/python", image, "-c", HAWOR_CHECK]
    def interrupted(signum, frame):
        raise SystemExit(128 + signum)
    previous_handler = signal.signal(signal.SIGTERM, interrupted)
    try:
        completed = subprocess.run(command, capture_output=True, text=True, timeout=80)
        if completed.returncode:
            raise ValueError("HaWoR runtime check failed: " + completed.stderr[-1800:])
        lines = [line[len("OPA_HAWOR_RUNTIME="):] for line in completed.stdout.splitlines() if line.startswith("OPA_HAWOR_RUNTIME=")]
        if len(lines) != 1:
            raise ValueError("missing unique HaWoR runtime report")
        report = json.loads(lines[0])
        if report.get("schema") != "openphysicalai.hawor-runtime/v1" or report.get("inferenceExecuted") is not False:
            raise ValueError("invalid HaWoR runtime report")
        return report
    finally:
        # Only this run's deterministic diagnostic container; no user's existing container is touched.
        try:
            subprocess.run(["docker", "rm", "--force", name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
        finally:
            signal.signal(signal.SIGTERM, previous_handler)


def check_simulation(spec):
    """Fixed offline primitive scene. Never load user assets, scripts, policies or plugins."""
    runtime = spec["simulationRuntime"]
    engine = runtime["engineId"]
    backend = runtime["backend"]
    packages = {"mujoco": "mujoco", "genesis": "genesis-world", "isaac-sim": "isaacsim"}
    if engine not in packages or backend not in ("cpu", "cuda"):
        raise ValueError("unsupported simulation engine or backend")
    if engine != "genesis" and backend != "cpu":
        raise ValueError("this adapter only supports CPU physics")
    version = isaac_version() if engine == "isaac-sim" else importlib.metadata.version(packages[engine])
    if version != runtime["engineVersion"]:
        raise ValueError("simulation package version mismatch: configured " + runtime["engineVersion"] + ", installed " + version)
    steps, dt = 120, 1.0 / 120.0
    initial = [0.0, 0.0, 1.0]
    observed_time = None
    if engine == "mujoco":
        import mujoco
        model = mujoco.MjModel.from_xml_string('''<mujoco><option timestep="0.008333333333333333" gravity="0 0 -9.81"/>
          <worldbody><geom type="plane" size="5 5 .1"/><body pos="0 0 1"><freejoint/>
          <geom type="box" size=".1 .1 .1" mass="1"/></body></worldbody></mujoco>''')
        data = mujoco.MjData(model)
        initial = data.qpos[:3].tolist()
        for _ in range(steps):
            mujoco.mj_step(model, data)
        final = data.qpos[:3].tolist()
        observed_time = float(data.time)
    elif engine == "genesis":
        import genesis as gs
        if backend == "cuda":
            import torch
            if not torch.cuda.is_available():
                raise ValueError("CUDA requested but unavailable; no silent CPU fallback")
        gs.init(backend=gs.cuda if backend == "cuda" else gs.cpu, seed=0, logging_level="warning")
        try:
            if gs.backend != (gs.cuda if backend == "cuda" else gs.cpu):
                raise ValueError("Genesis selected a different backend; no silent fallback")
            scene = gs.Scene(show_viewer=False, sim_options=gs.options.SimOptions(dt=dt, gravity=(0, 0, -9.81)))
            scene.add_entity(gs.morphs.Plane())
            cube = scene.add_entity(gs.morphs.Box(pos=(0, 0, 1), size=(.2, .2, .2)))
            scene.build()
            initial = cube.get_pos().detach().cpu().numpy().reshape(-1).tolist()
            for _ in range(steps):
                scene.step()
            final = cube.get_pos().detach().cpu().numpy().reshape(-1).tolist()
        finally:
            gs.destroy()
    else:
        # Omniverse imports must follow SimulationApp startup. No EULA auto-acceptance.
        from isaacsim import SimulationApp
        global _ISAAC_CAPTURE_APP
        _ISAAC_CAPTURE_APP = SimulationApp({"headless": True})
        from isaacsim.core.api import World
        from isaacsim.core.api.objects import DynamicCuboid, FixedCuboid
        import numpy as np
        world = World(stage_units_in_meters=1.0, physics_dt=dt, rendering_dt=dt, device="cpu")
        world.scene.add(FixedCuboid(prim_path="/World/floor", name="floor", position=np.array([0, 0, -.05]), scale=np.array([10, 10, .1]), size=1.0))
        cube = world.scene.add(DynamicCuboid(prim_path="/World/cube", name="cube", position=np.array(initial), scale=np.array([.2, .2, .2]), size=1.0, mass=1.0))
        world.reset()
        initial = cube.get_world_pose()[0].tolist()
        for _ in range(steps):
            world.step(render=False)
        final = cube.get_world_pose()[0].tolist()
        observed_time = float(world.current_time)
        # Like capture, defer Kit shutdown until the entry point wrote OPA_RESULT.
    finite = len(initial) == len(final) == 3 and all(math.isfinite(x) for x in initial + final)
    passed = finite and abs(initial[2] - 1.0) < .01 and .02 < final[2] < .25
    if observed_time is not None and abs(observed_time - steps * dt) > .02:
        passed = False
    return {"schema": "openphysicalai.simulation-smoke/v1", "engineId": engine, "engineVersion": version,
            "runtimeId": runtime["id"], "runtimeFingerprint": spec["runtimeFingerprint"], "backend": backend,
            "scope": "headless_physics_smoke", "scene": "builtin_falling_cube", "steps": steps,
            "timeStepSeconds": dt, "simulatedSeconds": steps * dt, "observedSimulatedSeconds": observed_time,
            "initialPosition": initial, "finalPosition": final, "finiteState": finite, "passed": passed,
            "renderingVerified": False, "datasetGenerated": False, "policyExecuted": False}


def execute(spec):
    operator = spec.get("operator", {})
    if operator.get("id") != spec.get("task") or operator.get("version") != "1":
        raise ValueError("missing matching platform operator contract")
    delay = spec.get("delaySeconds", 0)
    if type(delay) is not int or not 0 <= delay <= 30:
        raise ValueError("delaySeconds outside 0..30")
    print("OpenPhysicalAI worker started", flush=True)
    time.sleep(delay)
    result = {
        "schema": "openphysicalai.execution-result/v1",
        "runId": spec["runId"],
        "task": spec["task"],
        "datasetId": spec.get("dataset", {}).get("id"),
        "datasetVersion": spec.get("dataset", {}).get("version"),
        "datasetRead": False,
        "inferenceExecuted": False,
        "operatorVersion": operator["version"],
        "bundleDigest": spec.get("bundleDigest"),
        "python": platform.python_version(),
        "system": platform.system(),
        "cpuCount": os.cpu_count(),
    }
    if spec["task"] == "lerobot-prepare":
        result["preparation"] = execute_preparation(spec)
        result["datasetRead"] = True
    elif spec["task"] == "indoor-driving-capture":
        result["capture"] = execute_capture(spec)
    elif spec["task"] == "isaac-humanoid-capture":
        result["capture"] = execute_humanoid(spec)
        result["inferenceExecuted"] = True
    elif spec["task"] == "simulation-smoke":
        result["simulation"] = check_simulation(spec)
        if not result["simulation"]["passed"]:
            print("OPA_RESULT=" + json.dumps(result, ensure_ascii=False, allow_nan=False), flush=True)
            raise ValueError("simulation smoke failed physical sanity checks")
    elif spec["task"] == "dataset-inspect":
        source = spec["dataset"].get("sourceUri", "")
        # The execution host owns this path; never reinterpret s3:// as a local path.
        if source.startswith("file://"):
            uri = urllib.parse.urlsplit(source)
            if uri.netloc:
                raise ValueError("remote file authority is not supported")
            source = urllib.parse.unquote(uri.path)
        if not source.startswith("/"):
            raise ValueError("dataset-inspect currently requires a local absolute path on the execution resource; object-storage access must be bound separately")
        path = Path(source)
        if not path.exists():
            raise ValueError("dataset source does not exist on this resource")
        entries = []
        if path.is_dir():
            # No recursive scan, file content read, or full-dataset enumeration.
            for child in path.iterdir():
                entries.append({"name": child.name, "directory": child.is_dir()})
                if len(entries) == 100:
                    break
        else:
            entries.append({"name": path.name, "bytes": path.stat().st_size})
        result.update(datasetRead=True, entries=entries, listingLimit=100,
                      completeListing=False, inspection="bounded_directory_listing")
    elif spec["task"] == "hawor-runtime-check":
        result["haworRuntime"] = check_hawor_runtime(spec)
        result["inferenceExecuted"] = False
    elif spec["task"] == "dataset-access-check":
        result["dataAccess"] = check_dataset_access(spec)
        result["datasetRead"] = result["dataAccess"]["inputReadVerified"]
        result["inferenceExecuted"] = False
        if not result["dataAccess"]["passed"]:
            print("OPA_RESULT=" + json.dumps(result, ensure_ascii=False), flush=True)
            raise ValueError("execution resource data access check did not pass; inspect sanitized dataAccess report")
    elif spec["task"] != "runtime-check":
        raise ValueError("unsupported task")
    print("OPA_RESULT=" + json.dumps(result, ensure_ascii=False), flush=True)
    return result


if __name__ == "__main__":
    try:
        execute(json.loads(os.environ["OPA_INPUT"]))
    except Exception as error:
        print("Worker failed: " + str(error), flush=True)
        if globals().get("_ISAAC_CAPTURE_APP") is not None:
            # This isolated worker owns the Kit process. Preserve the failure
            # code instead of letting Kit fast-shutdown mask it as exit(0).
            os._exit(1)
        sys.exit(1)
    if globals().get("_ISAAC_CAPTURE_APP") is not None:
        _ISAAC_CAPTURE_APP.close()
