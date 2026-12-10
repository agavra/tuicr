#!/usr/bin/env python3
# Issue #439: jj commits are identified by change id, so a comment on one jj change is still there after the change is
# amended (`jj describe` gives it a new commit id). Needs real jj (SKIP without it, FAIL with E2E_REQUIRE_JJ=1).
from e2e import Scenario, repos, scenario


@scenario
def main(s: Scenario) -> None:
    s.use_jj()
    repo = repos.jj_repo(s.dir / "repo")
    tui = s.start(cwd=repo)
    tui.wait_for("wip").expect("second").keys("j", "Enter")  # rows: wip, second, base -> review "second" alone
    tui.wait_for(r"A c\.txt").keys("Escape").cursor_on(r"1 ▌ c one")
    tui.comment("survives amend")
    tui.save()
    tui.quit()

    # Reword "second": same change, new commit id.
    repos.run(repo, "jj", "--quiet", "describe", "-r", 'description(substring:"second")', "-m", "second, reworded")

    again = s.start(cwd=repo, keep=True)
    again.wait_for("reworded").keys("j", "Enter")
    again.wait_for(r"A c\.txt").keys("Escape")
    again.wait_for("survives amend")
    again.quit()
