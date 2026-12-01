//! Apps through Pipedream: one web tool whose actions are named `<app>-<action>`. An app's name uses
//! underscores and never a hyphen, so the text before an action's first hyphen is its app, and the apps a
//! person picked on Pipedream's page are the apps found in the tool's list of actions. A few apps are
//! instead connected straight (`DIRECT`), each an ordinary web tool at the vendor's own link.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use crate::fetch;

/// The Pipedream tool's link.
pub const PIPEDREAM: &str = "https://mcp.pipedream.net/v2";

/// Whether `link` is the link `known`, a trailing slash aside.
pub fn same_link(link: &str, known: &str) -> bool {
    link.trim().trim_end_matches('/') == known
}

/// Whether a tool at `link` is Pipedream.
pub fn is_pipedream(link: &str) -> bool {
    same_link(link, PIPEDREAM)
}

/// Apps Gathr connects to straight, at the vendor's own tool server, with no Pipedream: each app's
/// name, its name in the window, its link and its logo, Pipedream's, shown only while Pipedream is
/// connected.
pub const DIRECT: [(&str, &str, &str, &str); 4] = [
    (
        "dropbox",
        "Dropbox",
        "https://mcp.dropbox.com/mcp",
        "https://assets.pipedream.net/s.v0/app_XGehk1/logo/orig",
    ),
    (
        "jira",
        "Jira",
        "https://mcp.atlassian.com/v1/mcp",
        "https://assets.pipedream.net/s.v0/app_mArhw1/logo/orig",
    ),
    (
        "linear",
        "Linear",
        "https://mcp.linear.app/mcp",
        "https://assets.pipedream.net/s.v0/app_X7Lh0L/logo/orig",
    ),
    (
        "notion",
        "Notion",
        "https://mcp.notion.com/mcp",
        "https://assets.pipedream.net/s.v0/app_X7Lhxr/logo/orig",
    ),
];

/// Whether a tool at `link` is one of the direct apps.
pub fn is_direct(link: &str) -> bool {
    DIRECT.iter().any(|(_, _, known, _)| same_link(link, known))
}

/// Gathr's list of apps, in the order cards show them: each app's name at Pipedream, its name in the
/// window and its logo, which Pipedream serves with no sign-in.
pub const LISTED: [(&str, &str, &str); 18] = [
    (
        "gmail",
        "Gmail",
        "https://assets.pipedream.net/s.v0/app_OQYhq7/logo/orig",
    ),
    (
        "google_calendar",
        "Google Calendar",
        "https://assets.pipedream.net/s.v0/app_13Gh2V/logo/orig",
    ),
    (
        "google_drive",
        "Google Drive",
        "https://assets.pipedream.net/s.v0/app_1lxhk1/logo/orig",
    ),
    (
        "google_docs",
        "Google Docs",
        "https://assets.pipedream.net/s.v0/app_1pbh98/logo/orig",
    ),
    (
        "google_sheets",
        "Google Sheets",
        "https://assets.pipedream.net/s.v0/app_168hvn/logo/orig",
    ),
    (
        "google_cloud",
        "Google Cloud",
        "https://assets.pipedream.net/s.v0/app_mvNhoj/logo/orig",
    ),
    (
        "microsoft_outlook",
        "Outlook Email",
        "https://assets.pipedream.net/s.v0/app_XbPhEP/logo/orig",
    ),
    (
        "microsoft_outlook_calendar",
        "Outlook Calendar",
        "https://assets.pipedream.net/s.v0/app_02h9Gg/logo/orig",
    ),
    (
        "microsoft_teams",
        "Microsoft Teams",
        "https://assets.pipedream.net/s.v0/app_1M0hlk/logo/orig",
    ),
    (
        "zoom",
        "Zoom",
        "https://assets.pipedream.net/s.v0/app_m5ghAd/logo/orig",
    ),
    (
        "zoom_admin",
        "Zoom Admin",
        "https://assets.pipedream.net/s.v0/app_13GhxE/logo/orig",
    ),
    (
        "github",
        "GitHub",
        "https://assets.pipedream.net/s.v0/app_OrZhaO/logo/orig",
    ),
    (
        "salesforce_rest_api",
        "Salesforce",
        "https://assets.pipedream.net/s.v0/app_OrZhD7/logo/orig",
    ),
    (
        "openai",
        "ChatGPT",
        "https://assets.pipedream.net/s.v0/app_mWnhBo/logo/orig",
    ),
    (
        "anthropic",
        "Claude",
        "https://assets.pipedream.net/s.v0/app_1dBhqA/logo/orig",
    ),
    (
        "discord",
        "Discord",
        "https://assets.pipedream.net/s.v0/app_13GhGn/logo/orig",
    ),
    (
        "reddit",
        "Reddit",
        "https://assets.pipedream.net/s.v0/app_mo7hbd/logo/orig",
    ),
    (
        "telegram_bot_api",
        "Telegram",
        "https://assets.pipedream.net/s.v0/app_OD5hL6/logo/orig",
    ),
];

/// The app an action belongs to: the text before its first hyphen.
pub fn app_of(action: &str) -> Option<&str> {
    action.split_once('-').map(|(app, _)| app)
}

/// The page where a person connects the app's own account at Pipedream.
pub fn account_page(app: &str) -> String {
    format!("https://mcp.pipedream.com/app/{app}")
}

/// An app's name and logo, as listed or as Pipedream's site gives them.
pub type Named = (String, Option<String>);

/// Apps not on the list, as asked of Pipedream's site once; kept until the service stops.
static ASKED: Mutex<Option<HashMap<String, Named>>> = Mutex::new(None);

/// The app's name and logo: from the list, else asked once of Pipedream's site, whose address is its
/// own and undocumented. When that fails, the name is the app's with each word capitalised, and no logo.
/// Asking may run curl: never on the writer's thread.
pub fn named(app: &str) -> Named {
    if let Some((_, name, logo)) = LISTED.iter().find(|(a, _, _)| *a == app) {
        return (name.to_string(), Some(logo.to_string()));
    }
    let kept = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(named) = kept.as_ref().and_then(|all| all.get(app).cloned()) {
        return named;
    }
    drop(kept);
    static NEVER: AtomicBool = AtomicBool::new(false);
    let url = format!("https://mcp.pipedream.com/api/app/{app}");
    let site = fetch::fetch(&url, fetch::Redirects::Refused, &NEVER)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let text = |key: &str| {
        let value = site.as_ref()?.get(key)?.as_str()?.trim();
        Some(value.to_string()).filter(|v| !v.is_empty())
    };
    let named = match text("name") {
        Some(name) => (name, text("img_src")),
        None => (spelled(app), None),
    };
    ASKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(app.to_string(), named.clone());
    named
}

/// `google_ads` as "Google Ads".
fn spelled(app: &str) -> String {
    let words = app.split('_').filter(|w| !w.is_empty()).map(|word| {
        let mut letters = word.chars();
        letters.next().map_or(String::new(), |first| {
            first.to_uppercase().chain(letters).collect()
        })
    });
    words.collect::<Vec<_>>().join(" ")
}
