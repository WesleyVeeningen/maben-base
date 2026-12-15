//! Reading GitHub's "latest release" answer. Ported from ReleaseFeedTests and ReleaseFeedSafetyTests, with the
//! Windows update file, plus the addresses a Windows HTTP client reads differently.

use base_core::release_feed::{NoteRun, ReleaseFeed};

const SAMPLE: &str = r#"{"tag_name":"v1.2","draft":false,"prerelease":false,"html_url":"https://github.com/maxbenschop/maben-base/releases/tag/v1.2","body":"- Faster grids","assets":[{"name":"Maben-Base.zip","browser_download_url":"https://github.com/maxbenschop/maben-base/releases/download/v1.2/Maben-Base.zip"},{"name":"Maben-Base-Windows.zip","browser_download_url":"https://github.com/maxbenschop/maben-base/releases/download/v1.2/Maben-Base-Windows.zip"}]}"#;

const DOWNLOAD: &str = "https://github.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip";
const PAGE: &str = "https://github.com/maxbenschop/maben-base/releases/tag/v0.3";

fn feed(zip: &str, page: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "tag_name": "v0.3", "draft": false, "prerelease": false, "html_url": page, "body": "- Fix",
        "assets": [{"name": "Maben-Base-Windows.zip", "browser_download_url": zip}]
    }))
    .unwrap()
}

#[test]
fn parses_a_published_release() {
    let release = ReleaseFeed::parse(SAMPLE.as_bytes()).unwrap();
    assert_eq!(release.version, "1.2");
    assert_eq!(release.zip, "https://github.com/maxbenschop/maben-base/releases/download/v1.2/Maben-Base-Windows.zip");
    assert_eq!(release.notes, "- Faster grids");
    assert_eq!(release.page, "https://github.com/maxbenschop/maben-base/releases/tag/v1.2");
}

#[test]
fn ignores_drafts_prereleases_and_releases_without_the_zip() {
    for (a, b) in [
        (r#""draft":false"#, r#""draft":true"#),
        (r#""prerelease":false"#, r#""prerelease":true"#),
        (r#""name":"Maben-Base-Windows.zip""#, r#""name":"Other.zip""#),
        (
            "https://github.com/maxbenschop/maben-base/releases/download/v1.2/Maben-Base-Windows",
            "http://github.com/maxbenschop/maben-base/releases/download/v1.2/Maben-Base-Windows",
        ),
    ] {
        assert!(ReleaseFeed::parse(SAMPLE.replace(a, b).as_bytes()).is_none(), "{b}");
    }
    assert!(ReleaseFeed::parse(b"not json").is_none());
}

#[test]
fn version_order() {
    assert!(ReleaseFeed::is_newer("1.10", "1.9"));
    assert!(ReleaseFeed::is_newer("1.0.1", "1.0"));
    assert!(ReleaseFeed::is_newer("0.2", "0.1"));
    assert!(!ReleaseFeed::is_newer("1.0", "1.0"));
    assert!(!ReleaseFeed::is_newer("1.0", "1.0.0"));
    assert!(!ReleaseFeed::is_newer("0.9", "1.0"));
}

#[test]
fn only_downloads_this_repositorys_release_from_github() {
    assert_eq!(ReleaseFeed::parse(&feed(DOWNLOAD, PAGE)).unwrap().zip, DOWNLOAD);
    for zip in [
        "http://github.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://example.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com.example.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com@example.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com:8443/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com/someone/else/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com/maxbenschop/maben-base/releases/download/../../../../someone/else/releases/download/v1/Maben-Base-Windows.zip",
        "https://github.com/maxbenschop/maben-base/releases/download/%2e%2e/%2e%2e/x/Maben-Base-Windows.zip",
        "https://github.com/maxbenschop/maben-base/archive/Maben-Base-Windows.zip",
        "file:///tmp/Maben-Base-Windows.zip",
    ] {
        assert!(ReleaseFeed::parse(&feed(zip, PAGE)).is_none(), "{zip}");
    }
}

#[test]
fn a_download_address_a_windows_client_reads_differently_is_refused() {
    // HTTP clients on Windows follow the browser rules: a backslash is a slash, and tabs and line breaks are
    // dropped before `..` is worked out. So these reach another repository even though their parts look harmless.
    for zip in [
        r"https://github.com/maxbenschop/maben-base/releases/download/..\..\..\..\someone\else\releases\download\v1/Maben-Base-Windows.zip",
        "https://github.com/maxbenschop/maben-base/releases/download/.\t./.\n./someone/else/Maben-Base-Windows.zip",
        r"https://github.com\@example.com/maxbenschop/maben-base/releases/download/v0.3/Maben-Base-Windows.zip",
        "https://github.com/maxbenschop/maben-base/releases/download/v0.3/Maben Base.zip",
    ] {
        assert!(ReleaseFeed::parse(&feed(zip, PAGE)).is_none(), "{zip:?}");
        assert!(!ReleaseFeed::is_on_github(zip), "{zip:?}");
    }
    assert!(ReleaseFeed::is_on_github("https://GitHub.com:443/maxbenschop/maben-base/releases"));
}

#[test]
fn only_opens_a_release_page_on_github() {
    assert_eq!(ReleaseFeed::parse(&feed(DOWNLOAD, PAGE)).unwrap().page, PAGE);
    for page in [
        "http://github.com/maxbenschop/maben-base/releases/tag/v0.3",
        "https://example.com/phish",
        "file:///C:/Windows/System32/calc.exe",
        "ms-settings:privacy",
    ] {
        let release = ReleaseFeed::parse(&feed(DOWNLOAD, page)).unwrap();
        assert_eq!(release.page, "https://github.com/maxbenschop/maben-base/releases", "{page}");
    }
}

#[test]
fn release_notes_only_link_over_https() {
    let notes = "- [Docs](https://base.maben.gg/changelog) [plain](http://example.com) [file](file:///etc/passwd) [prefs](ms-settings:privacy)";
    let runs = ReleaseFeed::notes_text(notes);
    let links: Vec<&str> = runs.iter().filter_map(|r| r.link.as_deref()).collect();
    assert_eq!(links, ["https://base.maben.gg/changelog"]);
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(text, "- Docs plain file prefs", "a link that isn't https stays as plain text");
}

#[test]
fn release_notes_keep_bold_italic_and_code() {
    let runs = ReleaseFeed::notes_text("**Faster** grids, *new* `\\d` and 2 * 3 \\*literal\\*\n- next");
    let run = |text: &str| runs.iter().find(|r| r.text == text).unwrap_or_else(|| panic!("{text} in {runs:?}"));
    assert!(run("Faster").bold);
    assert!(run("new").italic);
    assert!(run("\\d").code, "a backslash inside code stays");
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(text, "Faster grids, new \\d and 2 * 3 *literal*\n- next");
    assert_eq!(ReleaseFeed::notes_text("plain"), [NoteRun { text: "plain".into(), ..Default::default() }]);
}
