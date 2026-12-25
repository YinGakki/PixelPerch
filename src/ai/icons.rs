//! Website icons for the AI tab: read from the page the user added, kept in
//! the data folder and drawn once ready. The page is only ever opened for
//! its icon, on a thread of its own; until then the usual site glyph shows.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;

/// Icons are read at this size (px) and drawn smaller.
const PX: u32 = 64;
/// A page is read at most this long, to find its icon.
const PAGE_MAX: u32 = 512 * 1024;
/// An icon file bigger than this is skipped.
const ICON_MAX: u32 = 2 * 1024 * 1024;

thread_local! {
    /// None: asked for, or no icon was found.
    static ICONS: RefCell<HashMap<String, Option<ID2D1Bitmap1>>> = RefCell::new(HashMap::new());
    static ASK: RefCell<Option<Sender<String>>> = const { RefCell::new(None) };
}

/// Starts the reading thread, once; its answers come as `AppEvent::SiteIcon`.
pub fn start(tx: EventSender) {
    if ASK.with_borrow(Option::is_some) {
        return;
    }
    let (ask, asked) = channel::<String>();
    let spawned = std::thread::Builder::new().name("site-icons".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        while let Ok(target) = asked.recv() {
            let got = load(&target);
            let ok = got.is_some();
            if let Some((w, h, pixels)) = got {
                tx.send(AppEvent::SiteIcon { target: target.clone(), size: (w, h), pixels });
            }
            let _ = tx.send(AppEvent::IconTried { target, ok });
        }
    });
    match spawned {
        Ok(_) => ASK.with_borrow_mut(|a| *a = Some(ask)),
        Err(e) => log::debug(&format!("site icon thread failed: {e}")),
    }
}

/// The icon of the site `target` if it is ready; the first time, it is
/// asked for. None while it is being read, or when there is none.
pub fn get(target: &str) -> Option<ID2D1Bitmap1> {
    ICONS.with_borrow_mut(|icons| {
        if let Some(found) = icons.get(target) {
            return found.clone();
        }
        icons.insert(target.to_string(), None);
        ASK.with_borrow(|a| a.as_ref().map(|a| a.send(target.to_string())));
        None
    })
}

/// A picture read on the thread, made ready to draw.
pub fn add(dev: &RenderDevice, target: String, size: (u32, u32), pixels: &[u8]) {
    match upload_pbgra(dev, size.0, size.1, pixels) {
        Ok(bmp) => ICONS.with_borrow_mut(|icons| icons.insert(target, Some(bmp))),
        Err(e) => {
            log::debug(&format!("site icon failed: {e}"));
            None
        }
    };
}

/// Reads the icon: from the cache beside the settings first, else from the
/// page. A good icon is kept there for the next start.
fn load(target: &str) -> Option<(u32, u32, Vec<u8>)> {
    let key = target.to_ascii_lowercase();
    let file = cache_file(&key);

    if let Some(bytes) = std::fs::read(&file).ok().filter(|b| !b.is_empty() && b.len() <= ICON_MAX as usize)
        && let Ok(px) = decode(&bytes)
    {
        return Some(px);
    }
    let bytes = if target.starts_with("http://") || target.starts_with("https://") {
        // A picture URL first (an image link the user chose), then a page's
        // own icon link, favicon and touch icon.
        let direct = crate::net::Net::new().ok().and_then(|net| net.bytes_up_to(target, ICON_MAX).ok().flatten()).filter(|b| decode(b).is_ok());
        direct.or_else(|| fetch(target))?
    } else {
        std::fs::read(target).ok().filter(|b| !b.is_empty() && b.len() <= ICON_MAX as usize)?
    };
    if let Ok(px) = decode(&bytes) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&file, &bytes);
        return Some(px);
    }
    None
}

fn decode(bytes: &[u8]) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    crate::render::image::decode_pixels(bytes, PX)
}

/// Where the icon of `key` is kept: a name made from the link, safe on any
/// disk and the same on the next start.
fn cache_file(key: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    crate::config::data_dir().join("ai-icons").join(format!("{hash:016x}.img"))
}

/// Fetches the icon of the page `target`: the page's own icon link when it
/// has one, else its `/favicon.ico`, then the usual touch icon.
fn fetch(target: &str) -> Option<Vec<u8>> {
    if !crate::ai::is_site(target) {
        return None;
    }
    let net = crate::net::Net::new().ok()?;
    let page = net.bytes_up_to(target, PAGE_MAX).ok().flatten().unwrap_or_default();
    let html = String::from_utf8_lossy(&page);
    let mut urls = icon_links(&html, target);
    let origin = origin(target)?;
    for fallback in ["favicon.ico", "apple-touch-icon.png"] {
        let url = format!("{origin}{fallback}");
        if !urls.iter().any(|u| u.eq_ignore_ascii_case(&url)) {
            urls.push(url);
        }
    }
    // `icon_links` order is the page's own; the fallbacks come last.
    for url in urls {
        if url.to_ascii_lowercase().ends_with(".svg") {
            // WIC has no SVG decoder; a PNG/ICO link or fallback is next.
            continue;
        }
        if let Some(bytes) = net.bytes_up_to(&url, ICON_MAX).ok().flatten()
            && !bytes.is_empty()
            && decode(&bytes).is_ok()
        {
            return Some(bytes);
        }
    }
    None
}

/// The icon links a page gives, in its own order, with their addresses made
/// whole against `base`.
fn icon_links(html: &str, base: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<link") {
        let start = from + at;
        let after = start + "<link".len();
        // `<linkage` isn't this tag; the tag's name ends at space, `/` or `>`.
        if lower[after..].chars().next().is_some_and(|c| !c.is_whitespace() && c != '/' && c != '>') {
            from = after;
            continue;
        }
        let Some(end) = lower[after..].find('>').map(|i| after + i) else { break };
        let tag = &html[start..=end];
        let attrs = attributes(tag);
        let rel = attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("rel")).map(|(_, v)| v.as_str()).unwrap_or("");
        let is_icon = rel.split_whitespace().any(|w| w.eq_ignore_ascii_case("icon") || w.eq_ignore_ascii_case("apple-touch-icon"));
        if is_icon {
            if let Some(href) = attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("href")).map(|(_, v)| v.as_str())
                && let Some(url) = resolve_url(base, href)
                && !out.iter().any(|u: &String| u.eq_ignore_ascii_case(&url))
            {
                out.push(url);
            }
        }
        from = end + 1;
    }
    out
}

/// The attributes of an HTML tag: (name, value), names in lower case.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag.trim_start_matches('<');
    // Skip the tag's name.
    rest = rest.trim_start().split_once(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or("", |(_, r)| r);
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == '/' || c == '>' {
            chars.next();
            continue;
        }
        let mut name = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == '=' || c == '/' || c == '>' {
                break;
            }
            name.push(c);
            chars.next();
        }
        if name.is_empty() {
            chars.next();
            continue;
        }
        while matches!(chars.peek(), Some(c) if c.is_whitespace()) {
            chars.next();
        }
        let mut value = String::new();
        if chars.peek() == Some(&'=') {
            chars.next();
            while matches!(chars.peek(), Some(c) if c.is_whitespace()) {
                chars.next();
            }
            match chars.peek().copied() {
                Some(q @ ('"' | '\'')) => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == q {
                            break;
                        }
                        value.push(c);
                    }
                }
                _ => {
                    while let Some(&c) = chars.peek() {
                        if c.is_whitespace() || c == '>' {
                            break;
                        }
                        value.push(c);
                        chars.next();
                    }
                }
            }
        }
        out.push((name.to_ascii_lowercase(), value));
    }
    out
}

/// `href` as an absolute http(s) address, against the page `base`.
fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.starts_with('?') {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(href.to_string());
    }
    if lower.starts_with("data:") || lower.starts_with("javascript:") || lower.starts_with("blob:") {
        return None;
    }
    let (scheme, rest) = base.split_once("://")?;
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    if href.starts_with("//") {
        return Some(format!("{scheme}:{href}"));
    }
    if let Some(rest) = href.strip_prefix('/') {
        return Some(format!("{scheme}://{host}/{rest}"));
    }
    let dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    Some(format!("{scheme}://{host}{dir}{href}"))
}

/// The scheme, host and port of `url`, with a slash after them, or None when
/// it is not an http(s) address.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    Some(format!("{scheme}://{host}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_link_is_read_from_the_page_and_made_whole() {
        let html = r#"<html><head><link rel="stylesheet" href="a.css"><link rel="shortcut icon" href="/static/icon.png"><link rel="apple-touch-icon" sizes="180x180" href="touch.png"></head></html>"#;
        let links = icon_links(html, "https://www.example.com/chat/room");
        assert_eq!(links.len(), 2, "{links:?}");
        assert_eq!(links[0], "https://www.example.com/static/icon.png");
        assert_eq!(links[1], "https://www.example.com/chat/touch.png");
        assert!(icon_links("<link rel='icon' href='//cdn.example.com/i.ico'>", "http://a.test/x").iter().any(|u| u.as_str() == "http://cdn.example.com/i.ico"));
        assert!(icon_links("<link rel='icon' href='data:image/png;base64,x'>", "https://a.test/").is_empty());
        assert!(icon_links("<link rel='stylesheet' href='x'>", "https://a.test/").is_empty());
    }

    #[test]
    fn relative_and_absolute_addresses_become_whole() {
        assert_eq!(resolve_url("https://a.test/x/y", "z.ico").as_deref(), Some("https://a.test/x/z.ico"));
        assert_eq!(resolve_url("https://a.test", "z.ico").as_deref(), Some("https://a.test/z.ico"));
        assert_eq!(resolve_url("https://a.test/x", "/z.ico").as_deref(), Some("https://a.test/z.ico"));
        assert_eq!(resolve_url("https://a.test/x", "https://b.test/i.ico").as_deref(), Some("https://b.test/i.ico"));
        assert_eq!(resolve_url("https://a.test/x", "//b.test/i.ico").as_deref(), Some("https://b.test/i.ico"));
        assert_eq!(origin("https://www.example.com/chat?x=1").as_deref(), Some("https://www.example.com/"));
        assert_eq!(origin("not a url"), None);
    }

    #[test]
    fn attributes_are_read_with_either_kind_of_quote() {
        let a = attributes(r#"<link rel="shortcut icon" href='/i.ico' sizes=32x32>"#);
        assert!(a.iter().any(|(k, v)| k == "rel" && v == "shortcut icon"));
        assert!(a.iter().any(|(k, v)| k == "href" && v == "/i.ico"));
        assert!(a.iter().any(|(k, v)| k == "sizes" && v == "32x32"));
    }

    #[test]
    fn the_cache_name_is_safe_and_stable() {
        let a = cache_file("https://www.phind.com/");
        let b = cache_file("https://www.phind.com/");
        assert_eq!(a, b);
        assert!(a.starts_with(crate::config::data_dir().join("ai-icons")));
        assert_eq!(a.extension().and_then(|e| e.to_str()), Some("img"));
    }
}
