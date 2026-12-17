// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's screenshots, taken behind the `FERROTASK_SCREENSHOTS` gate,
//! and the case that holds every screen to its two images.
//!
//! With `FERROTASK_SCREENSHOTS=1` the capture serves the console on a
//! loopback port against a `wiremock` FerroTASK server seeded with the
//! drafts' worked examples, hands the browser a signed-in operator's
//! session cookie, and takes every screen of [`screens`] in the light and
//! the dark theme at 1440 CSS pixels wide and the page's full height, as
//! `<image>.png` and `<image>-dark.png` under [`IMAGES`], and again at 390
//! CSS pixels, a phone, under the ignored [`NARROW_IMAGES`] for the visual
//! review. Without the gate it returns at once. Chrome and chromedriver are
//! the Chrome for Testing release `scripts/release/journey-tools.sh`
//! installs into `target/journey-tools`; `.github/workflows/screenshots.yml`
//! runs it. No specification governs the screenshots: our own design,
//! after FerroPIX's and FerroSMART's.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::browser::{Browser, WIDE, workspace};
use crate::screens::{screens, seeded};

/// The environment variable that opts in to the capture.
const SCREENSHOTS_GATE: &str = "FERROTASK_SCREENSHOTS";

/// The folder of the console's screenshots, from the workspace root.
const IMAGES: &str = "docs/screenshots/console";

/// The ignored folder of the phone-width screenshots, from the workspace
/// root.
const NARROW_IMAGES: &str = "target/console-screenshots/narrow";

/// The width of a phone, in CSS pixels.
const NARROW: u32 = 390;

/// The two themes, as `prefers-color-scheme` names them, with what each
/// image's name carries.
const THEMES: [(&str, &str); 2] = [("light", ""), ("dark", "-dark")];

/// The file of `image` with the theme suffix `suffix` under `folder`.
fn output(folder: &str, image: &str, suffix: &str) -> PathBuf {
    workspace()
        .join(folder)
        .join(format!("{image}{suffix}.png"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
)]
async fn the_console_shows_every_page_in_light_and_dark() {
    if !std::env::var(SCREENSHOTS_GATE).is_ok_and(|value| value == "1") {
        return;
    }
    for (theme, suffix) in THEMES {
        let (console, cookie) = seeded().await;
        let (origin, served) = console.serve().await;
        let browser = Browser::start().await;
        browser.scheme(theme).await;
        for screen in screens() {
            let session = screen
                .entry
                .cookie(&console, &cookie, &screen.address)
                .await;
            browser.session(&origin, &session).await;
            browser.open(&format!("{origin}{}", screen.address)).await;
            browser
                .capture(&output(IMAGES, screen.image, suffix), WIDE)
                .await;
            browser
                .capture(&output(NARROW_IMAGES, screen.image, suffix), NARROW)
                .await;
        }
        browser.quit().await;
        served.abort();
    }
}

#[test]
fn every_screen_has_its_light_and_dark_image_and_no_other_file_is_there() {
    let folder = workspace().join(IMAGES);
    let mut images = BTreeSet::new();
    for screen in screens() {
        for (_, suffix) in THEMES {
            let file = output(IMAGES, screen.image, suffix);
            assert!(
                file.is_file(),
                "{} is missing: run .github/workflows/screenshots.yml and commit its images",
                file.display()
            );
            images.insert(file);
        }
    }
    let entries = std::fs::read_dir(&folder)
        .unwrap_or_else(|error| panic!("reading {}: {error}", folder.display()));
    for entry in entries {
        let entry = folder.join(entry.expect("a directory entry").file_name());
        assert!(
            images.contains(&entry),
            "{} is no screen's image: remove it",
            entry.display()
        );
    }
}
