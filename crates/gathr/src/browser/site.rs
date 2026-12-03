//! The site an agent's browser step is on, for an ask about it: one Allow covers a site for that agent
//! in that chat (`approvals::Cover::Site`). A site is a host, in lower case: another host, a subdomain
//! too, is another site.

use serde_json::Value;

use crate::claude::command::ASKED_TOOLS;

/// Where a browser step acts.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// The site of the address it goes to; none for a page with no site, as a blank one.
    At(Option<String>),
    /// In a page with no address of its own: the page by its id, else the one the agent used last.
    Page(Option<String>),
}

/// Where the step an engine asks about acts, when it is one of Gathr's browser tools that ask.
pub fn asked(tool: &str, input: &Value) -> Option<Step> {
    let name = tool.strip_prefix("mcp__gathr__")?;
    if !name.starts_with("browser_") || !ASKED_TOOLS.contains(&name) {
        return None;
    }
    // A move back, forward or reload is in the page, whatever address is given too, as the tool reads it.
    let typed = input["address"].as_str().filter(|a| !a.trim().is_empty());
    Some(match typed {
        Some(typed) if input["go"].is_null() => {
            Step::At(super::address::address(typed).and_then(|url| site(&url)))
        }
        _ => Step::Page(input["page"].as_str().map(|p| p.trim().to_string())),
    })
}

/// The site of an address: its host in lower case, without its port. None for one without a host.
pub fn site(url: &str) -> Option<String> {
    let (_, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = match host.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next()?),
        None => host.split(':').next()?.to_string(),
    };
    let host = host.trim_end_matches('.').to_lowercase();
    (!host.is_empty() && host != "[]").then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_site_is_the_host_alone() {
        for (url, host) in [
            (
                "https://Dev12345.Example.com/now/nav?x=1",
                "dev12345.example.com",
            ),
            ("http://127.0.0.1:8001/a", "127.0.0.1"),
            (
                "https://kit:pw@orders.example.com:8443#top",
                "orders.example.com",
            ),
            (
                "https://orders.example.com@elsewhere.example/",
                "elsewhere.example",
            ),
            (
                "https://elsewhere.example\\@orders.example.com/",
                "elsewhere.example",
            ),
            ("http://[::1]:3000/", "[::1]"),
        ] {
            assert_eq!(site(url).as_deref(), Some(host), "{url}");
        }
        for none in ["about:blank", "", "file:///C:/x.html", "data:text/html,hi"] {
            assert_eq!(site(none), None, "{none}");
        }
    }

    #[test]
    fn an_open_is_on_its_address_site_and_a_move_in_its_page() {
        let tool = "mcp__gathr__browser_open";
        let at = |input| asked(tool, &input);
        let host = |h: &str| Some(Step::At(Some(h.to_string())));
        assert_eq!(
            at(json!({ "address": "orders.example.com/x" })),
            host("orders.example.com")
        );
        assert_eq!(
            at(json!({ "address": "export of orders" })),
            host("www.bing.com"),
            "a search"
        );
        assert_eq!(
            at(json!({ "address": "file:///C:/made-up/a.html" })),
            Some(Step::At(None))
        );
        let back = json!({ "address": "orders.example.com", "go": "back", "page": " p1 " });
        assert_eq!(at(back), Some(Step::Page(Some("p1".into()))));
        assert_eq!(at(json!({ "go": "reload" })), Some(Step::Page(None)));
        // The steps that act are in a page, with no address of their own.
        for (tool, input) in [
            (
                "mcp__gathr__browser_click",
                json!({ "ref": "e3", "page": "p1" }),
            ),
            (
                "mcp__gathr__browser_type",
                json!({ "ref": "e4", "text": "x", "page": "p1" }),
            ),
            (
                "mcp__gathr__browser_script",
                json!({ "script": "1", "page": "p1" }),
            ),
            (
                "mcp__gathr__browser_attach",
                json!({ "ref": "e5", "file": "C:\\made-up\\list.pdf", "page": "p1" }),
            ),
        ] {
            assert_eq!(
                asked(tool, &input),
                Some(Step::Page(Some("p1".into()))),
                "{tool}"
            );
        }
        let never = [
            ("mcp__gathr__browser_read", json!({})),
            ("mcp__gathr__terminal_run", json!({})),
        ];
        for (tool, input) in never {
            assert_eq!(asked(tool, &input), None, "{tool}");
        }
    }
}
