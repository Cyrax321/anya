#[cfg(target_os = "macos")]
#[path = "register_mac.rs"]
mod mac;
#[cfg(windows)]
#[path = "register_win.rs"]
mod win;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;

#[derive(Debug, Clone)]
pub struct UiaActionResult {
    pub used_pattern: bool,
    pub message: String,
    pub center: Option<(i32, i32)>,
}

pub fn score_browser_tab_match(tab_title: &str, queries: &[String]) -> usize {
    let title_low = tab_title.trim().to_ascii_lowercase();
    if title_low.is_empty() {
        return 0;
    }
    let mut best = 0usize;
    for raw_q in queries {
        let q = raw_q.trim().to_ascii_lowercase();
        if q.len() < 2 {
            continue;
        }
        let score = if title_low == q {
            100
        } else if title_low.starts_with(&q) || title_low.ends_with(&q) {
            88
        } else if title_low.contains(&q) {
            74
        } else {
            let words: Vec<&str> = q
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.len() >= 2)
                .collect();
            if !words.is_empty() && words.iter().all(|w| title_low.contains(w)) {
                60
            } else {
                0
            }
        };
        if score > best {
            best = score;
        }
    }
    best
}
