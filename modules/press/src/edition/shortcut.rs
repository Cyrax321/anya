//! Deterministic shortcuts only for complete, unambiguous requests or clear
//! multi-clause prefixes ("open docs and type ...", "open blender, delete cube").
//! Also resolves installed Windows apps via `AppCatalog` so ANY installed app
//! launches in <25ms mid-sentence while the user is still speaking!
use platen::{AppCatalog, index::UiSnapshot};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct LocalLaunch {
    pub tool: &'static str,
    pub args: Value,
    /// True when the user's goal has more instructions after the launch (or is still streaming),
    /// so the harness must continue into the LLM loop after launching instead of calling Done.
    pub has_trailing_clause: bool,
}

fn command(goal: &str) -> String {
    let text = goal
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let mut rest = text.as_str().trim();
    loop {
        let before = rest;
        for prefix in [
            "uh, ",
            "uh ",
            "um, ",
            "um ",
            "erm, ",
            "erm ",
            "oh, ",
            "oh ",
            "hey, ",
            "hey ",
            "yo, ",
            "yo ",
            "bro, ",
            "bro ",
            "okay, ",
            "okay ",
            "ok, ",
            "ok ",
            "alright, ",
            "alright ",
            "cool, ",
            "cool ",
            "nice, ",
            "nice ",
            "yeah, ",
            "yeah ",
            "yes, ",
            "yes ",
            "so, ",
            "so ",
            "but, ",
            "but ",
            "and, ",
            "and ",
            "now, ",
            "now ",
            "again you ",
            "can you ",
            "could you ",
            "would you ",
            "please ",
            "just ",
        ] {
            if let Some(stripped) = rest.strip_prefix(prefix) {
                rest = stripped.trim_start();
            }
        }
        if rest == before {
            break;
        }
    }
    rest.to_string()
}

#[allow(dead_code)]
pub fn launch(goal: &str) -> Option<(&'static str, Value)> {
    launch_with_catalog(goal, None)
}

pub fn launch_with_catalog(
    goal: &str,
    apps: Option<&AppCatalog>,
) -> Option<(&'static str, Value)> {
    launch_with_catalog_state(goal, true, apps)
}

fn known_site_url(name: &str) -> Option<&'static str> {
    match name {
        "youtube" | "you tube" | "yt" => Some("https://www.youtube.com/"),
        "google docs" | "docs" | "google doc" => Some("https://docs.google.com/"),
        "google sheets" | "sheets" => Some("https://sheets.google.com/"),
        "google slides" | "slides" => Some("https://slides.google.com/"),
        "gmail" | "google mail" => Some("https://mail.google.com/"),
        "whatsapp" | "whats app" => Some("https://web.whatsapp.com/"),
        "x" | "twitter" => Some("https://x.com/"),
        "chatgpt" | "chat gpt" => Some("https://chatgpt.com/"),
        "claude" => Some("https://claude.ai/"),
        "gemini" => Some("https://gemini.google.com/"),
        "github" | "git hub" => Some("https://github.com/"),
        "google" => Some("https://www.google.com/"),
        "excalidraw" | "excaliber draw" | "excalibur draw" => {
            Some("https://excalidraw.com/")
        }
        "figma" => Some("https://www.figma.com/"),
        "krea" | "krea ai" => Some("https://www.krea.ai/"),
        "reddit" => Some("https://www.reddit.com/"),
        "linkedin" | "linked in" => Some("https://www.linkedin.com/"),
        "notion" => Some("https://www.notion.so/"),
        "vercel" => Some("https://vercel.com/"),
        "perplexity" => Some("https://www.perplexity.ai/"),
        "netflix" => Some("https://www.netflix.com/"),
        "twitch" => Some("https://www.twitch.tv/"),
        "instagram" => Some("https://www.instagram.com/"),
        "amazon" => Some("https://www.amazon.com/"),
        "wikipedia" => Some("https://www.wikipedia.org/"),
        "google drive" | "drive" => Some("https://drive.google.com/"),
        "google calendar" | "calendar" => Some("https://calendar.google.com/"),
        "google maps" | "maps" => Some("https://maps.google.com/"),
        "chess" | "chess.com" | "chess dot com" => Some("https://www.chess.com/"),
        "krillion" | "krillian" | "krilion" | "krilian" | "grillian" | "guralian"
        | "crillion" | "krillion game" => Some("https://krillion.io/"),
        _ => None,
    }
}

fn known_desktop_app(name: &str) -> Option<&'static str> {
    match name {
        "file explorer" | "my file explorer" | "explorer" | "files" => Some("explorer"),
        "calculator" | "calc" => Some("calculator"),
        "notepad" => Some("notepad"),
        "spotify" => Some("spotify"),
        "discord" => Some("discord"),
        "settings" => Some("settings"),
        "paint" | "ms paint" | "microsoft paint" => Some("paint"),
        "blender" => Some("blender"),
        "audacity" => Some("audacity"),
        "capcut" => Some("capcut"),
        "terminal" => Some("terminal"),
        "powershell" => Some("powershell"),
        "dia" | "dia browser" => Some("Dia"),
        _ => None,
    }
}

fn is_self_app_alias(name: &str) -> bool {
    let compact: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    matches!(compact.as_str(), "anya" | "anyaexe" | "anyaapp")
}

/// Instant target-return / tab-switch resolver for `"go back to whatsapp"`, `"return to youtube"`,
/// `"switch back to paint"`, `"switch to github"`, etc. NEVER fires browser Back (`alt+left`)
/// when a destination target is named; switches to the already-open tab or window instead!
fn switch_target_action(
    cmd: &str,
    is_final: bool,
    apps: Option<&AppCatalog>,
) -> Option<(&'static str, Value)> {
    let raw_target = [
        "go back to ",
        "back to ",
        "return to ",
        "switch back to ",
        "switch to ",
        "bring back ",
        "take me back to ",
        "jump back to ",
        "hop back to ",
        "go back on ",
        "back on ",
    ]
    .iter()
    .find_map(|prefix| cmd.strip_prefix(prefix))?
    .trim();

    if raw_target.is_empty()
        || raw_target.contains(" and ")
        || raw_target.contains(" then ")
        || raw_target.contains(", ")
        || raw_target.ends_with(" and")
        || raw_target.ends_with(" then")
        || raw_target.ends_with(',')
    {
        return None;
    }

    // "go back to the previous page" / "go back to last page" IS browser history Back!
    if matches!(
        raw_target,
        "previous page"
            | "the previous page"
            | "last page"
            | "the last page"
            | "previous"
            | "before"
    ) {
        return is_final.then(|| ("hotkey", json!({"keys": "alt+left"})));
    }

    let mut target = raw_target;
    for suffix in [
        " on my browser",
        " in my browser",
        " on browser",
        " in browser",
        " on the browser",
        " in the browser",
        " tab",
        " window",
        " page",
        " app",
        " please",
    ] {
        if let Some(stripped) = target.strip_suffix(suffix) {
            target = stripped.trim();
        }
    }
    if matches!(
        target,
        "browser" | "my browser" | "the browser" | "web browser"
    ) {
        return Some((
            "window_control",
            json!({"action": "focus", "title": "browser"}),
        ));
    }
    for leading in ["the ", "my "] {
        if let Some(stripped) = target.strip_prefix(leading) {
            target = stripped.trim();
        }
    }

    // Skip generic pronouns, STT mishearings like "our screen", and self ("Anya")
    if target.len() < 2
        || is_self_app_alias(target)
        || matches!(
            target,
            "it" | "that"
                | "this"
                | "there"
                | "here"
                | "where"
                | "screen"
                | "our screen"
                | "my screen"
                | "home"
                | "top"
                | "bottom"
                | "our"
                | "a"
                | "an"
        )
    {
        return None;
    }

    let site_url = known_site_url(target);
    let desktop_app = known_desktop_app(target);
    let catalog_app =
        if site_url.is_none() && desktop_app.is_none() && target.len() >= 4 {
            apps.and_then(|c| c.search(Some(target), 1).into_iter().next())
                .filter(|best| {
                    let b = best.name.to_ascii_lowercase();
                    b == target
                        || b.strip_prefix(target).is_some_and(|rest| {
                            rest.starts_with(' ') || rest.starts_with('-')
                        })
                })
                .map(|best| best.name)
        } else {
            None
        };

    // Mid-sentence partial speech safety: only fire early when the target is an unambiguous known
    // site or app (never on partial fragments like "Now go back to our"!).
    if !is_final && site_url.is_none() && desktop_app.is_none() && catalog_app.is_none()
    {
        return None;
    }

    let mut payload = serde_json::Map::new();
    payload.insert("target".into(), json!(target));
    if let Some(url) = site_url {
        payload.insert("fallback_url".into(), json!(url));
    }
    if let Some(app) = desktop_app {
        payload.insert("fallback_app".into(), json!(app));
    } else if let Some(app) = catalog_app {
        payload.insert("fallback_app".into(), json!(app));
    }
    Some(("switch_tab", Value::Object(payload)))
}

pub fn launch_with_catalog_state(
    goal: &str,
    is_final: bool,
    apps: Option<&AppCatalog>,
) -> Option<(&'static str, Value)> {
    // Preserve exact case for direct URLs (e.g. file:///C:/Users/... or https://...)
    let trimmed = goal.trim().trim_end_matches(['.', '!', '?']);
    let low = trimmed.to_ascii_lowercase();
    for prefix in ["open ", "go to ", "launch ", "start "] {
        if low.starts_with(prefix) {
            let raw_target = trimmed[prefix.len()..].trim();
            if raw_target.contains("://") && !raw_target.contains(char::is_whitespace) {
                return Some(("open_url", json!({"url": raw_target})));
            }
        }
    }

    let cmd = command(goal);
    if let Some(action) = switch_target_action(&cmd, is_final, apps) {
        return Some(action);
    }
    // CRITICAL: instant browser nav hotkeys ("go back" -> alt+left, "close tab" -> ctrl+w)
    // MUST ONLY fire on a finalized utterance! On a live partial ("Now go back."), the user may
    // still be saying "...to WhatsApp", so firing alt+left mid-sentence breaks the current tab!
    if let Some(action) = instant_scroll(&cmd)
        .or_else(|| is_final.then(|| instant_nav_hotkey(&cmd)).flatten())
    {
        return Some(action);
    }
    let name = cmd
        .strip_prefix("open ")
        .or_else(|| cmd.strip_prefix("go to "))
        .or_else(|| cmd.strip_prefix("launch "))
        .or_else(|| cmd.strip_prefix("start "))?
        .trim();
    let (name, explicit_browser) = [
        " on my browser",
        " in my browser",
        " on browser",
        " in browser",
        " on the browser",
        " in the browser",
        " in this",
        " here",
    ]
    .iter()
    .find_map(|sfx| {
        name.strip_suffix(sfx)
            .map(|s| (s.trim(), sfx.contains("browser")))
    })
    .unwrap_or((name, false));
    if !explicit_browser {
        let target = name
            .strip_suffix(" desktop app")
            .or_else(|| name.strip_suffix(" desktop"))
            .or_else(|| name.strip_suffix(" app"))
            .unwrap_or(name);
        if !is_self_app_alias(target) {
            if let Some(app) = apps
                .and_then(|catalog| catalog.search(Some(target), 1).into_iter().next())
            {
                if app.name.eq_ignore_ascii_case(target) {
                    return Some(("open_app", json!({"app":app.name})));
                }
            }
        }
    }
    match name {
        "youtube" | "you tube" => {
            Some(("open_url", json!({"url":"https://www.youtube.com/"})))
        }
        "google docs" | "docs" | "google doc" | "a google doc" | "new doc"
        | "new google doc" | "a new doc" | "a new google doc" | "blank doc"
        | "blank google doc" => Some(("open_url", json!({"url":"https://docs.new"}))),
        "google sheets" | "sheets" | "new sheet" | "a new sheet" => {
            Some(("open_url", json!({"url":"https://sheets.new"})))
        }
        "google slides" | "slides" | "new slide" | "a new slide" => {
            Some(("open_url", json!({"url":"https://slides.new"})))
        }
        "gmail" | "google mail" => {
            Some(("open_url", json!({"url":"https://mail.google.com/"})))
        }
        "whatsapp" | "whats app" => {
            Some(("open_url", json!({"url":"https://web.whatsapp.com/"})))
        }
        "x" | "twitter" => Some(("open_url", json!({"url":"https://x.com/"}))),
        "chatgpt" | "chat gpt" => {
            Some(("open_url", json!({"url":"https://chatgpt.com/"})))
        }
        "claude" => Some(("open_url", json!({"url":"https://claude.ai/"}))),
        "gemini" => Some(("open_url", json!({"url":"https://gemini.google.com/"}))),
        "github" => Some(("open_url", json!({"url":"https://github.com/"}))),
        "google" => Some(("open_url", json!({"url":"https://www.google.com/"}))),
        "excalidraw" | "excaliber draw" | "excalibur draw" => {
            Some(("open_url", json!({"url":"https://excalidraw.com/"})))
        }
        "figma" => Some(("open_url", json!({"url":"https://www.figma.com/"}))),
        "krea" | "krea ai" => Some(("open_url", json!({"url":"https://www.krea.ai/"}))),
        "reddit" => Some(("open_url", json!({"url":"https://www.reddit.com/"}))),
        "linkedin" | "linked in" => {
            Some(("open_url", json!({"url":"https://www.linkedin.com/"})))
        }
        "notion" => Some(("open_url", json!({"url":"https://www.notion.so/"}))),
        "vercel" => Some(("open_url", json!({"url":"https://vercel.com/"}))),
        "perplexity" => Some(("open_url", json!({"url":"https://www.perplexity.ai/"}))),
        "netflix" => Some(("open_url", json!({"url":"https://www.netflix.com/"}))),
        "twitch" => Some(("open_url", json!({"url":"https://www.twitch.tv/"}))),
        "instagram" => Some(("open_url", json!({"url":"https://www.instagram.com/"}))),
        "amazon" => Some(("open_url", json!({"url":"https://www.amazon.com/"}))),
        "wikipedia" => Some(("open_url", json!({"url":"https://www.wikipedia.org/"}))),
        "google drive" | "drive" => {
            Some(("open_url", json!({"url":"https://drive.google.com/"})))
        }
        "google calendar" | "calendar" => {
            Some(("open_url", json!({"url":"https://calendar.google.com/"})))
        }
        "google maps" | "maps" => {
            Some(("open_url", json!({"url":"https://maps.google.com/"})))
        }
        "browser" | "my browser" | "the browser" | "web browser" => Some((
            "window_control",
            json!({"action":"focus","title":"browser"}),
        )),
        "dia" | "dia browser" => Some(("open_app", json!({"app":"Dia"}))),
        "chess" | "chess.com" | "chess dot com" => {
            Some(("open_url", json!({"url":"https://www.chess.com/"})))
        }
        "krillion" | "krillian" | "krilion" | "krilian" | "grillian" | "guralian"
        | "crillion" | "krillion game" => {
            Some(("open_url", json!({"url":"https://krillion.io/"})))
        }
        "downloads"
        | "my downloads"
        | "downloads folder"
        | "file explorer downloads" => Some(("open_path", json!({"path":"Downloads"}))),
        "desktop" | "my desktop" | "desktop folder" => {
            Some(("open_path", json!({"path":"Desktop"})))
        }
        "documents" | "my documents" | "documents folder" => {
            Some(("open_path", json!({"path":"Documents"})))
        }
        "pictures" | "my pictures" | "pictures folder" => {
            Some(("open_path", json!({"path":"Pictures"})))
        }
        "videos" | "my videos" | "videos folder" => {
            Some(("open_path", json!({"path":"Videos"})))
        }
        "music" | "my music" | "music folder" => {
            Some(("open_path", json!({"path":"Music"})))
        }
        "file explorer" | "my file explorer" | "files" => {
            Some(("open_app", json!({"app":"explorer"})))
        }
        "calculator" | "calc" | "notepad" | "spotify" | "discord" | "explorer"
        | "settings" | "paint" | "ms paint" | "microsoft paint" | "blender"
        | "audacity" | "capcut" | "terminal" | "powershell" => {
            let app_key = match name {
                "ms paint" | "microsoft paint" => "paint",
                other => other,
            };
            Some(("open_app", json!({"app": app_key})))
        }
        _ => {
            // Direct bare domain like "excalidraw.com", "krea.ai", "rust-lang.org"
            if !name.contains(char::is_whitespace)
                && [
                    ".com", ".ai", ".io", ".org", ".dev", ".app", ".net", ".co", ".gg",
                    ".tv", ".so",
                ]
                .iter()
                .any(|tld| name.ends_with(tld) && name.len() > tld.len() + 1)
            {
                return Some(("open_url", json!({"url": format!("https://{name}")})));
            }
            // Explicit "open <X> on my browser" -> instant Google search with 0 LLM turns!
            if explicit_browser && name.len() >= 2 && !name.starts_with("my ") {
                return Some((
                    "open_url",
                    json!({"url": format!("https://www.google.com/search?q={}", encode_query_param(name))}),
                ));
            }
            // Dynamically match any installed Windows app in AppCatalog (exact or clean prefix match, >= 4 chars)
            if name.len() >= 4
                && !is_self_app_alias(name)
                && !name.contains('.')
                && !name.starts_with("my ")
                && !name.starts_with("the ")
            {
                if let Some(catalog) = apps {
                    if let Some(best) = catalog.search(Some(name), 1).into_iter().next()
                    {
                        let best_low = best.name.to_ascii_lowercase();
                        let clean_prefix = best_low == name
                            || best_low.strip_prefix(name).is_some_and(|rest| {
                                rest.starts_with(' ') || rest.starts_with('-')
                            });
                        if clean_prefix {
                            return Some(("open_app", json!({"app": best.name})));
                        }
                    }
                }
            }
            None
        }
    }
}

/// Instant <20ms local fast-path for unambiguous scroll voice/text commands.
fn instant_scroll(cmd: &str) -> Option<(&'static str, Value)> {
    let normalized = cmd.strip_prefix("keep ").unwrap_or(cmd).trim();
    let rest = normalized.strip_prefix("scroll ")?.trim();
    let (dir, amount) = match rest {
        "down" | "down more" | "more down" | "further down" | "more" => ("down", 7),
        "down a bit" | "down a little" | "a bit down" | "a little down" => ("down", 4),
        "down a lot" | "way down" | "all the way down" | "to bottom"
        | "to the bottom" => ("down", 12),
        "up" | "back up" | "up more" | "more up" | "further up" => ("up", 7),
        "up a bit" | "up a little" | "a bit up" | "a little up" | "back up a bit"
        | "back up a little" => ("up", 4),
        "up a lot" | "way up" | "all the way up" | "back up a lot" | "to top"
        | "to the top" => ("up", 12),
        "left" | "more left" | "left more" => ("left", 6),
        "right" | "more right" | "right more" => ("right", 6),
        _ => return None,
    };
    Some(("scroll", json!({"direction": dir, "amount": amount})))
}

/// Instant <20ms local fast-path for standard browser/desktop navigation hotkeys.
fn instant_nav_hotkey(cmd: &str) -> Option<(&'static str, Value)> {
    match cmd {
        "go back" | "navigate back" => Some(("hotkey", json!({"keys": "alt+left"}))),
        "go forward" | "navigate forward" => {
            Some(("hotkey", json!({"keys": "alt+right"})))
        }
        "refresh" | "reload" | "refresh page" | "reload page" | "refresh this page"
        | "reload this page" => Some(("hotkey", json!({"keys": "ctrl+r"}))),
        "close tab" | "close this tab" => Some(("hotkey", json!({"keys": "ctrl+w"}))),
        "new tab" | "open new tab" | "open a new tab" => {
            Some(("hotkey", json!({"keys": "ctrl+t"})))
        }
        _ => None,
    }
}

/// Instant YouTube deep-search launcher: turns `"open skydive's launch video on youtube"`,
/// `"play lofi beats on youtube"`, `"put a youtube video about rust"`, or `"search youtube for X"`
/// directly into `open_url("https://www.youtube.com/results?search_query=...")` with zero wasted
/// screenshot/list_apps turns. When the user asked to open/play/watch/put a video, sets
/// `has_trailing_clause = true` so the LLM immediately clicks the matching `/watch?v=` result.
fn youtube_search_launch(goal: &str, is_final: bool) -> Option<LocalLaunch> {
    let cmd = command(goal);
    let (query, should_open_video) = if let Some(q) = cmd
        .strip_prefix("search youtube for ")
        .or_else(|| cmd.strip_prefix("search on youtube for "))
        .or_else(|| cmd.strip_prefix("search youtube "))
    {
        if !is_final {
            return None;
        }
        (q.trim(), false)
    } else if let Some(head) = cmd
        .strip_suffix(" on youtube")
        .or_else(|| cmd.strip_suffix(" in youtube"))
    {
        let q = head
            .strip_prefix("open ")
            .or_else(|| head.strip_prefix("play "))
            .or_else(|| head.strip_prefix("watch "))
            .or_else(|| head.strip_prefix("put on "))
            .or_else(|| head.strip_prefix("put "))
            .or_else(|| head.strip_prefix("find "))
            .or_else(|| head.strip_prefix("look up "))
            .or_else(|| head.strip_prefix("pull up "))?
            .trim();
        (q, true)
    } else if is_final {
        let rest = cmd
            .strip_prefix("open ")
            .or_else(|| cmd.strip_prefix("play "))
            .or_else(|| cmd.strip_prefix("watch "))
            .or_else(|| cmd.strip_prefix("put on "))
            .or_else(|| cmd.strip_prefix("put "))?;
        let after_yt = rest
            .strip_prefix("a youtube video ")
            .or_else(|| rest.strip_prefix("youtube video "))
            .or_else(|| rest.strip_prefix("a yt video "))
            .or_else(|| rest.strip_prefix("yt video "))?;
        let q = after_yt
            .strip_prefix("of ")
            .or_else(|| after_yt.strip_prefix("about "))
            .or_else(|| after_yt.strip_prefix("on "))
            .or_else(|| after_yt.strip_prefix("for "))
            .unwrap_or(after_yt)
            .trim();
        (q, true)
    } else {
        return None;
    };

    let clean = query
        .trim_start_matches("a ")
        .trim_start_matches("the ")
        .trim();
    if clean.len() < 2
        || matches!(
            clean,
            "video" | "videos" | "music" | "something" | "this" | "that" | "it"
        )
    {
        return None;
    }

    let url = format!(
        "https://www.youtube.com/results?search_query={}",
        encode_query_param(clean)
    );
