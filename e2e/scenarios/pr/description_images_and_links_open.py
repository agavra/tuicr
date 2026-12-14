#!/usr/bin/env python3
# Covers #1075.
# Images in the PR description and comments show as `📷 <alt>` placeholders (markdown, GitHub's <img> uploader tag and
# a bare user-attachments URL); `;x` opens the link or image on the cursor's line, a chooser picks among several, and
# `:links` lists every link of the PR.
from e2e import Scenario, scenario

LOGIN = "https://github.com/user-attachments/assets/aaa-111"
GUIDE = "https://example.com/guide"
FAQ = "https://example.com/faq"


@scenario
def main(s: Scenario) -> None:
    opener = s.fake_opener()
    tui = s.pr_open("images_and_links")
    tui.wait_for("📷 login screen").expect("📷 diagram").expect("📷 bbb-222").expect("📷 broken button")
    tui.reject("<img")

    tui.cursor_on("📷 login screen").keys(";x").wait_for(f"Opened {LOGIN}")
    assert opener.urls() == [LOGIN], f";x on the image opened {opener.urls()}"

    tui.cursor_on("Docs: ").keys(";x").wait_for("Open link").expect("the guide").expect(FAQ)
    tui.keys("j", "Enter").wait_for(f"Opened {FAQ}")
    assert opener.urls(2) == [LOGIN, FAQ], f"the chooser opened {opener.urls()}"

    tui.cmd("links").wait_for("Open link").expect("broken button").expect("diagram")
    tui.keys("Escape").wait_gone("Open link")
    tui.quit()
