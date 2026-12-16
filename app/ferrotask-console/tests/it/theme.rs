// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Every page is drawn in FerroTASK's brand theme, Emerald & Iron, which
//! FerroUI ships and the console serves from its own origin.

use ferrohealth_ui::serve::Assets;
use ferrohealth_ui::style::Brand;
use http::StatusCode;

use crate::halts::mount_halts;
use crate::support::{Console, FIRST_TOKEN};

/// Asserts `body` links FerroTASK's theme and no other brand's.
fn assert_ferrotask_theme(page: &str, body: &str) {
    let ours = Assets::of(Brand::Task).theme();
    assert!(
        body.contains(&format!("href=\"{ours}\"")),
        "{page} links {ours}"
    );
    for brand in Brand::ALL.into_iter().filter(|brand| *brand != Brand::Task) {
        let theirs = Assets::of(brand).theme();
        assert!(!body.contains(&theirs), "{page} links {theirs}");
    }
}

#[tokio::test]
async fn a_signed_in_page_is_drawn_in_the_ferrotask_theme() {
    let console = Console::start().await;
    mount_halts(&console).await;
    let cookie = console.sign_in("Operator One", FIRST_TOKEN).await;
    let (response, body) = console.get("/halts", &cookie).await;
    assert_eq!(StatusCode::OK, response.status());
    assert_ferrotask_theme("the halts page", &body);
}

#[tokio::test]
async fn the_sign_in_page_is_drawn_in_the_ferrotask_theme() {
    let console = Console::start().await;
    let (response, body) = console.get("/sign-in", "").await;
    assert_eq!(StatusCode::OK, response.status());
    assert_ferrotask_theme("the sign-in page", &body);
}

#[tokio::test]
async fn the_linked_theme_is_ferroui_s_ferrotask_theme() {
    let console = Console::start().await;
    let (response, body) = console.get(&Assets::of(Brand::Task).theme(), "").await;
    assert_eq!(StatusCode::OK, response.status());
    assert_eq!(
        Brand::Task.theme(),
        body,
        "the console serves FerroUI's FerroTASK theme unchanged"
    );
}
