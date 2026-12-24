# /// script
# requires-python = ">=3.11"
# dependencies = ["playwright==1.65.2", "axe-playwright-python==0.1.4"]
# ///
"""The household page at 1440×900, light and dark, for the documentation.

    cargo build -p hemsd
    uv run xtask/screenshots.py target/debug/hemsd site/static/screens

The demo replays a simulated evening at a fixed minute, so every run draws the
same page: invented data and no clock.
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

from design_check import daemon

# The network operator reduces the connection, and the battery carries the house.
DAY, MINUTE = "deadline", 17 * 60 + 30


def main(hemsd: Path, out: Path) -> None:
    mac = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
    chrome = os.getenv("CHROME") or (str(mac) if mac.exists() else None)
    with (
        sync_playwright() as pw,
        daemon(str(hemsd), "demo", "--day", DAY, "--days", "1", ready="/v1/home") as (base, login),
    ):
        browser = pw.chromium.launch(executable_path=chrome)
        for scheme in ("light", "dark"):
            page = browser.new_page(
                viewport={"width": 1440, "height": 900},
                color_scheme=scheme,
                reduced_motion="reduce",
                locale="en-GB",
                timezone_id="Europe/Berlin",
                http_credentials=login,
            )
            page.goto(f"{base}/?capture#now", wait_until="networkidle")
            page.evaluate("minute => window.hemsAt(minute)", MINUTE)
            page.wait_for_timeout(500)
            page.screenshot(path=out / f"home-{scheme}.png")
        browser.close()


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
