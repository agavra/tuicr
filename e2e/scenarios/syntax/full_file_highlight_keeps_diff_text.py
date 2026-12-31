#!/usr/bin/env python3
# Covers slop audit s08-011: a Vue file is coloured from its full text on disk, and that text replaced the diff's own.
# They differ after an edit during loading, or here, reliably, through a clean filter that masks a token in the diff.
from e2e import Scenario, flows, repos, scenario


@scenario
def main(s: Scenario) -> None:
    repo = repos.empty_repo(s.dir / "repo")
    vue = "<template>\n  <p>hi</p>\n</template>\n<script>\nconst token = '{}'\nconst other = 1\n</script>\n"
    repos.write(repo / ".gitattributes", "*.vue filter=mask\n")
    repos.git(repo, "config", "filter.mask.clean", "sed s/hunter2/masked/")
    repos.write(repo / "App.vue", vue.format("unset"))
    repos.git(repo, "add", "-A")
    repos.git(repo, "commit", "-qm", "base")
    repos.write(repo / "App.vue", vue.format("hunter2"))
    assert "+const token = 'masked'" in repos.git(repo, "diff"), "precondition: the filter masks the diff"

    repos.write(s.dir / "config/tuicr/config.toml", 'backend = "cli"\n')
    git = flows.GitCalls(s)
    tui = s.start("-w", cwd=repo, keep=True)  # keep the config written above
    tui.wait_for(r"App\.vue \[M\]").wait_for("5 ▌ const token = '(masked|hunter2)'")
    assert git.cli_backend(), f'backend = "cli" did not take effect; git calls: {git.calls()}'
    tui.check("5 ▌ const token = 'masked'", "the added line shows text that is not in the diff")
    tui.quit()
