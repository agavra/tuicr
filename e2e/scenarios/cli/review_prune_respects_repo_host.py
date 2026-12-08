#!/usr/bin/env python3
# Covers #689: prune rejects ambiguous shorthand before deleting any review.
import json
from pathlib import Path

from e2e import Scenario, pr_comment, scenario


@scenario
def main(s: Scenario) -> None:
    tui = s.pr_open()
    pr_comment(tui, "public review")
    tui.quit()
    tui = s.forge_open("https://ghe.example.test/octo/demo.git", keep=True)
    pr_comment(tui, "enterprise review")
    tui.quit()

    saved = json.loads(s.cli("review", "list", "--all"))
    assert len(saved) == 2, f"expected reviews on both hosts: {saved}"
    by_slug = {row["slug"]: row for row in saved}
    public = by_slug["gh:octo/demo/pr/1"]
    enterprise = by_slug["gh:octo/demo/pr/1@ghe.example.test"]
    assert all(Path(row["path"]).exists() and row["comment_count"] == 1 and not row["active"] for row in saved), saved
    saved_bytes = {row["path"]: Path(row["path"]).read_bytes() for row in saved}
    for dry_run in [True, False]:
        ambiguous = s.cli_result(
            "review", "prune", "--older-than", "0s", "--repo", "octo/demo", *(["--dry-run"] if dry_run else [])
        )
        assert ambiguous.rc != 0, f"ambiguous prune must fail before deleting any review: {ambiguous}"
        assert "ambiguous" in ambiguous.out and "Use a more specific selector to disambiguate." in ambiguous.out, (
            ambiguous
        )
        assert "github.com" in ambiguous.out and "ghe.example.test" in ambiguous.out, ambiguous
        assert {path: Path(path).read_bytes() for path in saved_bytes} == saved_bytes, "ambiguous prune changed reviews"
        assert json.loads(s.cli("review", "list", "--all")) == saved, "ambiguous prune changed the index"

    args = ("review", "prune", "--older-than", "0s", "--repo", "https://ghe.example.test/octo/demo")
    preview = json.loads(s.cli(*args, "--dry-run"))
    assert [row["path"] for row in preview] == [enterprise["path"]], (
        f"host-qualified prune preview crossed hosts: {preview}"
    )
    assert all(Path(row["path"]).exists() for row in saved), "preview deleted a review"
    # Shipped list discovery remains broad; destructive scope is resolved separately.
    listed = json.loads(s.cli("review", "list", "--repo", "octo/demo"))
    assert {row["path"] for row in listed} == set(saved_bytes), listed

    removed = json.loads(s.cli(*args))
    assert [row["path"] for row in removed] == [enterprise["path"]], removed
    assert not Path(enterprise["path"]).exists(), "prune left the selected enterprise review"
    assert Path(public["path"]).read_bytes() == saved_bytes[public["path"]], "prune changed the public review"
    remaining = json.loads(s.cli("review", "list", "--all"))
    assert [row["path"] for row in remaining] == [public["path"]], remaining

    # The same shorthand is now unambiguous and can select the remaining repository.
    shorthand = ("review", "prune", "--older-than", "0s", "--repo", "octo/demo")
    assert [row["path"] for row in json.loads(s.cli(*shorthand, "--dry-run"))] == [public["path"]]
    assert Path(public["path"]).read_bytes() == saved_bytes[public["path"]]
    assert [row["path"] for row in json.loads(s.cli(*shorthand))] == [public["path"]]
    assert json.loads(s.cli(*shorthand)) == [], "no matching repository should be a no-op"
