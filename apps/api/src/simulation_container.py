"""Fixed Docker launch profile for SSH simulation; never accepts shell options from a task."""
import json
import re
import subprocess


def command(spec, root):
    rt = spec["simulationRuntime"]
    image = rt["containerImage"]
    if not re.fullmatch(r"(?:[a-zA-Z0-9][a-zA-Z0-9./:_-]*@)?sha256:[a-fA-F0-9]{64}", image):
        raise ValueError("immutable container image required")
    if not re.fullmatch(r"run-[a-zA-Z0-9-]+", spec["runId"]):
        raise ValueError("invalid run identity")
    for key, maximum in [("cpu",64),("memoryGiB",256),("gpuCount",1)]:
        if type(rt[key]) is not int or not (0 if key == "gpuCount" else 1) <= rt[key] <= maximum:
            raise ValueError("invalid container resource limit")
    executable = rt["pythonExecutable"]
    if not re.fullmatch(r"/[a-zA-Z0-9/_.-]+",executable) or ".." in executable.split("/"):
        raise ValueError("invalid executable")
    worker = root / "worker.py"
    # Parent remains mode 0700. Only this file is mounted, never input.json or host credentials.
    worker.chmod(0o444)
    args = ["docker","run","--rm","--pull=never","--name","opa-"+spec["runId"],
            "--cidfile",str(root/"container.cid"),"--label","openphysicalai-run="+spec["runId"],
            "--label","openphysicalai-bundle="+spec["bundleDigest"],"--init",
            "--cpus",str(rt["cpu"]),"--memory",str(rt["memoryGiB"])+"g","--shm-size","1g",
            "--read-only","--cap-drop","ALL","--security-opt","no-new-privileges",
            "--tmpfs","/tmp:rw,size=4g","--mount",f"type=bind,src={worker},dst=/opa/worker.py,readonly",
            "--env","OPA_INPUT","--env","PRIVACY_CONSENT=N"]
    if rt["gpuCount"] == 1:
        args += ["--gpus","device=0","--env","NVIDIA_DRIVER_CAPABILITIES=compute,utility,graphics,video"]
    if rt["engineId"] == "isaac-sim":
        if rt.get("acceptIsaacLicense") is not True:
            raise ValueError("Isaac license confirmation required")
        args += ["--user","1234:1234","--env","ACCEPT_EULA=Y"]
        for path in [".cache",".nv",".nvidia-omniverse",".local","kit/cache","kit/logs","kit/data"]:
            args += ["--tmpfs",f"/isaac-sim/{path}:rw,uid=1234,gid=1234,size=2g"]
    else:
        args += ["--user","65532:65532","--env","HOME=/tmp","--env","XDG_CACHE_HOME=/tmp/.cache"]
    return args + ["--entrypoint",executable,image,"-u","/opa/worker.py"]


def stop(spec, root):
    path = root / "container.cid"
    if not path.exists(): return
    cid = path.read_text().strip()
    if not re.fullmatch(r"[a-f0-9]{64}",cid): raise ValueError("invalid container identity")
    observed = subprocess.run(["docker","inspect",cid], capture_output=True,text=True,timeout=10)
    if observed.returncode != 0:
        if "No such object" in observed.stderr or "No such container" in observed.stderr:
            return  # --rm already removed it.
        raise RuntimeError("cannot confirm container cleanup")
    labels = json.loads(observed.stdout)[0]["Config"]["Labels"]
    if labels.get("openphysicalai-run") != spec["runId"] or labels.get("openphysicalai-bundle") != spec["bundleDigest"]:
        raise ValueError("container ownership mismatch")
    subprocess.run(["docker","stop","-t","3",cid],check=True,stdout=subprocess.DEVNULL,timeout=15)
