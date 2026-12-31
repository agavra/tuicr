"""Azure REST fixture for posting and refetching a PR-level discussion."""

import json
import os
from urllib.parse import urlsplit

from .core import Fake


def handle(f: Fake) -> None:
    f.stdin = f.flag("--body")
    f.start()
    if f.argv[:2] == ["account", "get-access-token"]:
        f.out("fake-azure-token")
    method = f.flag("--method")
    route = urlsplit(f.flag("--url") or "").path
    if f.argv[:1] != ["rest"]:
        f.unexpected("expected az rest")
    if method == "get" and route.endswith("/pullRequests/1"):
        f.out(
            {
                "pullRequestId": 1,
                "status": "active",
                "title": "Azure draft submission",
                "sourceRefName": "refs/heads/feature",
                "targetRefName": "refs/heads/main",
                "lastMergeSourceCommit": {"commitId": os.environ["E2E_AZURE_HEAD"]},
                "lastMergeTargetCommit": {"commitId": os.environ["E2E_AZURE_BASE"]},
            }
        )
    if method == "get" and route.endswith("/pullRequests/1/commits"):
        f.out({"value": []})
    if route.endswith("/pullRequests/1/threads"):
        if method == "get":
            f.out({"value": f.state_json("azure-threads.json", [])})
        if method == "post":
            f.hold("Azure thread")
            thread = {"id": 42, **json.loads(f.stdin or "{}")}
            f.save_state("azure-threads.json", [thread])
            f.out(thread)
    f.unexpected(f"unsupported Azure REST route: {method} {route}")
