//! `ReleaseFeed` from ReleaseFeed.swift: reading the GitHub "latest release" answer. Kept here, without networking,
//! so it is tested.

use serde_json::Value;

use crate::connection::UrlParts;

pub struct ReleaseFeed;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// The update file, on this repository's releases on github.com.
    pub zip: String,
    /// The page to open in the browser, always on github.com.
    pub page: String,
}

/// A piece of the release notes with one look. `link` is only ever an `https` address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteRun {
    pub text: String,
    pub link: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

impl ReleaseFeed {
    pub const REPOSITORY: &str = "maxbenschop/maben-base";
    pub const URL: &str = "https://api.github.com/repos/maxbenschop/maben-base/releases/latest";
    /// The file in each release that installed copies on Windows update from.
    pub const ASSET_NAME: &str = "Maben-Base-Windows.zip";
    pub const RELEASES_PAGE: &str = "https://github.com/maxbenschop/maben-base/releases";

    /// None for anything that isn't a published release with the update file attached. What the feed says is only
    /// data: the update is downloaded from this repository's releases on github.com and nowhere else.
    pub fn parse(data: &[u8]) -> Option<Release> {
        let json: Value = serde_json::from_slice(data).ok()?;
        let tag = json["tag_name"].as_str()?;
        if json["draft"].as_bool() == Some(true) || json["prerelease"].as_bool() == Some(true) {
            return None;
        }
        let asset = json["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(Self::ASSET_NAME))?;
        let zip = asset["browser_download_url"].as_str()?;
        let prefix = format!("/{}/releases/download/", Self::REPOSITORY);
        if !Self::is_on_github(zip) || !UrlParts::parse(zip)?.path.starts_with(&prefix) {
            return None;
        }
        let version = tag.strip_prefix('v').unwrap_or(tag);
        // The page is opened in the browser, so it is this repository's own releases page unless GitHub names
        // another of its pages.
        let page = json["html_url"].as_str().filter(|p| Self::is_on_github(p)).unwrap_or(Self::RELEASES_PAGE);
        Some(Release {
            version: version.to_string(),
            notes: json["body"].as_str().unwrap_or("").to_string(),
            zip: zip.to_string(),
            page: page.to_string(),
        })
    }

    /// An `https://github.com/…` address, without a user part, another port or `..` in its path. Also without a
    /// backslash, a space or a control character: an HTTP client on Windows reads a backslash as a slash and drops
    /// tabs and line breaks, so `..\..` or `.\t.` would climb out of the path that was checked here.
    pub fn is_on_github(url: &str) -> bool {
        if url.chars().any(|c| c == '\\' || c.is_whitespace() || c.is_control()) {
            return false;
        }
        let Some(parts) = UrlParts::parse(url) else { return false };
        parts.scheme.eq_ignore_ascii_case("https")
            && parts.host.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
            && parts.user.is_none()
            && parts.port.unwrap_or(443) == 443
            && !parts.path_components().contains(&"..")
    }

    /// Numeric comparison of dotted versions: 1.10 > 1.9, 1.0.1 > 1.0.
    pub fn is_newer(a: &str, b: &str) -> bool {
        let numbers = |v: &str| v.split('.').map(|p| p.parse::<i64>().unwrap_or(0)).collect::<Vec<_>>();
        let (x, y) = (numbers(a), numbers(b));
        for i in 0..x.len().max(y.len()) {
            let (l, r) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
            if l != r {
                return l > r;
            }
        }
        false
    }

    /// The release notes for display: inline Markdown (links, bold, italic, code), with every line and space kept as
    /// written. They come from the network, so a link in them only works when it is `https`; any other link is shown
    /// as plain text.
    pub fn notes_text(notes: &str) -> Vec<NoteRun> {
        let chars: Vec<char> = notes.chars().collect();
        let mut runs = Vec::new();
        inline(&chars, &NoteRun::default(), &mut runs);
        runs
    }
}

/// Adds text with a look, joined to the run before when that one looks the same.
fn push(runs: &mut Vec<NoteRun>, text: &str, look: &NoteRun) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.link == look.link && (last.bold, last.italic, last.code) == (look.bold, look.italic, look.code) {
            last.text += text;
            return;
        }
    }
    runs.push(NoteRun { text: text.to_string(), ..look.clone() });
}

fn inline(chars: &[char], look: &NoteRun, runs: &mut Vec<NoteRun>) {
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // A backslash before punctuation makes it plain text.
        if c == '\\' && chars.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) {
            plain.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some((code, end)) = code_span(chars, i) {
                push(runs, &std::mem::take(&mut plain), look);
                push(runs, &code, &NoteRun { code: true, ..look.clone() });
                i = end;
                continue;
            }
        }
        let image = c == '!' && chars.get(i + 1) == Some(&'[');
        if c == '[' || image {
            if let Some((label, destination, end)) = link(chars, if image { i + 1 } else { i }) {
                push(runs, &std::mem::take(&mut plain), look);
                // An image is shown as its text: nothing is loaded from the notes.
                let https =
                    !image && UrlParts::parse(&destination).is_some_and(|u| u.scheme.eq_ignore_ascii_case("https"));
                let link = if https { Some(destination) } else { look.link.clone() };
                inline(label, &NoteRun { link, ..look.clone() }, runs);
                i = end;
                continue;
            }
        }
        if c == '*' || c == '_' {
            if let Some((inner, n, end)) = emphasis(chars, i) {
                push(runs, &std::mem::take(&mut plain), look);
                let bold = look.bold || n >= 2;
                let italic = look.italic || n != 2;
                inline(inner, &NoteRun { bold, italic, ..look.clone() }, runs);
                i = end;
                continue;
            }
        }
        plain.push(c);
        i += 1;
    }
    push(runs, &plain, look);
}

/// `` `x` `` at `start`: the code and where it ends. The closing backticks are as many as the opening ones.
fn code_span(chars: &[char], start: usize) -> Option<(String, usize)> {
    let ticks = chars[start..].iter().take_while(|c| **c == '`').count();
    let mut j = start + ticks;
    while j < chars.len() {
        if chars[j] == '`' {
            let run = chars[j..].iter().take_while(|c| **c == '`').count();
            if run == ticks {
                let mut code: String = chars[start + ticks..j].iter().collect();
                if code.len() > 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                    code = code[1..code.len() - 1].to_string();
                }
                return Some((code, j + run));
            }
            j += run;
        } else {
            j += 1;
        }
    }
    None
}

/// `[label](destination)` at `start`: the label, the destination and where it ends.
fn link(chars: &[char], start: usize) -> Option<(&[char], String, usize)> {
    let close = matching(chars, start, '[', ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = matching(chars, close + 1, '(', ')')?;
    let inside: String = chars[close + 2..end].iter().collect();
    let inside = inside.trim();
    let destination = match inside.strip_prefix('<') {
        Some(rest) => rest.split('>').next().unwrap_or(""),
        None => inside.split_whitespace().next().unwrap_or(""),
    };
    Some((&chars[start + 1..close], destination.to_string(), end + 1))
}

/// Where the bracket that closes the one at `start` is, skipping escaped ones.
fn matching(chars: &[char], start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    let mut j = start;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 1,
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            '\n' if chars.get(j + 1) == Some(&'\n') => return None,
            _ => {}
        }
        j += 1;
    }
    None
}

/// `*x*`, `**x**`, `***x***` (or with `_`) at `start`: the text inside, how many marks, and where it ends. The marks
/// hug the text, so `2 * 3` stays as it is, and `_` inside a word (snake_case) isn't a mark.
fn emphasis(chars: &[char], start: usize) -> Option<(&[char], usize, usize)> {
    let mark = chars[start];
    let n = chars[start..].iter().take_while(|c| **c == mark).count();
    if n > 3 || chars.get(start + n).is_none_or(|c| c.is_whitespace()) {
        return None;
    }
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    if mark == '_' && start > 0 && word(chars.get(start - 1)) {
        return None;
    }
    let mut j = start + n;
    while j < chars.len() {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == mark {
            let run = chars[j..].iter().take_while(|c| **c == mark).count();
            let after = chars.get(j + run);
            if run == n && !chars[j - 1].is_whitespace() && !(mark == '_' && word(after)) {
                return Some((&chars[start + n..j], n, j + run));
            }
            j += run;
        } else {
            j += 1;
        }
    }
    None
}
