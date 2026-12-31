"""Fake `tea api -i` for PR #1 of gitea.example.com/octo/demo. Fixtures: data/gitea/.

Like `tea`, every response is "HTTP 200" at exit 0: the status line + headers go to stderr, the body to stdout.
Stateful: POSTed reviews are kept in the run's state dir; no event => PENDING (like Gitea).
Knobs (env): E2E_GT_ROWS rows of PR list in total, server caps `limit` at E2E_GT_CAP (like MaxResponseItems).
"""

from __future__ import annotations

import json
import os
import re
import sys
from typing import Any

from .core import Fake

HEAD = "a" * 40
BASE = "b" * 40
PULL = "/repos/octo/demo/pulls/1"
REVIEWS = "gt_reviews.json"


def reply(f: Fake, body: Any, status: str = "200 OK", total: int | None = None) -> None:
    sys.stderr.write(f"HTTP/1.1 {status}\r\n" + (f"X-Total-Count: {total}\r\n" if total is not None else "") + "\r\n")
    f.out(body)


def handle(f: Fake) -> None:
    argv = f.argv
    f.start(read_stdin="@-" in argv)
    if argv[:2] == ["logins", "list"]:
        if os.environ.get("E2E_GT_SSH_LOGIN"):
            f.out([{"name": "work", "url": "https://git.corp.example:3000", "default": True}])
        if os.environ.get("E2E_GT_PORT_LOGINS"):
            f.out(
                [
                    {"name": "default", "url": "https://gitea.example.com", "default": True},
                    {"name": "alternate", "url": "https://gitea.example.com:3000", "default": False},
                ]
            )
        f.out("[]")
    if argv[:2] != ["api", "-i"]:
        f.unexpected("unsupported tea command")
    method = f.flag("--method") or "GET"
    ep = argv[-1]
    base, _, query = ep.partition("?")
    page = f.page(query)
    first_page = page == "1"
    reviews = f.state_json(REVIEWS, [])
    if base == "/user":
        reply(f, f.load("user.json"))
    if base == "/repos/octo/demo/pulls" and method == "GET":
        return pr_list(f, query, int(page))
    if base == PULL:
        reply(f, f.load("pr.json"))
    if base == PULL + "/files":
        reply(f, f.load("pr_files.json") if first_page else "[]", total=1)
    if base == PULL + ".diff":
        reply(f, f.load("pr.diff"))
    if base == PULL + "/commits":
        reply(f, f.load("pr_commits.json") if first_page else "[]", total=1)
    if base == PULL + "/reviews":
        if method == "POST":
            return post_review(f, reviews)
        if os.environ.get("E2E_GT_SHORT_REVIEW_PAGE"):
            page_reviews = {
                "1": [
                    {"id": 1, "state": "COMMENT", "body": "review from page one", "user": {"login": "alice"}},
                    {"id": 2, "state": "COMMENT"},
                ],
                "2": [{"id": 3, "state": "COMMENT"}],
                "3": [{"id": 4, "state": "COMMENT", "body": "review from page three", "user": {"login": "alice"}}],
            }
            total = 5 if os.environ.get("E2E_GT_HIDDEN_REVIEW") else 4
            reply(f, page_reviews.get(page, []), total=total)
        reply(f, reviews if first_page else [], total=len(reviews))
    if match := re.fullmatch(PULL + r"/reviews/(\d+)/comments", base):
        reply(f, f.state_json(f"review-{match[1]}-comments.json", []))
    if base == "/repos/octo/demo/issues/1/comments":
        reply(f, "[]")
    if base.startswith("/repos/octo/demo/raw/"):
        p = os.path.join(os.environ["E2E_DATA"], "github", "contents", base[len("/repos/octo/demo/raw/") :])
        if os.path.exists(p):
            reply(f, open(p).read())
    f.record("UNEXPECTED " + ep)
    reply(f, '{"message":"no route"}', "404 Not Found")


def pr_list(f: Fake, query: str, page: int) -> None:
    total = int(os.environ.get("E2E_GT_ROWS", "1"))
    cap = int(os.environ.get("E2E_GT_CAP", "50"))
    m = re.search(r"(?:^|&)limit=(\d+)", query)
    lim = min(int(m.group(1) if m else "30"), cap)
    rows = [
        {
            "number": i,
            "title": f"GT row {i}",
            "state": "open",
            "user": {"login": "alice"},
            "html_url": f"https://gitea.example.com/octo/demo/pulls/{i}",
            "head": {"ref": f"f{i}", "sha": HEAD},
            "base": {"ref": "main", "sha": BASE},
            "updated_at": "2026-01-02T03:04:05Z",
            "draft": False,
        }
        for i in range(1, total + 1)
    ]
    reply(f, rows[(page - 1) * lim : page * lim], total=total)


def post_review(f: Fake, reviews: list[Any]) -> None:
    p = json.loads(f.stdin or "")
    n = len(reviews) + 1
    r = {
        "id": n,
        "state": "COMMENT" if p.get("event") else "PENDING",
        "body": p.get("body", ""),
        "user": {"login": "me"},
        "comments_count": len(p.get("comments", [])),
        "commit_id": p.get("commit_id"),
        "html_url": f"https://gitea.example.com/octo/demo/pulls/1#r{n}",
    }
    reviews.append(r)
    f.save_state(REVIEWS, reviews)
    f.save_state(
        f"review-{n}-comments.json",
        [
            {
                "id": n * 100 + i,
                "body": comment["body"],
                "path": comment["path"],
                "position": comment.get("new_position", 0),
                "original_position": comment.get("old_position", 0),
                "user": {"login": "me"},
            }
            for i, comment in enumerate(p.get("comments", []), 1)
        ],
    )
    reply(f, r)
