// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The headless Chrome the journeys and the screenshots drive: a session
//! through a chromedriver of its own (`chromedriver`), spoken to over the
//! W3C `WebDriver` protocol and chromedriver's `DevTools` Protocol endpoint
//! with the console's own HTTP client. Every step waits for the page to be
//! ready (loaded, its heading drawn, its fonts loaded and FerroUI's loader
//! done), and a press waits for the document it loads, never a timer. No
//! specification governs this harness: our own design, after FerroPIX's and
//! FerroSMART's.

#![expect(
    clippy::disallowed_types,
    reason = "the WebDriver and DevTools Protocol commands the browser takes are JSON, their wire form"
)]

pub(crate) mod chromedriver;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::json;

use crate::browser::chromedriver::{CHROME_ENV, Chromedriver, installed};

/// The cookies of a session and of a pending sign-in the console sets,
/// without the `__Host-` prefix of a console on HTTPS.
const SESSION_COOKIES: [&str; 2] = ["ferrotask_console_session", "ferrotask_console_sign_in"];

/// How long a wait keeps trying before the journey fails.
pub(crate) const WAIT: Duration = Duration::from_secs(30);

/// How often a wait reads the page again.
const POLL: Duration = Duration::from_millis(100);

/// The height of the window a page is laid out in before its full height is
/// measured.
pub(crate) const HEIGHT: u32 = 900;

/// The tallest screenshot, so a page that grows without bound stays a file
/// the repository can hold.
const TALLEST: u32 = 8000;

/// The width the browser starts at, in CSS pixels.
pub(crate) const WIDE: u32 = 1440;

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

/// Sets a mark on the window and clicks the element `arguments[0]`
/// selects, answering whether there was one. The mark survives only while
/// no new document replaced the window (the HTML Living Standard,
/// "Navigating across documents", gives each loaded document a new
/// `Window`).
const PRESS: &str = r"
const element = document.querySelector(arguments[0]);
if (element === null) { return false; }
window.__ferrotaskKept = true;
element.click();
return true;
";

/// Whether the mark [`PRESS`] set is gone, so a new document loaded.
const REPLACED: &str = "return window.__ferrotaskKept !== true;";

/// The workspace root.
pub(crate) fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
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

/// A headless Chrome session through a chromedriver of its own.
pub(crate) struct Browser {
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
    /// Starts the session in a window [`WIDE`] by [`HEIGHT`].
    #[expect(
        clippy::disallowed_methods,
        reason = "a test-run switch is an environment variable of the test runner, which is no configuration"
    )]
    pub(crate) async fn start() -> Self {
        // NOTE: Chrome's headless mode (developer.chrome.com/docs/chromium/headless):
        // a container has neither the kernel sandbox nor a large `/dev/shm`.
        let mut options = json!({ "args": [
            "--headless=new",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            format!("--window-size={WIDE},{HEIGHT}"),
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
        let browser = Self {
            http,
            session: format!("{endpoint}/session/{id}"),
            _chromedriver: chromedriver,
        };
        browser.window(WIDE, HEIGHT).await;
        browser
    }

    /// Runs `script` in the page with `args` and answers what it returns.
    pub(crate) async fn execute(&self, script: &str, args: &[&str]) -> serde_json::Value {
        webdriver(
            self.http
                .post(format!("{}/execute/sync", self.session))
                .json(&json!({ "script": script, "args": args })),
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

    /// Lays the page out in a window `width` by `height` CSS pixels.
    pub(crate) async fn window(&self, width: u32, height: u32) {
        self.devtools(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )
        .await;
    }

    /// Has the browser report `theme` as the system's colour scheme, which
    /// the console's default theme follows.
    pub(crate) async fn scheme(&self, theme: &str) {
        self.devtools(
            "Emulation.setEmulatedMedia",
            json!({ "features": [{ "name": "prefers-color-scheme", "value": theme }] }),
        )
        .await;
    }

    /// Hands the browser the session or pending sign-in cookie `cookie`
    /// (`name=value`) for the console at `origin`, after taking away any it
    /// held, and holds none when `cookie` is empty.
    pub(crate) async fn session(&self, origin: &str, cookie: &str) {
        let url = format!("{origin}/");
        for name in SESSION_COOKIES {
            self.devtools("Network.deleteCookies", json!({ "name": name, "url": url }))
                .await;
        }
        if let Some((name, value)) = cookie.split_once('=') {
            self.devtools(
                "Network.setCookie",
                json!({ "name": name, "value": value, "url": url, "httpOnly": true }),
            )
            .await;
        }
    }

    /// Waits until `script` answers `true` and the page is ready, failing
    /// with `what` after [`WAIT`].
    async fn until(&self, script: &str, what: &str) {
        let started = Instant::now();
        while self.execute(script, &[]).await != json!(true)
            || self.execute(READY, &[]).await != json!(true)
        {
            assert!(started.elapsed() <= WAIT, "{what} is never ready");
            tokio::time::sleep(POLL).await;
        }
    }

    /// Opens `address` and waits for the page to be ready.
    pub(crate) async fn open(&self, address: &str) {
        webdriver(
            self.http
                .post(format!("{}/url", self.session))
                .json(&json!({ "url": address })),
            address,
        )
        .await;
        self.until("return true;", address).await;
    }

    /// Clicks the element `selector` names and waits for the document the
    /// click loads.
    pub(crate) async fn press(&self, selector: &str, what: &str) {
        assert_eq!(
            json!(true),
            self.execute(PRESS, &[selector]).await,
            "{what} is on the page"
        );
        self.until(REPLACED, what).await;
    }

    /// The address of the page in front of the browser.
    pub(crate) async fn address(&self) -> String {
        let url = webdriver(
            self.http.get(format!("{}/url", self.session)),
            "the address",
        )
        .await;
        url.as_str()
            .unwrap_or_else(|| panic!("the address is no text: {url}"))
            .to_owned()
    }

    /// The text `script` answers.
    pub(crate) async fn text(&self, script: &str, args: &[&str]) -> String {
        let value = self.execute(script, args).await;
        value
            .as_str()
            .unwrap_or_else(|| panic!("{script} answered no text: {value}"))
            .to_owned()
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

    /// Writes the page in front of the browser at `width` and its full
    /// height to `file`.
    pub(crate) async fn capture(&self, file: &Path, width: u32) {
        self.window(width, HEIGHT).await;
        let height = self.content_height().await;
        self.window(width, height).await;
        self.execute("window.scrollTo(0, 0); return 'top';", &[])
            .await;
        let shot = webdriver(
            self.http.get(format!("{}/screenshot", self.session)),
            "a screenshot",
        )
        .await;
        let png = STANDARD
            .decode(shot.as_str().expect("the screenshot is base64 text"))
            .unwrap_or_else(|error| panic!("decoding {}: {error}", file.display()));
        self.window(width, HEIGHT).await;
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)
                .unwrap_or_else(|error| panic!("creating {}: {error}", folder.display()));
        }
        std::fs::write(file, png)
            .unwrap_or_else(|error| panic!("writing {}: {error}", file.display()));
    }

    /// Ends the session, which closes the browser.
    pub(crate) async fn quit(self) {
        webdriver(self.http.delete(&self.session), "the session's end").await;
    }
}
