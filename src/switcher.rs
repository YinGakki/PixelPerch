//! A card-style Alt+Tab switcher: its own window, hook and setting, so the
//! rest of the island can stay as it is. Hold Alt and press Tab to step
//! through the open windows; let Alt go to switch, Esc to close.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
    DWMWA_USE_HOSTBACKDROPBRUSH, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_MENU, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, HC_ACTION, HWND_TOPMOST, IDC_ARROW,
    KBDLLHOOKSTRUCT, LLKHF_UP, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::config::{Rgba, Theme};
use crate::events::{AppEvent, EventSender};
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::window::keyhook::KeyHook;

/// What the key hook tells the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Open { back: bool },
    Next { back: bool },
    Commit,
    Cancel,
}

static TX: Mutex<Option<EventSender>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_AT: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

/// Forgets a sequence left mid-way (the setting was just switched off).
pub fn reset() {
    ACTIVE.store(false, Ordering::SeqCst);
    ACTIVE_AT.store(0, Ordering::SeqCst);
}

pub fn start_hook(tx: EventSender) -> Result<KeyHook, String> {
    *TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    ACTIVE.store(false, Ordering::SeqCst);
    ACTIVE_AT.store(0, Ordering::SeqCst);
    KeyHook::start("switcher-keys", hook_proc)
}

fn send(sig: Signal) {
    if let Ok(g) = TX.lock() {
        if let Some(tx) = g.as_ref() {
            tx.send(AppEvent::Switcher(sig));
        }
    }
}

fn is_alt(vk: u32) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5) // VK_MENU, VK_LMENU, VK_RMENU
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let up = k.flags.0 & LLKHF_UP.0 != 0;
        let alt = unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 };
        let mut active = ACTIVE.load(Ordering::SeqCst);
        let t = now_ms();
        if active && t.saturating_sub(ACTIVE_AT.load(Ordering::SeqCst)) > 15_000 {
            ACTIVE.store(false, Ordering::SeqCst);
            active = false;
        }
        if active && !alt && !(up && is_alt(k.vkCode)) {
            ACTIVE.store(false, Ordering::SeqCst);
            send(Signal::Cancel);
            return unsafe { CallNextHookEx(None, code, wp, lp) };
        }
        if k.vkCode == u32::from(VK_TAB.0) && (alt || active) {
            if !up {
                let back = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
                ACTIVE_AT.store(t, Ordering::SeqCst);
                if ACTIVE.swap(true, Ordering::SeqCst) {
                    send(Signal::Next { back });
                } else {
                    send(Signal::Open { back });
                }
            }
            return LRESULT(1);
        }
        if active {
            if up && is_alt(k.vkCode) {
                ACTIVE.store(false, Ordering::SeqCst);
                send(Signal::Commit);
                return unsafe { CallNextHookEx(None, code, wp, lp) };
            }
            if !up && k.vkCode == u32::from(VK_ESCAPE.0) {
                ACTIVE.store(false, Ordering::SeqCst);
                send(Signal::Cancel);
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// One window on the switcher's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub hwnd: isize,
    pub title: String,
    /// The app id or program path the icon cache understands.
    pub icon: String,
}

fn prioritize_foreground<T>(list: &mut Vec<T>, is_fg: impl Fn(&T) -> bool) {
    if let Some(i) = list.iter().position(is_fg) {
        let front = list.remove(i);
        list.insert(0, front);
    }
}

/// The windows to show, foreground first (so Tab means "the next one").
pub fn entries() -> Vec<Entry> {
    let fg = unsafe { GetForegroundWindow() };
    let mut list = crate::taskbar::winwatch::enum_tasks();
    prioritize_foreground(&mut list, |w| w.hwnd == fg.0 as isize);
    list.truncate(MAX_ENTRIES);
    list.into_iter()
        .map(|w| {
            let icon = w.aumid.filter(|s| !s.is_empty()).unwrap_or(w.exe);
            Entry { hwnd: w.hwnd, title: w.title, icon }
        })
        .collect()
}

pub const MAX_ENTRIES: usize = 32;
const COLS: usize = 3;
const CARD_W: f32 = 210.0;
const CARD_H: f32 = 148.0;
const GAP: f32 = 12.0;
const PAD: f32 = 18.0;
const HINT_H: f32 = 26.0;
const RADIUS: f32 = 16.0;
const CARD_RADIUS: f32 = 12.0;
const PREVIEW_H: f32 = 94.0;
const GLYPH_APP: char = '\u{ECAA}';

/// Card rectangles (DIP, relative to the window) and the card area's size.
pub fn grid(n: usize) -> (Vec<RectF>, (f32, f32)) {
    grid_with(n, COLS, 1.0, false)
}

/// Card rectangles with configurable columns, card scale, and horizontal-row mode.
pub fn grid_with(n: usize, max_cols: usize, card_scale: f32, horizontal: bool) -> (Vec<RectF>, (f32, f32)) {
    let n = n.clamp(1, MAX_ENTRIES);
    let scale = card_scale.clamp(0.7, 1.5);
    let cw = CARD_W * scale;
    let ch = CARD_H * scale;
    let cols = if horizontal { n.min(max_cols.clamp(3, 6)) } else { n.min(max_cols.clamp(1, 6)) };
    let rows = if horizontal { 1 } else { n.div_ceil(cols) };
    let w = 2.0 * PAD + cols as f32 * cw + (cols - 1) as f32 * GAP;
    let h = 2.0 * PAD + rows as f32 * ch + (rows - 1) as f32 * GAP + HINT_H;
    let cards = (0..n)
        .map(|i| RectF {
            x: PAD + (i % cols) as f32 * (cw + GAP),
            y: PAD + (i / cols) as f32 * (ch + GAP),
            w: cw,
            h: ch,
        })
        .collect();
    (cards, (w, h))
}

pub fn next_selection(at: usize, n: usize, back: bool) -> usize {
    if n == 0 {
        return 0;
    }
    (at + if back { n - 1 } else { 1 }) % n
}

fn preview(card: RectF) -> RectF {
    RectF { x: card.x + 8.0, y: card.y + 8.0, w: card.w - 16.0, h: (card.h - 54.0).max(48.0) }
}

fn label(card: RectF) -> RectF {
    RectF { x: card.x + 10.0, y: card.y + CARD_H - 40.0, w: card.w - 20.0, h: 30.0 }
}

/// A window's live picture; unregistered when dropped.
struct Thumb(isize);

impl Thumb {
    fn new(dest: HWND, source: HWND) -> Option<Thumb> {
        unsafe { DwmRegisterThumbnail(dest, source) }.ok().map(Thumb)
    }

    fn source_size(&self) -> Option<(f32, f32)> {
        let s = unsafe { DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        (s.cx > 0 && s.cy > 0).then_some((s.cx as f32, s.cy as f32))
    }

    fn place(&self, r: RECT) -> windows::core::Result<()> {
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: r,
            opacity: 255,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &p) }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

const CLASS: PCWSTR = w!("PixelPerchSwitcher");

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

static CLICK_STATE: Mutex<Option<(f32, Vec<RectF>)>> = Mutex::new(None);
static CLICKED_CARD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(-1);

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP {
        let x = (lp.0 & 0xFFFF) as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
        if let Ok(guard) = CLICK_STATE.lock()
            && let Some((scale, cards)) = guard.as_ref()
        {
            let (dx, dy) = (x / *scale, y / *scale);
            if let Some(idx) = cards.iter().position(|r| r.contains(dx, dy)) {
                CLICKED_CARD.store(idx as isize, std::sync::atomic::Ordering::Relaxed);
                send(Signal::Commit);
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The switcher window on screen.
pub struct Switch {
    hwnd: HWND,
    visual: IslandVisual,
    scale: f32,
    width: f32,
    cards: Vec<RectF>,
    entries: Vec<Entry>,
    selected: usize,
    thumbs: Vec<Option<Thumb>>,
}

impl Switch {
    pub fn open(dev: &RenderDevice, theme: &Theme, screen: RectI, scale: f32, entries: Vec<Entry>, back: bool, cfg: &crate::config::SwitcherCfg) -> Result<Switch, String> {
        if entries.is_empty() {
            return Err("no windows".into());
        }
        let (cards, (w, h)) = grid_with(entries.len(), cfg.cols, cfg.card_scale, cfg.horizontal_scroll);
        let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
        let x = screen.left + ((screen.width() - pw) / 2);
        let y = screen.top + ((screen.height() - ph) / 2);
        register_class();
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("PixelPerch switcher"),
                WS_POPUP,
                x,
                y,
                pw,
                ph,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|e| e.to_string())?;
        let built = (|| -> windows::core::Result<IslandVisual> {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::beneath(dev, hwnd)?;
            visual.set_pace(1.0);
            visual.set_theme(theme)?;
            visual.resize_content(dev, pw as f32, ph as f32)?;
            visual.set_shape(Vector2 { x: pw as f32, y: ph as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * scale, None, 0.0, false)?;
            Ok(visual)
        })();
        let visual = match built {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(e.to_string());
            }
        };
        let n = entries.len();
        let selected = if n > 1 && !back { 1 } else if n > 1 { n - 1 } else { 0 };
        CLICKED_CARD.store(-1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut guard) = CLICK_STATE.lock() {
            *guard = Some((scale, cards.clone()));
        }
        let mut s = Switch { hwnd, visual, scale, width: w, cards, entries, selected, thumbs: Vec::new() };
        s.add_thumbs();
        Ok(s)
    }

    fn add_thumbs(&mut self) {
        let px = |v: f32| (v * self.scale).round() as i32;
        for (i, e) in self.entries.iter().enumerate() {
            let thumb = Thumb::new(self.hwnd, HWND(e.hwnd as *mut _)).and_then(|t| {
                let src = t.source_size()?;
                let area = preview(self.cards[i]);
                let r = crate::taskbar::peek::fitted((src.0 / self.scale, src.1 / self.scale), area);
                let rc = RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) };
                t.place(rc).ok().map(|_| t)
            });
            self.thumbs.push(thumb);
        }
    }

    pub fn step(&mut self, back: bool) {
        self.selected = next_selection(self.selected, self.entries.len(), back);
    }

    pub fn selected_hwnd(&self) -> Option<isize> {
        let clicked = CLICKED_CARD.swap(-1, std::sync::atomic::Ordering::Relaxed);
        let idx = if clicked >= 0 { clicked as usize } else { self.selected };
        self.entries.get(idx).map(|e| e.hwnd)
    }

    pub fn draw(&self, dev: &RenderDevice, cache: &TextCache, theme: &Theme) {
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, cache, theme, self.scale, |p| {
            self.draw_cards(p, theme);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("switcher draw failed: {e}"));
        }
    }

    fn draw_cards(&self, p: &mut Painter, theme: &Theme) {
        for (i, card) in self.cards.iter().enumerate() {
            let selected = i == self.selected;
            let dist = (i as isize - self.selected as isize).unsigned_abs();
            let card_rect = if selected {
                RectF { x: card.x - 2.0, y: card.y - 3.0, w: card.w + 4.0, h: card.h + 6.0 }
            } else {
                let inset = (dist.min(2) as f32) * 2.0;
                RectF { x: card.x + inset, y: card.y + inset * 0.75, w: (card.w - inset * 2.0).max(20.0), h: (card.h - inset * 1.5).max(20.0) }
            };
            let bg = if selected {
                Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x36)
            } else {
                let a = if dist == 1 { 0x12 } else { 0x0A };
                Rgba(theme.text.0, theme.text.1, theme.text.2, a)
            };
            p.round_rect(card_rect, CARD_RADIUS, bg);
            if selected {
                p.round_rect_stroke(card_rect, CARD_RADIUS, 2.0, theme.accent);
            } else {
                let a = if dist == 1 { 0x18 } else { 0x0E };
                p.round_rect_stroke(card_rect, CARD_RADIUS, 1.0, Rgba(theme.text.0, theme.text.1, theme.text.2, a));
            }
            let e = &self.entries[i];
            let area = preview(card_rect);
            if self.thumbs[i].is_none() {
                p.round_rect(area, (CARD_RADIUS - 4.0).max(4.0), Rgba(theme.text.0, theme.text.1, theme.text.2, 0x0A));
                if let Some(b) = icon(e) {
                    p.scaled_image(&b, RectF { x: area.x + (area.w - 44.0) / 2.0, y: area.y + (area.h - 44.0) / 2.0, w: 44.0, h: 44.0 });
                } else {
                    p.icon(GLYPH_APP, area, 28.0, theme.subtext);
                }
            }
            let at = label(card_rect);
            let ic = RectF { x: at.x, y: at.y + 5.0, w: 18.0, h: 18.0 };
            if let Some(b) = icon(e) {
                p.scaled_image(&b, ic);
            } else {
                p.icon(GLYPH_APP, ic, 12.0, theme.subtext);
            }
            let words = if e.title.is_empty() { crate::i18n::tr("Untitled window") } else { e.title.as_str() };
            let st = TextStyle {
                size: if selected { 12.5 } else { 11.5 },
                weight: if selected { 600 } else { 500 },
                color: if selected { theme.text } else { theme.subtext },
                align: Align::Left,
                ellipsis: true,
                ..TextStyle::default()
            };
            p.text(words, RectF { x: ic.x + 24.0, y: at.y + 4.0, w: at.w - 24.0, h: 20.0 }, &st);
        }
        let last = self.cards.iter().map(|c| c.y + c.h).fold(0.0, f32::max);
        let hint = TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ellipsis: true, ..TextStyle::default() };
        p.text(
            crate::i18n::tr("Release Alt to switch · Esc to cancel"),
            RectF { x: PAD, y: last + 6.0, w: (self.width - 2.0 * PAD).max(0.0), h: 16.0 },
            &hint,
        );
    }

    pub fn show(&self) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

fn icon(e: &Entry) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
    (!e.icon.is_empty()).then(|| crate::ui::app_icons::get(&e.icon)).flatten()
}

impl Drop for Switch {
    fn drop(&mut self) {
        if let Ok(mut guard) = CLICK_STATE.lock() {
            *guard = None;
        }
        self.thumbs.clear();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fill_rows_of_no_more_than_three() {
        let (one, (w, h)) = grid(1);
        assert_eq!((one.len(), w, h), (1, 2.0 * PAD + CARD_W, 2.0 * PAD + CARD_H + HINT_H));
        let (four, (_, h4)) = grid(4);
        assert_eq!(four.len(), 4);
        assert_eq!(h4, 2.0 * PAD + 2.0 * CARD_H + GAP + HINT_H);
        assert_eq!(four[3].y, PAD + CARD_H + GAP);
    }

    #[test]
    fn foreground_moves_to_front_without_rotating_other_windows() {
        let mut list = vec![10, 20, 30, 40];
        prioritize_foreground(&mut list, |&w| w == 30);
        assert_eq!(list, vec![30, 10, 20, 40]);
    }

    #[test]
    fn tab_steps_round_and_shift_goes_back() {
        assert_eq!(next_selection(0, 4, false), 1);
        assert_eq!(next_selection(3, 4, false), 0);
        assert_eq!(next_selection(0, 4, true), 3);
        assert_eq!(next_selection(0, 0, false), 0);
    }
}
