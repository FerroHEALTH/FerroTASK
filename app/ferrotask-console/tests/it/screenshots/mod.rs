// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The console's screenshots, taken behind the `FERROTASK_SCREENSHOTS` gate,
//! and the cases that hold every shot to a page that draws and to its two
//! images.
//!
//! With `FERROTASK_SCREENSHOTS=1` the capture serves the console on a
//! loopback port against a `wiremock` FerroTASK server seeded with the
//! drafts' worked examples (`seed`), signs an operator in through the code
//! flow at a `wiremock` OpenID Provider, hands the browser the session
//! cookie, drives headless Chrome through a chromedriver of its own
//! (`chromedriver`), and takes every shot of [`shots`] in the light and the
//! dark theme at 1440 CSS pixels wide and the page's full height, as
//! `<image>.png` and `<image>-dark.png` under [`IMAGES`]. Without the gate
//! it returns at once. Chrome and chromedriver are the Chrome for Testing
//! release `scripts/release/journey-tools.sh` installs into
//! `target/journey-tools`; `.github/workflows/screenshots.yml` runs it.
//! No specification governs the screenshots: our own design, after
//! FerroSMART's.

#![expect(
    clippy::disallowed_types,
    reason = "the Chrome DevTools Protocol commands the capture sends are JSON, their wire form"
)]

mod chromedriver;
mod seed;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::StatusCode;
use serde::Deserialize;
use serde_json::json;

use crate::screenshots::chromedriver::{CHROME_ENV, Chromedriver, installed};
use crate::screenshots::seed::{EXECUTION, SEPSIS, SETTING, WORK_PLAN, encoded};
use crate::support::{Console, FIRST_TOKEN, marked_entries};

/// The environment variable that opts in to the capture.
const SCREENSHOTS_GATE: &str = "FERROTASK_SCREENSHOTS";

/// The folder of the console's screenshots, from the workspace root.
const IMAGES: &str = "docs/screenshots/console";

/// The session cookie the console sets, without the `__Host-` prefix of a
/// console on HTTPS.
const SESSION_COOKIE: &str = "ferrotask_console_session";

/// How long a wait keeps trying before the capture fails.
pub(crate) const WAIT: Duration = Duration::from_secs(30);

/// How often a wait reads the page again.
const POLL: Duration = Duration::from_millis(100);

/// The width of every shot, in CSS pixels.
const WIDTH: u32 = 1440;

/// The height of the window a page is laid out in before its full height is
/// measured.
const HEIGHT: u32 = 900;

/// The tallest screenshot, so a page that grows without bound stays a file
/// the repository can hold.
const TALLEST: u32 = 8000;

/// The two themes, as `prefers-color-scheme` names them, with what each
/// image's name carries.
const THEMES: [(&str, &str); 2] = [("light", ""), ("dark", "-dark")];

/// Whether the page in front of the browser has loaded, drawn its heading
/// and its fonts and, when it loads FerroUI's loader, been marked by it,
/// after FerroSMART's capture.
const READY: &str = r#"
return document.readyState === "complete"
    && (document.querySelector("script[src*='/ferrohealth-ui/']") === null
        || (document.documentElement.hasAttribute("data-fui-script")
            && document.querySelector("[data-fui]:not([data-fui-ready])") === null))
    && document.querySelector("h1") !== null
    && document.fonts.status === "loaded";
"#;

/// One screenshot: the image's name, without the theme suffix and the
/// extension, the route it shows, the address the browser opens, whether
/// it opens it signed in, the status the page answers and the navigation
/// entry it marks current.
#[derive(Debug)]
struct Shot {
    /// The image's name.
    image: &'static str,
    /// The route of the console's router the page is drawn by.
    route: &'static str,
    /// The address the browser opens.
    address: String,
    /// Whether the browser carries the session cookie.
    signed_in: bool,
    /// The status the page answers.
    status: StatusCode,
    /// The address of the one navigation entry the page marks current,
    /// `None` for a page outside the navigation.
    marked: Option<&'static str>,
}

/// A page an operator opens signed in, which marks the navigation entry
/// `marked`.
fn page(
    image: &'static str,
    route: &'static str,
    address: String,
    marked: Option<&'static str>,
) -> Shot {
    Shot {
        image,
        route,
        address,
        signed_in: true,
        status: StatusCode::OK,
        marked,
    }
}

/// The shots of the definitions area: its listing, an artefact of each
/// kind, the new-version form and the three authoring forms.
fn definition_shots() -> Vec<Shot> {
    let plan = encoded(WORK_PLAN);
    let module = encoded(SEPSIS);
    vec![
        page(
            "definitions",
            "/definitions",
            String::from("/definitions"),
            Some("/definitions"),
        ),
        page(
            "definition-work-plan",
            "/definitions/{id}",
            format!("/definitions/{plan}"),
            Some("/definitions"),
        ),
        page(
            "definition-module",
            "/definitions/{id}",
            format!("/definitions/{module}"),
            Some("/definitions"),
        ),
        page(
            "definition-edit",
            "/definitions/{id}/edit",
            format!("/definitions/{plan}/edit"),
            Some("/definitions"),
        ),
        page(
            "authoring-work-plan",
            "/authoring/{form}",
            String::from("/authoring/work-plan"),
            Some("/definitions"),
        ),
        page(
            "authoring-task-definition",
            "/authoring/{form}",
            String::from("/authoring/task-definition"),
            Some("/definitions"),
        ),
        page(
            "authoring-decision-module",
            "/authoring/{form}",
            String::from("/authoring/decision-module"),
            Some("/definitions"),
        ),
    ]
}

/// Every shot, one or more for each page route of the console.
fn shots() -> Vec<Shot> {
    let mut shots = vec![
        page("instances", "/", String::from("/"), Some("/")),
        page(
            "instance",
            "/instances/{uid}",
            format!("/instances/{EXECUTION}"),
            Some("/"),
        ),
        page(
            "history",
            "/instances/{uid}/history",
            format!("/instances/{EXECUTION}/history"),
            Some("/"),
        ),
        page(
            "settings",
            "/settings",
            String::from("/settings"),
            Some("/settings"),
        ),
        page(
            "setting",
            "/settings/{group}",
            format!("/settings/{SETTING}"),
            Some("/settings"),
        ),
        page("halts", "/halts", String::from("/halts"), Some("/halts")),
        page(
            "deployments",
            "/deployments",
            String::from("/deployments"),
            Some("/deployments"),
        ),
        page(
            "queues",
            "/queues",
            String::from("/queues"),
            Some("/queues"),
        ),
        page("rates", "/rates", String::from("/rates"), Some("/rates")),
        page("audit", "/audit", String::from("/audit"), Some("/audit")),
        page(
            "preferences",
            "/preferences",
            String::from("/preferences"),
            None,
        ),
        page(
            "preferences-language",
            "/preferences/{section}",
            String::from("/preferences/language"),
            None,
        ),
    ];
    shots.extend(definition_shots());
    shots.push(Shot {
        image: "not-found",
        route: "fallback",
        address: String::from("/no-such-page"),
        signed_in: true,
        status: StatusCode::NOT_FOUND,
        marked: None,
    });
    for (image, route, address) in [
        ("sign-in", "/sign-in", "/sign-in"),
        ("sign-in-expired", "/sign-in/{state}", "/sign-in/expired"),
    ] {
        shots.push(Shot {
            image,
            route,
            address: String::from(address),
            signed_in: false,
            status: StatusCode::OK,
            marked: None,
        });
    }
    shots
}

/// The workspace root.
pub(crate) fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The file of `image` with the theme suffix `suffix`.
fn output(image: &str, suffix: &str) -> PathBuf {
    workspace()
        .join(IMAGES)
        .join(format!("{image}{suffix}.png"))
}

/// A console seeded with the drafts' worked examples and an operator
/// signed in to it, with the operator's session cookie as `name=value`.
async fn seeded() -> (Console, String) {
    let console = Console::start().await;
    seed::mount(&console.ferrotask).await;
    let cookie = console.sign_in("Example Operator", FIRST_TOKEN).await;
    (console, cookie)
}

/// The part of the Chrome `DevTools` Protocol's `Page.getLayoutMetrics`
/// answer the capture reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LayoutMetrics {
    /// The size of the page's content, in CSS pixels.
    css_content_size: ContentSize,
}

/// A size in CSS pixels.
#[derive(Debug, Deserialize)]
struct ContentSize {
    /// The height.
    height: f64,
}

/// A headless Chrome session through a chromedriver of its own, driven over
/// the W3C `WebDriver` protocol and chromedriver's `DevTools` Protocol
/// endpoint with the console's own HTTP client.
struct Browser {
    /// The HTTP client of the `WebDriver` endpoint.
    http: reqwest::Client,
    /// The session's address, `{endpoint}/session/{id}`.
    session: String,
    /// The chromedriver, killed with its Chrome when dropped.
    _chromedriver: Chromedriver,
}

/// Sends `request` to chromedriver and answers the `value` of its answer.
async fn webdriver(request: reqwest::RequestBuilder, what: &str) -> serde_json::Value {
    let answer = request
        .send()
        .await
        .unwrap_or_else(|error| panic!("{what}: {error}"));
    let status = answer.status();
    let text = answer
        .text()
        .await
        .unwrap_or_else(|error| panic!("{what}: {error}"));
    assert!(status.is_success(), "{what} answered {status}: {text}");
    let mut body: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{what}: {error}: {text}"));
    body.get_mut("value").map_or_else(
        || panic!("{what} answered no value: {text}"),
        serde_json::Value::take,
    )
}

impl Browser {
    /// Starts the session.
    #[expect(
        clippy::disallowed_methods,
        reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
    )]
    async fn start() -> Self {
        // NOTE: Chrome's headless mode (developer.chrome.com/docs/chromium/headless):
        // a container has neither the kernel sandbox nor a large `/dev/shm`.
        let mut options = json!({ "args": [
            "--headless=new",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            format!("--window-size={WIDTH},{HEIGHT}"),
        ] });
        let chrome = std::env::var_os(CHROME_ENV)
            .map(PathBuf::from)
            .or_else(|| installed().1);
        if let (Some(chrome), Some(options)) = (chrome, options.as_object_mut()) {
            options.insert(
                String::from("binary"),
                json!(chrome.to_str().expect("a UTF-8 path")),
            );
        }
        let (chromedriver, endpoint) = Chromedriver::start()
            .await
            .unwrap_or_else(|error| panic!("chromedriver starts: {error}"));
        let http = reqwest::Client::new();
        // NOTE: W3C WebDriver, "New Session": the capabilities ride `alwaysMatch`.
        let created = webdriver(
            http.post(format!("{endpoint}/session")).json(&json!({
                "capabilities": { "alwaysMatch": {
                    "browserName": "chrome",
                    "goog:chromeOptions": options,
                } }
            })),
            "a WebDriver session",
        )
        .await;
        let id = created
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("the new session names no id: {created}"));
        Self {
            http,
            session: format!("{endpoint}/session/{id}"),
            _chromedriver: chromedriver,
        }
    }

    /// Runs `script` in the page and answers what it returns.
    async fn execute(&self, script: &str) -> serde_json::Value {
        webdriver(
            self.http
                .post(format!("{}/execute/sync", self.session))
                .json(&json!({ "script": script, "args": [] })),
            "a script",
        )
        .await
    }

    /// Sends the Chrome `DevTools` Protocol command `method` with `params`.
    async fn devtools(&self, method: &str, params: serde_json::Value) -> serde_json::Value {
        webdriver(
            self.http
                .post(format!("{}/goog/cdp/execute", self.session))
                .json(&json!({ "cmd": method, "params": params })),
            method,
        )
        .await
    }

    /// Lays the page out in a window `height` CSS pixels tall.
    async fn window(&self, height: u32) {
        self.devtools(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": WIDTH, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )
        .await;
    }

    /// Has the browser report `theme` as the system's colour scheme, which
    /// the console's default theme follows.
    async fn scheme(&self, theme: &str) {
        self.devtools(
            "Emulation.setEmulatedMedia",
            json!({ "features": [{ "name": "prefers-color-scheme", "value": theme }] }),
        )
        .await;
    }

    /// Hands the browser the session cookie `cookie` (`name=value`) for the
    /// console at `origin`, or takes it away.
    async fn session(&self, origin: &str, cookie: Option<&str>) {
        let url = format!("{origin}/");
        self.devtools(
            "Network.deleteCookies",
            json!({ "name": SESSION_COOKIE, "url": url }),
        )
        .await;
        if let Some((name, value)) = cookie.and_then(|cookie| cookie.split_once('=')) {
            self.devtools(
                "Network.setCookie",
                json!({ "name": name, "value": value, "url": url, "httpOnly": true }),
            )
            .await;
        }
    }

    /// Opens `address` and waits for its heading, FerroUI's loader and its
    /// fonts.
    async fn open(&self, address: &str) {
        webdriver(
            self.http
                .post(format!("{}/url", self.session))
                .json(&json!({ "url": address })),
            address,
        )
        .await;
        let started = Instant::now();
        while self.execute(READY).await != json!(true) {
            assert!(started.elapsed() <= WAIT, "{address} is never ready");
            tokio::time::sleep(POLL).await;
        }
    }

    /// The height of the page's content, in whole CSS pixels from [`HEIGHT`]
    /// to [`TALLEST`].
    async fn content_height(&self) -> u32 {
        let metrics = self.devtools("Page.getLayoutMetrics", json!({})).await;
        let metrics: LayoutMetrics =
            serde_json::from_value(metrics).expect("the layout answer reads");
        let content = metrics.css_content_size.height;
        (HEIGHT..=TALLEST)
            .find(|tall| f64::from(*tall) >= content)
            .unwrap_or(TALLEST)
    }

    /// Writes the page in front of the browser at its full height to
    /// `file`.
    async fn capture(&self, file: &Path) {
        let height = self.content_height().await;
        self.window(height).await;
        self.execute("window.scrollTo(0, 0); return 'top';").await;
        let shot = webdriver(
            self.http.get(format!("{}/screenshot", self.session)),
            "a screenshot",
        )
        .await;
        let png = STANDARD
            .decode(shot.as_str().expect("the screenshot is base64 text"))
            .unwrap_or_else(|error| panic!("decoding {}: {error}", file.display()));
        self.window(HEIGHT).await;
        std::fs::write(file, png)
            .unwrap_or_else(|error| panic!("writing {}: {error}", file.display()));
    }

    /// Ends the session, which closes the browser.
    async fn quit(self) {
        webdriver(self.http.delete(&self.session), "the session's end").await;
    }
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
    let folder = workspace().join(IMAGES);
    std::fs::create_dir_all(&folder)
        .unwrap_or_else(|error| panic!("creating {}: {error}", folder.display()));
    for (theme, suffix) in THEMES {
        let (console, cookie) = seeded().await;
        let (origin, served) = console.serve().await;
        let browser = Browser::start().await;
        browser.window(HEIGHT).await;
        browser.scheme(theme).await;
        for shot in shots() {
            let session = shot.signed_in.then_some(cookie.as_str());
            browser.session(&origin, session).await;
            browser.open(&format!("{origin}{}", shot.address)).await;
            browser.capture(&output(shot.image, suffix)).await;
        }
        browser.quit().await;
        served.abort();
    }
}

#[tokio::test]
async fn every_shot_draws_its_page_from_the_seed() {
    let (console, cookie) = seeded().await;
    for shot in shots() {
        let (response, body) = if shot.signed_in {
            console.get(&shot.address, &cookie).await
        } else {
            console.get(&shot.address, "").await
        };
        assert_eq!(shot.status, response.status(), "{}", shot.address);
        assert!(body.contains("<h1"), "{} draws no heading", shot.address);
        assert!(
            !body.contains("could not be read"),
            "{} draws a notice of a read the seed does not answer",
            shot.address
        );
    }
}

#[tokio::test]
async fn every_page_marks_one_navigation_entry_or_none_outside_it() {
    let (console, cookie) = seeded().await;
    for shot in shots() {
        let session = if shot.signed_in { cookie.as_str() } else { "" };
        let (_, body) = console.get(&shot.address, session).await;
        let marked: Vec<&str> = shot.marked.into_iter().collect();
        assert_eq!(
            marked,
            marked_entries(&body),
            "{} marks the navigation entries",
            shot.address
        );
    }
}

#[tokio::test]
async fn the_seeded_work_plan_draws_its_graph() {
    let (console, cookie) = seeded().await;
    for address in [
        format!("/definitions/{}", encoded(WORK_PLAN)),
        format!("/instances/{EXECUTION}"),
    ] {
        let (_, body) = console.get(&address, &cookie).await;
        assert!(
            body.contains("fui-plangraph"),
            "{address} draws the example's plan graph"
        );
        assert!(
            body.contains("Take blood cultures"),
            "{address} draws the example's tasks"
        );
    }
}

#[tokio::test]
async fn the_seeded_module_shows_its_grant_in_force() {
    let (console, cookie) = seeded().await;
    let (_, body) = console
        .get(&format!("/definitions/{}", encoded(SEPSIS)), &cookie)
        .await;
    assert!(
        !body.contains("No grant is in force"),
        "the module page draws its grant in force"
    );
}

#[test]
fn every_shot_has_its_light_and_dark_image_and_no_other_file_is_there() {
    let folder = workspace().join(IMAGES);
    let mut images = BTreeSet::new();
    for shot in shots() {
        assert!(!shot.route.is_empty(), "{} names its route", shot.image);
        for (_, suffix) in THEMES {
            let file = output(shot.image, suffix);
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
            "{} is no shot's image: remove it",
            entry.display()
        );
    }
}
