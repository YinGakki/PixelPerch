//! Settings' app pickers (#27): which assistants the AI tab shows, adding
//! the user's own, and the music player the island follows.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
use windows::core::{HSTRING, PCWSTR};

use super::widgets::{self, INSET, Pointer, faint};
use crate::ai::{self, LINKS};
use crate::config::{AiApp, AiCfg, Config};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::ui::brand::Brands;
use crate::ui::field::Field;
use crate::ui::painter::{Painter, TextStyle};

thread_local! {
    /// Built-in logos on this window's thread, kept between redraws.
    static BRANDS: RefCell<Brands> = RefCell::new(Brands::default());
}

const PREVIEW_ICON: f32 = 24.0;
const PREVIEW_BIG: f32 = 48.0;
const PREVIEW_GAP: f32 = 6.0;

/// What a press does here.
#[derive(Clone, Debug, PartialEq)]
pub enum AppsHit {
    /// A built-in assistant shown (true) or hidden.
    Show(&'static str, bool),
    /// Takes the user's own assistant number `n` away.
    Remove(usize),
    Add(AiApp),
    Paste,
    /// The player to follow; "" = the one playing.
    Player(String),
    /// The pencil on a built-in assistant: its id.
    RenameBuiltIn(&'static str),
    /// The pencil on the user's own assistant number `n`.
    RenameOwn(usize),
    /// The name field while a rename is open.
    NameField,
    /// The web link or program path field.
    TargetField,
    SaveName,
    CancelName,
    /// The assistant's icon: choose a picture or use the link in the clipboard.
    IconUpload,
    IconLink,
    IconClear,
    /// A pinned item for the Apps tab.
    PinRemove(usize),
    PinAdd(AiApp),
    PinPaste,
}

/// Which assistant the name field is renaming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rename {
    BuiltIn(&'static str),
    Own(usize),
}

/// From the row's top to the first chip; chips' least width, height and gap.
const TOP: f32 = 60.0;
const CHIP_W: f32 = 180.0;
const CHIP_H: f32 = 42.0;
const GAP: f32 = 10.0;
const LINE_H: f32 = 20.0;
const BUTTON_H: f32 = 30.0;
/// The name editor under the chips: its field and the line for a problem.
const RENAME_TOP: f32 = 8.0;
const RENAME_FIELD_H: f32 = 32.0;
const RENAME_LINE_H: f32 = 18.0;
const RENAME_FIELD_W: f32 = 220.0;
const RENAME_TARGET_W: f32 = 380.0;
/// Under the name field: the icon buttons, then the problem line.
const RENAME_ICON_GAP: f32 = 6.0;
const RENAME_ICON_H: f32 = 30.0;
const RENAME_PROBLEM_GAP: f32 = 4.0;
/// Under the last thing in a row.
const BOTTOM: f32 = 20.0;

fn in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + GAP) / (CHIP_W + GAP)).max(1.0) as usize
}

/// Chip number `i`, the chips sharing the card's width.
fn chip_at(r: RectF, top: f32, i: usize) -> RectF {
    let n = in_row(r.w);
    let w = (r.w - 2.0 * INSET - (n - 1) as f32 * GAP) / n as f32;
    RectF { x: r.x + INSET + (i % n) as f32 * (w + GAP), y: top + (i / n) as f32 * (CHIP_H + GAP), w, h: CHIP_H }
}

fn grid_h(count: usize, w: f32) -> f32 {
    if count == 0 { 0.0 } else { count.div_ceil(in_row(w)) as f32 * (CHIP_H + GAP) - GAP }
}

fn note(p: &mut Painter, r: RectF, y: f32, words: &str) {
    let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
    p.text(words, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
}

// --- Which assistants the AI tab shows ---------------------------------

pub fn assistants_height(cfg: &Config, w: f32, renaming: bool) -> f32 {
    let editor = if renaming {
        RENAME_TOP + PREVIEW_BIG + PREVIEW_GAP + RENAME_FIELD_H + RENAME_ICON_GAP + RENAME_ICON_H + RENAME_PROBLEM_GAP + 2.0 * RENAME_LINE_H
    } else {
        0.0
    };
    TOP + grid_h(LINKS.len() + cfg.ai.apps.len(), w) + editor + BOTTOM
}

/// The icon an assistant shows on the AI tab: a chosen picture first, then
/// its built-in logo, website favicon or app picture.
fn draw_assistant_icon(p: &mut Painter, r: RectF, cfg: &Config, entry: &ai::Entry) {
    let key = entry.order_key();
    if let Some(bmp) = cfg.ai.icons.get(&key).and_then(|s| crate::ai::icons::get(s)) {
        p.scaled_image(&bmp, r);
        return;
    }
    let text = p.theme.text;
    let subtext = p.theme.subtext;
    match entry {
        ai::Entry::BuiltIn(link) => BRANDS.with(|b| b.borrow_mut().draw(p, link.brand, r)),
        ai::Entry::Own(_, app) => {
            if ai::is_site(&app.target) {
                match crate::ai::icons::get(&app.target) {
                    Some(bmp) => p.scaled_image(&bmp, r),
                    None => p.icon('\u{E774}', r, 18.0, text),
                }
            } else {
                match crate::ui::app_icons::get(&app.target) {
                    Some(bmp) => p.scaled_image(&bmp, r),
                    None => p.icon('\u{E71D}', r, 18.0, subtext),
                }
            }
        }
    }
}

/// The built-in ones lit when shown, then the user's own with ×; each has a
/// pencil for its name. With `edit` open, the name field and its buttons sit
/// under the chips.
pub fn draw_assistants(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, edit: Option<&Rename>, field: Option<&Field>, target: Option<&Field>, name_bad: bool, target_bad: bool, problem: Option<&str>, icon_said: Option<&str>, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    for (i, entry) in ai::ordered_entries(&cfg.ai).into_iter().enumerate() {
        let chip = chip_at(r, top, i);
        let icon = RectF { x: chip.x + 6.0, y: chip.y + (chip.h - PREVIEW_ICON) / 2.0, w: PREVIEW_ICON, h: PREVIEW_ICON };
        let pencil = RectF { x: chip.x + chip.w - 30.0, w: 24.0, ..chip };
        draw_assistant_icon(p, icon, cfg, &entry);
        match entry {
            ai::Entry::BuiltIn(link) => {
                let shown = !ai::is_hidden(&cfg.ai, link.id);
                widgets::assistant_chip(p, ptr, chip, &ai::shown_name(&cfg.ai, link), None, shown, false);
                widgets::pencil(p, ptr, pencil, 12.0);
                hits.push((chip, AppsHit::Show(link.id, !shown)));
                hits.push((pencil, AppsHit::RenameBuiltIn(link.id)));
            }
            ai::Entry::Own(j, app) => {
                let kind = if ai::is_site(&app.target) { tr("Website") } else { tr("App") };
                widgets::assistant_chip(p, ptr, chip, &app.name, Some(kind), false, true);
                widgets::pencil(p, ptr, pencil, 12.0);
                let x = RectF { x: chip.x + chip.w - 56.0, w: 24.0, ..chip };
                widgets::cross(p, ptr, x, 9.0);
                hits.push((x, AppsHit::Remove(j)));
                hits.push((pencil, AppsHit::RenameOwn(j)));
            }
        }
    }
    if let Some(edit) = edit {
        let y = top + grid_h(LINKS.len() + cfg.ai.apps.len(), r.w) + RENAME_TOP;
        // The picture the assistant will show, with the editor around it.
        let preview = RectF { x: r.x + INSET, y, w: PREVIEW_BIG, h: PREVIEW_BIG };
        p.round_rect(preview, 10.0, faint(0x0B));
        let looked = match edit {
            Rename::BuiltIn(id) => LINKS.iter().find(|l| l.id == *id).map(ai::Entry::BuiltIn),
            Rename::Own(j) => cfg.ai.apps.get(*j).map(|a| ai::Entry::Own(*j, a)),
        };
        if let Some(entry) = looked {
            let big = RectF { x: preview.x + 8.0, y: preview.y + 8.0, w: 32.0, h: 32.0 };
            draw_assistant_icon(p, big, cfg, &entry);
        }
        let field_r = RectF { x: preview.x + PREVIEW_BIG + 10.0, y: y + 8.0, w: RENAME_FIELD_W, h: RENAME_FIELD_H };
        widgets::date_field_box(p, field_r, ptr.look(field_r), name_bad);
        let text_r = RectF { x: field_r.x + 10.0, y: field_r.y, w: field_r.w - 20.0, h: field_r.h };
        match field {
            Some(f) if f.active() => f.draw(p, text_r, tr("Assistant name"), 13.0),
            Some(f) => {
                let hint = f.text.is_empty();
                let st = TextStyle { size: 13.0, color: if hint { faint(0x80) } else { widgets::ink() }, ellipsis: true, ..TextStyle::default() };
                p.text(if hint { tr("Assistant name") } else { f.text.as_str() }, text_r, &st);
            }
            None => {}
        }
        hits.push((field_r, AppsHit::NameField));
        let apply = widgets::button(p, ptr, field_r.x + field_r.w + 10.0, field_r.y + 1.0, tr("Apply"));
        hits.push((apply, AppsHit::SaveName));
        let cancel = widgets::button(p, ptr, apply.x + apply.w + 8.0, field_r.y + 1.0, tr("Cancel"));
        hits.push((cancel, AppsHit::CancelName));

        // The page it opens, or the program it starts.
        let target_y = y + PREVIEW_BIG + PREVIEW_GAP;
        let target_r = RectF { x: r.x + INSET, y: target_y, w: RENAME_TARGET_W, h: RENAME_FIELD_H };
        widgets::date_field_box(p, target_r, ptr.look(target_r), target_bad);
        let target_text = RectF { x: target_r.x + 10.0, y: target_r.y, w: target_r.w - 20.0, h: target_r.h };
        if let Some(f) = target {
            if f.active() {
                f.draw(p, target_text, tr("Web link or program path"), 13.0);
            } else {
                let hint = f.text.is_empty();
                let st = TextStyle { size: 13.0, color: if hint { faint(0x80) } else { widgets::ink() }, ellipsis: true, ..TextStyle::default() };
                p.text(if hint { tr("Web link or program path") } else { f.text.as_str() }, target_text, &st);
            }
        }
        hits.push((target_r, AppsHit::TargetField));

        let icon_y = target_y + RENAME_FIELD_H + RENAME_ICON_GAP;
        let upload = widgets::button(p, ptr, r.x + INSET, icon_y, tr("Upload image…"));
        hits.push((upload, AppsHit::IconUpload));
        let link = widgets::button(p, ptr, upload.x + upload.w + 8.0, icon_y, tr("Use link icon"));
        hits.push((link, AppsHit::IconLink));
        let clear = widgets::button(p, ptr, link.x + link.w + 8.0, icon_y, tr("Remove icon"));
        hits.push((clear, AppsHit::IconClear));
        let said_y = icon_y + RENAME_ICON_H + RENAME_PROBLEM_GAP;
        if let Some(said) = icon_said {
            let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
            p.text(said, RectF { x: r.x + INSET, y: said_y, w: r.w - 2.0 * INSET, h: RENAME_LINE_H }, &st);
        }
        let problem_y = said_y + RENAME_LINE_H;
        if let Some(problem) = problem {
            let st = TextStyle { size: 12.0, color: crate::config::Rgba(0xFF, 0x8A, 0x8A, 0xFF), ..TextStyle::default() };
            p.text(problem, RectF { x: r.x + INSET, y: problem_y, w: r.w - 2.0 * INSET, h: RENAME_LINE_H }, &st);
        }
    }
}

/// `ai.hidden` after showing or hiding `id`; the last tile shown stays.
pub fn hidden_after(cfg: &Config, id: &str, show: bool) -> Option<Vec<String>> {
    let list: Vec<String> = if show {
        cfg.ai.hidden.iter().filter(|h| *h != id).cloned().collect()
    } else {
        cfg.ai.hidden.iter().cloned().chain([id.to_string()]).collect()
    };
    let left = crate::config::AiCfg { hidden: list.clone(), apps: cfg.ai.apps.clone(), ..Default::default() };
    (show || !ai::tiles(&left).is_empty()).then_some(list)
}

// --- Adding one's own ---------------------------------------------------

/// The apps Windows lists (name, AppUserModelID), once read.
static APPS: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// Reads the apps on this PC again, on a thread of its own.
pub fn look_again() {
    if LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut a) = APPS.lock() {
        *a = None;
    }
    let spawned = std::thread::Builder::new().name("settings-apps".into()).spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let list = crate::search::shell::app_list();
        if let Ok(mut a) = APPS.lock() {
            *a = Some(list);
        }
        LOOKING.store(false, Ordering::SeqCst);
    });
    if let Err(e) = spawned {
        log::debug(&format!("settings apps: {e}"));
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// Whether the apps are still being read.
pub fn looking() -> bool {
    LOOKING.load(Ordering::SeqCst)
}

/// What shows in the found part: the apps not added yet, or a line saying why none.
#[derive(Debug, PartialEq)]
enum Found {
    Apps(Vec<AiApp>),
    Words(&'static str),
}

fn found_part(cfg: &Config) -> Found {
    if !ai::has_room(&cfg.ai) {
        return Found::Words(k!("The AI tab is full: hide one to add another."));
    }
    match APPS.lock().ok().as_deref() {
        Some(Some(apps)) => found_among(apps, &cfg.ai),
        _ => Found::Words(k!("Looking for apps on this PC\u{2026}")),
    }
}

fn found_among(apps: &[(String, String)], cfg: &AiCfg) -> Found {
    let new = ai::found(apps, cfg);
    if !new.is_empty() {
        return Found::Apps(new);
    }
    // Without the user's own list, those added already are found too.
    if ai::found(apps, &AiCfg::default()).is_empty() {
        Found::Words(k!("No AI apps found on this PC."))
    } else {
        Found::Words(k!("The AI apps on this PC are all in the AI tab."))
    }
}

pub fn add_height(cfg: &Config, w: f32) -> f32 {
    let part = match found_part(cfg) {
        Found::Apps(list) => grid_h(list.len(), w),
        Found::Words(_) => LINE_H,
    };
    TOP + part + GAP + LINE_H + 8.0 + BUTTON_H + BOTTOM
}

/// The assistants found on this PC, then Paste link; `said` is what the
/// last paste found wrong.
pub fn draw_add(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, said: Option<&str>, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let mut y = top;
    match found_part(cfg) {
        Found::Apps(list) => {
            for (i, a) in list.iter().enumerate() {
                let chip = chip_at(r, top, i);
                widgets::chip(p, ptr, chip, &a.name, Some(tr("Click to add")), false);
                hits.push((chip, AppsHit::Add(a.clone())));
            }
            y += grid_h(list.len(), r.w);
        }
        Found::Words(w) => {
            note(p, r, y, tr(w));
            y += LINE_H;
        }
    }
    y += GAP;
    note(p, r, y, tr("Or copy a website's link or a program's path, then press Paste link."));
    y += LINE_H + 8.0;
    if ai::has_room(&cfg.ai) {
        let b = widgets::button(p, ptr, r.x + INSET, y, tr("Paste link"));
        hits.push((b, AppsHit::Paste));
        if let Some(said) = said {
            let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
            p.text(said, RectF { x: b.x + b.w + 12.0, y: y + 5.0, w: r.x + r.w - INSET - b.x - b.w - 12.0, h: LINE_H }, &st);
        }
    }
}

/// `ai.apps` with `new` added at the end, unless it is there already or
/// the tab is full.
pub fn apps_after_adding(cfg: &Config, new: AiApp) -> Option<Vec<AiApp>> {
    let there = cfg.ai.apps.iter().any(|a| a.target.eq_ignore_ascii_case(&new.target));
    (!there && ai::has_room(&cfg.ai) && ai::opens(&new.target)).then(|| cfg.ai.apps.iter().cloned().chain([new]).collect())
}

// --- What the Apps tab opens ---------------------------------------------

/// Installed apps not pinned yet (a short list to click).
fn other_apps(cfg: &Config) -> Option<Vec<AiApp>> {
    let list = APPS.lock().ok()?;
    let list = list.as_ref()?;
    Some(
        list.iter()
            .filter_map(|(name, id)| {
                let target = format!("shell:AppsFolder\\{id}");
                (!cfg.apps.pins.iter().any(|p| p.target.eq_ignore_ascii_case(&target))).then(|| AiApp { name: name.clone(), target })
            })
            .take(18)
            .collect(),
    )
}

pub fn pins_height(cfg: &Config, w: f32) -> f32 {
    let pin = if cfg.apps.pins.is_empty() { LINE_H } else { grid_h(cfg.apps.pins.len(), w) };
    let found = match other_apps(cfg) {
        Some(list) => grid_h(list.len(), w),
        None => LINE_H,
    };
    TOP + pin + GAP + LINE_H + GAP + found + GAP + BUTTON_H + BOTTOM
}

/// The pinned items (click to remove), installed apps to click to pin, and
/// Paste link for a website or program.
pub fn draw_pins(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, said: Option<&str>, hits: &mut Vec<(RectF, AppsHit)>) {
    let mut y = r.y + TOP;
    if cfg.apps.pins.is_empty() {
        note(p, r, y, tr("No pinned apps yet."));
        y += LINE_H;
    } else {
        for (i, pin) in cfg.apps.pins.iter().enumerate() {
            let chip = chip_at(r, y, i);
            widgets::pin_chip(p, ptr, chip, &pin.name, Some(tr(crate::apps::kind(&pin.target))));
            let x = RectF { x: chip.x + chip.w - 24.0, w: 22.0, ..chip };
            widgets::cross(p, ptr, x, 9.0);
            hits.push((x, AppsHit::PinRemove(i)));
        }
        y += grid_h(cfg.apps.pins.len(), r.w);
    }
    y += GAP;
    note(p, r, y, tr("Click an app below to pin it, or copy a website link and press Paste link."));
    y += LINE_H + GAP;
    match other_apps(cfg) {
        None => { note(p, r, y, tr("Looking for apps on this PC…")); y += LINE_H; }
        Some(list) if list.is_empty() => { note(p, r, y, tr("No more apps found on this PC.")); y += LINE_H; }
        Some(list) => {
            for (i, a) in list.iter().enumerate() {
                let chip = chip_at(r, y, i);
                widgets::chip(p, ptr, chip, &a.name, Some(tr("Click to add")), false);
                hits.push((chip, AppsHit::PinAdd(a.clone())));
            }
            y += grid_h(list.len(), r.w);
        }
    }
    y += GAP;
    let b = widgets::button(p, ptr, r.x + INSET, y, tr("Paste link"));
    hits.push((b, AppsHit::PinPaste));
    if let Some(said) = said {
        let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
        p.text(said, RectF { x: b.x + b.w + 12.0, y: y + 5.0, w: r.x + r.w - INSET - b.x - b.w - 12.0, h: LINE_H }, &st);
    }
}

// --- The music player to follow -----------------------------------------

/// The players to pick from: those seen with music, and the chosen one.
fn players(cfg: &Config) -> Vec<String> {
    let mut list = crate::music::session::players_seen();
    let chosen = &cfg.music.player;
    if !chosen.is_empty() && !list.iter().any(|p| p.eq_ignore_ascii_case(chosen)) {
        list.push(chosen.clone());
    }
    list
}

pub fn player_height(cfg: &Config, w: f32) -> f32 {
    let n = players(cfg).len();
    TOP + grid_h(n + 1, w) + if n == 0 { GAP + LINE_H } else { 0.0 } + BOTTOM
}

pub fn draw_player(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let chosen = &cfg.music.player;
    let auto = chip_at(r, top, 0);
    widgets::chip(p, ptr, auto, tr("Automatic"), Some(tr("The one playing")), chosen.is_empty());
    hits.push((auto, AppsHit::Player(String::new())));
    let list = players(cfg);
    for (i, id) in list.iter().enumerate() {
        let chip = chip_at(r, top, i + 1);
        let name = crate::music::panel::app_name(id);
        widgets::chip(p, ptr, chip, &name, None, id.eq_ignore_ascii_case(chosen));
        hits.push((chip, AppsHit::Player(id.clone())));
    }
    if list.is_empty() {
        note(p, r, top + CHIP_H + GAP, tr("Apps show up here once they play something."));
    }
}

#[derive(Default)]
enum ImagePick {
    #[default]
    Idle,
    Choosing,
    Done(Option<String>),
}

static IMAGE_PICK: Mutex<ImagePick> = Mutex::new(ImagePick::Idle);

pub fn picking_image() -> bool {
    matches!(*IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner()), ImagePick::Choosing)
}

pub fn take_image_pick() -> Option<Option<String>> {
    let mut g = IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner());
    match std::mem::take(&mut *g) {
        ImagePick::Done(p) => Some(p),
        other => {
            *g = other;
            None
        }
    }
}

pub fn forget_image_pick() {
    let mut g = IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*g, ImagePick::Done(_)) {
        *g = ImagePick::Idle;
    }
}

/// Starts Windows' image file picker on a dedicated STA thread so the settings
/// window stays responsive while the dialog is open.
pub fn start_pick_image() -> bool {
    {
        let mut g = IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*g, ImagePick::Choosing) {
            return false;
        }
        *g = ImagePick::Choosing;
    }
    let spawned = std::thread::Builder::new().name("pick-image".into()).spawn(|| {
        let picked = pick_image_dialog();
        *IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner()) = ImagePick::Done(picked);
    });
    if spawned.is_err() {
        *IMAGE_PICK.lock().unwrap_or_else(|e| e.into_inner()) = ImagePick::Idle;
        return false;
    }
    true
}

fn pick_image_dialog() -> Option<String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dialog.SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM);
        let title = HSTRING::from(tr("Upload image…"));
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        let label = HSTRING::from(tr("Images"));
        let filter = HSTRING::from("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.ico;*.webp");
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(label.as_ptr()), pszSpec: PCWSTR(filter.as_ptr()) }]).ok()?;
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_and_showing_an_assistant_writes_the_list_once_each() {
        let mut cfg = Config::default();
        let hidden = hidden_after(&cfg, "poe", false).expect("hidden");
        assert_eq!(hidden, vec!["poe".to_string()]);
        cfg.ai.hidden = hidden;
        assert_eq!(hidden_after(&cfg, "poe", true), Some(vec![]));
    }

    #[test]
    fn the_last_assistant_shown_stays() {
        let mut cfg = Config::default();
        cfg.ai.hidden = LINKS.iter().skip(1).map(|l| l.id.to_string()).collect();
        assert_eq!(hidden_after(&cfg, LINKS[0].id, false), None);
    }

    #[test]
    fn an_assistant_is_added_once_and_only_while_there_is_room() {
        let mut cfg = Config::default();
        let jan = AiApp { name: "Jan".into(), target: r"shell:AppsFolder\Jan.ai!App".into() };
        let list = apps_after_adding(&cfg, jan.clone()).expect("added");
        cfg.ai.apps = list;
        assert_eq!(apps_after_adding(&cfg, jan), None, "already there");
        cfg.ai.apps = (0..7).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert_eq!(apps_after_adding(&cfg, AiApp { name: "X".into(), target: "https://x.example.com/".into() }), None, "full");
        assert_eq!(apps_after_adding(&Config::default(), AiApp { name: "X".into(), target: "cmd /c x".into() }), None, "not openable");
    }

    #[test]
    fn no_ai_apps_and_all_of_them_added_are_told_apart() {
        let pc = |names: &[&str]| -> Vec<(String, String)> { names.iter().map(|n| (n.to_string(), format!("{n}.app!App"))).collect() };
        let mut cfg = AiCfg::default();
        assert_eq!(found_among(&pc(&["Notepad"]), &cfg), Found::Words("No AI apps found on this PC."));
        let Found::Apps(new) = found_among(&pc(&["Notepad", "Claude"]), &cfg) else { panic!("Claude is found") };
        cfg.apps = new;
        assert_eq!(found_among(&pc(&["Notepad", "Claude"]), &cfg), Found::Words("The AI apps on this PC are all in the AI tab."));
        assert!(matches!(found_among(&pc(&["Claude", "Jan"]), &cfg), Found::Apps(l) if l.len() == 1), "one is new");
    }

    #[test]
    fn chips_stay_inside_the_card_and_heights_grow_with_them() {
        let r = RectF { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        for i in 0..20 {
            let c = chip_at(r, TOP, i);
            assert!(c.x >= INSET - 0.01 && c.x + c.w <= r.w - INSET + 0.01);
        }
        let mut cfg = Config::default();
        let before = assistants_height(&cfg, r.w, false);
        cfg.ai.apps = (0..4).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert!(assistants_height(&cfg, r.w, false) > before);
        assert!(assistants_height(&cfg, r.w, true) > assistants_height(&cfg, r.w, false));
    }
}
