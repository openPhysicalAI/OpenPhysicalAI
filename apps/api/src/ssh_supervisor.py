"""Detached supervisor owns its child process group; cancellation never kills a saved PID."""
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

root = Path(sys.argv[1])
spec = json.loads((root / "input.json").read_text())


def status(state, **extra):
    data = {"status": state, "runId": spec["runId"], "observedAt": time.time(), **extra}
    temporary = root / "status.tmp"
    temporary.write_text(json.dumps(data))
    temporary.replace(root / "status.json")


status("running")
env = {**os.environ, "OPA_INPUT": json.dumps(spec)}
try:
    deadline = spec.get("timeoutSeconds", 120)
    maximum = 1800 if spec.get("task") == "lerobot-prepare" else 600 if spec.get("task") in ("simulation-smoke", "indoor-driving-capture", "isaac-humanoid-capture") else 120
    if type(deadline) is not int or not 5 <= deadline <= maximum:
        raise ValueError("invalid execution deadline")
    executable = sys.executable
    if spec.get("task") == "lerobot-prepare":
        executable = spec["preparationRuntime"]["pythonExecutable"]
        if not executable.startswith("/") or ".." in executable.split("/"):
            raise ValueError("invalid data preparation Python path")
    if spec.get("task") in ("simulation-smoke", "indoor-driving-capture", "isaac-humanoid-capture"):
        executable = spec["simulationRuntime"]["pythonExecutable"]
        if not executable.startswith("/") or ".." in executable.split("/"):
            raise ValueError("invalid simulation Python path")
    arguments = [executable, "-u", str(root / "worker.py")]
    container = bool(spec.get("simulationRuntime",{}).get("containerImage"))
    if container:
        import simulation_container
        arguments = simulation_container.command(spec, root)
    with (root / "worker.log").open("wb") as log:
        process = subprocess.Popen(arguments,
                                   env=env, stdin=subprocess.DEVNULL, stdout=log,
                                   stderr=subprocess.STDOUT, start_new_session=True)
        started = time.monotonic()
        while process.poll() is None:
            cancelled = (root / "cancel").exists()
            expired = time.monotonic() - started > deadline
            if cancelled or expired:
                if container: simulation_container.stop(spec, root)
                # Owned process remains unreaped, so its process-group ID cannot be reused.
                if process.poll() is None: os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()
                status("cancelled" if cancelled else "failed", exitCode=process.returncode,
                       reason="cancel_requested" if cancelled else "deadline_exceeded")
                break
            status("running")
            time.sleep(0.5)
        else:
            status("completed" if process.returncode == 0 else "failed", exitCode=process.returncode)
except Exception as error:
    if spec.get("simulationRuntime",{}).get("containerImage"):
        try:
            import simulation_container
            simulation_container.stop(spec, root)
        except Exception:
            status("unknown", reason="container_cleanup_unconfirmed")
            sys.exit(1)
    status("failed", reason=type(error).__name__)
