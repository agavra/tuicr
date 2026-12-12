#!/usr/bin/env python3
# Covers #1058, OSC 7577 (Program Resume Protocol): a terminal that sets OSC7577_TOKEN gets a signed report of the
# command that reopens the review on start, and a signed clear when the user quits.
import base64
import hashlib
import os
import time

from e2e import TUICR_BIN, Scenario, because, repos, scenario, ttyrelay, wait_cmd

TOKEN = "e2e-token-0123456789abcdef"


def fields(body: str) -> dict[str, str]:
    signed, _, mac = body.rpartition(":mac=")
    assert hashlib.sha256(f"{signed}:{TOKEN}".encode()).hexdigest() == mac, f"bad mac in {body!r}"
    out = dict(pair.split("=", 1) for pair in signed.split(":"))
    assert abs(int(out["time"]) - time.time()) < 60, f"time is off: {body!r}"
    assert int(out["pid"]) > 0, f"no pid: {body!r}"
    return out


@scenario
def main(s: Scenario) -> None:
    repo = repos.git_repo(s.dir / "repo")
    log = s.dir / "relay.jsonl"
    args = ["--no-update-check", "-r", "HEAD~2..HEAD"]
    tui = s.start_cmd(ttyrelay.argv(log, TUICR_BIN, *args), cwd=repo, env={"OSC7577_TOKEN": TOKEN})
    tui.wait_for("Files · 0/8")

    with because("tuicr did not report its resume command over OSC 7577"):
        wait_cmd(10, lambda: ttyrelay.resume_reports(log))
    report = fields(ttyrelay.resume_reports(log)[0])
    argv = [base64.b64decode(a).decode() for a in report["argv"].split(",")]
    # tuicr resolves a relative argv[0] with current_exe(), which may or may not follow symlinks (macOS /tmp).
    assert os.path.realpath(argv[0]) == os.path.realpath(TUICR_BIN), f"resume argv[0]: {argv}"
    assert argv[1:] == args, f"resume argv: {argv}"
    assert base64.b64decode(report["cwd"]).decode() == os.path.realpath(repo), f"resume cwd: {report}"

    tui.quit()
    last = fields(ttyrelay.resume_reports(log)[-1])
    assert last.get("clear") == "1" and "argv" not in last, f"quitting did not clear the record: {last}"
