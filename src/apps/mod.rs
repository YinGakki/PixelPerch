//! The Apps tab: the user's pinned applications and websites, like the
//! Start menu's pinned list, opened from a Search result's right-click.

pub mod panel;

use crate::config::{AiApp, Config};
use crate::search::{Found, Target};

/// Most pinned things the tab keeps.
pub const MAX_PINS: usize = 24;

/// A search result worth pinning: an app from Windows' Applications folder.
pub fn from_found(found: &Found) -> Option<AiApp> {
    match &found.target {
        Target::App(id) => Some(AiApp { name: found.name.clone(), target: format!("shell:AppsFolder\\{id}") }),
        _ => None,
    }
}

/// `cfg.apps.pins` with `new` added at the end, unless it is there already
/// or the list is full.
pub fn pins_after_adding(cfg: &Config, new: AiApp) -> Option<Vec<AiApp>> {
    let there = cfg.apps.pins.iter().any(|p| p.target.eq_ignore_ascii_case(&new.target));
    (!there && cfg.apps.pins.len() < MAX_PINS && crate::ai::opens(&new.target))
        .then(|| cfg.apps.pins.iter().cloned().chain([new]).collect())
}

/// What sort of thing a pinned target is, for its chip.
pub fn kind(target: &str) -> &'static str {
    if crate::ai::is_site(target) { "Website" } else { "App" }
}

/// Opens a pinned target.
pub fn launch(target: &str) {
    if crate::ai::is_site(target) {
        crate::controls::system::open(target);
    } else if !crate::taskbar::pins::launch(target) {
        crate::log::debug("apps: the pinned item didn't open");
    }
}
