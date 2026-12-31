#!/usr/bin/env python3
# Covers PR 4 (s06-041): a custom-port Gitea checkout binds to the login for that instance.
from e2e import Scenario, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.forge_open("https://gitea.example.com:3000/octo/demo.git", env={"E2E_GT_PORT_LOGINS": "1"})
    api = [c["argv"] for c in tui.forge_calls() if c["argv"][:2] == ["api", "-i"]]
    assert api and all("--login" in args and args[args.index("--login") + 1] == "alternate" for args in api), (
        "Gitea requests should use the login for port 3000"
    )
    tui.quit()
