#!/usr/bin/env python3
"""Exercise the distributed launcher and metadata initialization on an isolated workspace."""

import http.client
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import time


ROOT = Path(__file__).resolve().parents[1]
TABLES = {
    "activity_log", "asset_versions", "compute_resources", "dataset_versions",
    "platform_settings", "policy_versions", "storage_backends", "task_runs", "workflows",
}


def port_pair():
    with socket.socket() as api, socket.socket() as web:
        api.bind(("127.0.0.1", 0))
        web.bind(("127.0.0.1", 0))
        return api.getsockname()[1], web.getsockname()[1]


def request(port, path, *, status=200, headers=None, payload=None, method=None):
    headers = dict(headers or {})
    body = None
    if payload is not None:
        body = json.dumps(payload)
        headers["Content-Type"] = "application/json"
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        connection.request(method or ("POST" if body else "GET"), path, body, headers)
        response = connection.getresponse()
        content = response.read()
        assert response.status == status, (path, response.status, status, content[:400])
        return dict(response.getheaders()), content
    finally:
        connection.close()


def wait_for_start(process, api_port, web_port):
    deadline = time.monotonic() + 180
    while process.poll() is None and time.monotonic() < deadline:
        try:
            request(api_port, "/api/health")
            return request(web_port, "/")[1].decode()
        except (ConnectionError, TimeoutError):
            time.sleep(.2)
    raise RuntimeError("The local launcher did not start both services")


def verify_workspace(workspace):
    with sqlite3.connect(workspace / "metadata.db") as database:
        actual = {name for name, in database.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
        )}
        assert actual == TABLES, actual
    assert (workspace / "metadata.db.modules" / ".module-files-v1").is_file()
    assert (workspace / "metadata.db.agent" / ".agent-sessions-v1").is_file()


def boot(workspace, *, dataset_id=None):
    api_port, web_port = port_pair()
    web_origin = f"http://127.0.0.1:{web_port}"
    env = dict(os.environ, API_HOST="127.0.0.1", WEB_HOST="127.0.0.1",
               API_PORT=str(api_port), WEB_PORT=str(web_port), OPENPHYSICALAI_DEMO="0",
               DATABASE_URL=f"sqlite://{workspace / 'metadata.db'}?mode=rwc",
               OPENPHYSICALAI_RUNTIME_CONFIG_FILE=str(workspace / "runtime.json"),
               OPENPHYSICALAI_RECORD_SERVICES_FILE=str(workspace / "records.json"),
               OPENPHYSICALAI_MODULE_FILES_DIR=str(workspace / "metadata.db.modules"),
               OPENPHYSICALAI_AGENT_SESSIONS_DIR=str(workspace / "metadata.db.agent"),
               OPENPHYSICALAI_LINEAGE_SPOOL_DIR=str(workspace / "metadata.db.lineage-pending"))
    command = ["node", "scripts/dev.mjs"]
    if "--release" in sys.argv[1:]:
        command.append("--release")
    log_path = workspace / "startup.log"
    with log_path.open("wb") as log:
        process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
        try:
            html = wait_for_start(process, api_port, web_port)
            assert f'<meta name="api-base" content="http://127.0.0.1:{api_port}">' in html
            verify_workspace(workspace)
            _, body = request(api_port, "/api/bootstrap")
            version = json.loads((ROOT / "package.json").read_text())["version"]
            assert json.loads(body)["product"]["version"] == version
            if dataset_id is None:
                for path, mime in (
                    ("/vendor/three/build/three.module.js", "text/javascript"),
                    ("/vendor/usd/esm/load.js", "text/javascript"),
                    ("/vendor/usd/wasm/usd_wasm_bg.wasm", "application/wasm"),
                ):
                    headers, _ = request(web_port, path, method="HEAD")
                    assert headers["content-type"].startswith(mime), (path, headers)
                    assert int(headers["content-length"]) > 0
                request(web_port, "/missing.js", status=404)
                request(web_port, "/bad-%xx", status=400)
                write_path = "/api/centers/data/items"
                request(api_port, write_path, status=403,
                        headers={"Origin": "https://untrusted.example"}, payload={"name": "Rejected origin"})
                headers, body = request(api_port, write_path, status=201,
                                        headers={"Origin": web_origin}, payload={"name": "Release smoke"})
                assert headers["access-control-allow-origin"] == web_origin
                dataset_id = json.loads(body)["item"]["id"]
            _, body = request(api_port, f"/api/datasets/{dataset_id}/context")
            context = json.loads(body)
            assert context["reportStorageStatus"] == "not_configured", context
            request(api_port, f"/api/datasets/{dataset_id}/lineage", status=503)
            with sqlite3.connect(workspace / "metadata.db") as database:
                assert database.execute("SELECT name FROM dataset_versions").fetchall() == [("Release smoke",)]
            return dataset_id
        except Exception:
            print(log_path.read_text(errors="replace"), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
            for port in (api_port, web_port):
                with socket.socket() as probe:
                    probe.settimeout(1)
                    assert probe.connect_ex(("127.0.0.1", port)) != 0, f"Launcher left a service on {port}"


def main():
    with TemporaryDirectory(prefix="opa-release-") as temporary:
        workspace = Path(temporary)
        (workspace / "records.json").write_text("{}\n")
        dataset_id = boot(workspace)
        boot(workspace, dataset_id=dataset_id)
    print("Release smoke passed: launcher, vendor assets, write origin, nine tables, optional services and restart.")


if __name__ == "__main__":
    main()
