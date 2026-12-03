//! What is typed as an address, by the person in the Browser tab or by an agent's `browser_open`.

/// Schemes read as an address even without `//` after the colon. Any other `word:` is words or a site.
const SCHEMES: [&str; 10] = [
    "about",
    "blob",
    "chrome",
    "data",
    "edge",
    "file",
    "javascript",
    "mailto",
    "tel",
    "view-source",
];

/// What was typed as an address: a web address as typed, a site's name made one, and any other
/// words searched for with Bing. `None` for a file's path or an address of another kind, which the
/// browser neither opens nor searches for: a path on the person's computer must never go to a
/// search engine.
pub(super) fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let lower = typed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || typed.is_empty() {
        return Some(typed.to_string());
    }
    if path(typed) || other(&lower) {
        return None;
    }
    let host = typed.split(['/', '?', '#']).next().unwrap_or_default();
    let local = ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .any(|l| host.starts_with(l));
    let named = host.contains('.') && !host.starts_with('.') && !host.ends_with('.');
    if !typed.contains(char::is_whitespace) && (local || named) {
        let scheme = if local { "http" } else { "https" };
        return Some(format!("{scheme}://{typed}"));
    }
    let mut q = String::new();
    for byte in typed.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                q.push(byte as char)
            }
            b' ' => q.push('+'),
            _ => q.push_str(&format!("%{byte:02X}")),
        }
    }
    Some(format!("https://www.bing.com/search?q={q}"))
}

/// A file's path: after a drive (`X:`), `~`, `.` or `..`, or nothing, a slash or backslash.
fn path(typed: &str) -> bool {
    let b = typed.as_bytes();
    let rest = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        &typed[2..]
    } else {
        ["..", "~", "."]
            .iter()
            .find_map(|p| typed.strip_prefix(p))
            .unwrap_or(typed)
    };
    rest.starts_with(['/', '\\'])
}

/// An address of another kind: `scheme://…`, or one of [`SCHEMES`] with something right after its colon.
fn other(lower: &str) -> bool {
    let Some((scheme, rest)) = lower.split_once(':') else {
        return false;
    };
    let named = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    named
        && (rest.starts_with("//")
            || SCHEMES.contains(&scheme) && rest.starts_with(|c: char| !c.is_whitespace()))
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn web_addresses_sites_and_words_are_read_as_before() {
        let search = |q: &str| format!("https://www.bing.com/search?q={q}");
        for (typed, url) in [
            ("", String::new()),
            ("   ", String::new()),
            (
                " https://orders.example.com/x ",
                "https://orders.example.com/x".into(),
            ),
            ("HTTP://example.com", "HTTP://example.com".into()),
            (
                "orders.example.com/x",
                "https://orders.example.com/x".into(),
            ),
            ("example.com:8080/x", "https://example.com:8080/x".into()),
            ("localhost:3000", "http://localhost:3000".into()),
            ("127.0.0.1:8001/a", "http://127.0.0.1:8001/a".into()),
            ("[::1]:3000", "http://[::1]:3000".into()),
            ("export of orders", search("export+of+orders")),
            ("error: no such file", search("error%3A+no+such+file")),
            ("data: science courses", search("data%3A+science+courses")),
            ("site:example.com rust", search("site%3Aexample.com+rust")),
            ("define:serendipity", search("define%3Aserendipity")),
            (
                "what is a file:// address",
                search("what+is+a+file%3A%2F%2F+address"),
            ),
        ] {
            assert_eq!(address(typed), Some(url), "{typed}");
        }
    }

    #[test]
    fn a_file_or_another_kind_of_address_is_neither_opened_nor_searched() {
        for typed in [
            "file:///X:/Made-up/Designs/a-notch.html#home",
            "FILE:///c:/a.html",
            "file:///C:/My Designs/a.html",
            "file:C:/a.html",
            "X:\\Made-up\\a.html",
            "x:/made-up/a.html",
            "C:\\My Designs\\a.html",
            "\\\\server\\share\\a.html",
            "/Users/kit/a.html",
            "~/a.html",
            "~\\a.html",
            "~/Library/Application Support/x",
            "./a.html",
            "..\\a.html",
            "chrome://settings",
            "edge://flags",
            "ftp://files.example.com/a",
            "vscode://file/a",
            "about:blank",
            "javascript:alert(1)",
            "data:text/html,<h1>Hi</h1>",
            "mailto:kit@example.com",
            "tel:5550100",
            "blob:https://example.com/a",
            "view-source:https://example.com",
        ] {
            assert_eq!(address(typed), None, "{typed}");
        }
    }
}
