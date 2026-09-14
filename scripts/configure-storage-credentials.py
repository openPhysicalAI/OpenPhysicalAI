"""Store credentials through the local platform API; never use command-line secret values."""
import getpass
import json
import re
import sys
import urllib.request

backend_id = sys.argv[1] if len(sys.argv) == 2 else ""
if not re.fullmatch(r"storage-backend-[a-zA-Z0-9-]+", backend_id):
    raise SystemExit("Usage: python3 scripts/configure-storage-credentials.py <storage-backend-id>")
payload = {
    "accessKeyId": getpass.getpass("S3 Access Key ID (hidden): "),
    "secretAccessKey": getpass.getpass("S3 Secret Access Key (hidden): "),
}
request = urllib.request.Request(
    f"http://127.0.0.1:8080/api/settings/storage-backends/{backend_id}/credentials",
    data=json.dumps(payload).encode(), headers={"Content-Type": "application/json"}, method="POST")
try:
    with urllib.request.urlopen(request, timeout=15) as response:
        result = json.load(response)
    print(json.dumps({k: result.get(k) for k in ["stored", "verified", "credentialRef"]}))
except Exception as error:
    # Do not print request objects or payloads on failure.
    raise SystemExit("Credential configuration failed: " + type(error).__name__)
