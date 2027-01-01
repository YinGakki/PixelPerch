//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE, VK_RETURN, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_CHAR, WM_KEYDOWN, WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{SaveError, toml_array, toml_string};
use crate::calendar::feeds::{self, Check};
use super::model::{Control, Page, Row, cards, chosen_language, languages, needs, pages, slider_toml, slider_value, toggle_panel};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, WHITE, faint, ink, lit};
use crate::backup;
use crate::config::{self, Config, Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::render::device::RenderDevice;
use crate::update::Status;
use crate::ui::field::Field;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::touch;

const CLASS: PCWSTR = w!("PixelPerchSettings");
const START_W: f32 = 940.0;
const START_H: f32 = 700.0;
const MIN_W: f32 = 780.0;
const MIN_H: f32 = 520.0;
const SIDEBAR_W: f32 = 236.0;
const PAD: f32 = 32.0;
/// Where the page's title and the line under it sit.
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 64.0;
/// The colour of what went wrong.
const TROUBLE: Rgba = Rgba(0xFF, 0x8A, 0x8A, 0xFF);
/// Where the page's cards start to show (they scroll under the title).
const TOP: f32 = 104.0;
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The sidebar's pages: where the first is, how far apart, how tall.
const NAV_TOP: f32 = 82.0;
const NAV_STEP: f32 = 40.0;
const NAV_H: f32 = 36.0;
/// From the window's side to a sidebar line.
const NAV_X: f32 = 8.0;
/// A sidebar line's icon, and the accent bar of the chosen one.
const NAV_ICON: f32 = 16.0;
const NAV_BAR_W: f32 = 3.0;
const NAV_BAR_H: f32 = 16.0;
/// The Support link's gap from the sidebar's foot, and its heart's colour.
const SUPPORT_FOOT: f32 = 16.0;
const SUPPORT_PINK: Rgba = Rgba(0xE0, 0x4F, 0x8A, 0xFF);
/// The island preview at the top of Appearance.
const PREVIEW_H: f32 = 122.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
}

#[derive(Clone, Debug)]
enum Hit {
    Nav(usize),
    ToggleTabsExpand,
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str),
    Language(&'static str),
    Slider(usize, RectF),
    Panel(&'static str, bool),
    Theme(String),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    /// Save a backup, choose one, put the chosen one in place, or not.
    Export,
    ChooseBackup,
    Restore,
    ForgetBackup,
    Project,
    Support,
    Channel,
    CheckUpdate,
    InstallUpdate,
    Cal(CalHit),
    Apps(AppsHit),
    /// The web search page's URL: its field, and applying what was typed.
    WebField,
    WebApply,
    /// A typed hotkey field, and applying it.
    KeyField,
    KeyApply,
}

/// Which field the keyboard belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Editing {
    Web,
    Name,
    Target,
    Key,
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
/// Looks again while Windows' dialog for a backup is up.
const TIMER_BACKUP: usize = 4;
const TIMER_IMAGE: usize = 5;
const SLIDE_FRAME_MS: u32 = 15;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
    /// The title bar and Mica are light.
    light: bool,
}

/// What the window shows, and everything needed to draw it.
struct View {
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    sidebar_scroll: f32,
    tabs_expanded: bool,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// Why the last change wasn't saved, until one is.
    unsaved: Option<String>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
    /// What is typed into the web search page.
    web_field: Field,
    /// Why the web address wasn't taken, until one is.
    web_problem: Option<String>,
    /// The name being edited in Settings' AI tab, and its field.
    name_field: Field,
    name_edit: Option<apps::Rename>,
    name_problem: Option<String>,
    /// The web link or program path of the assistant being edited.
    target_field: Field,
    /// What trying to read an icon from a link said, while the editor is open.
    icon_said: Option<String>,
    /// The link whose icon is being read right now.
    icon_wait: Option<String>,
    /// The Apps hotkey typed as text, and why it wasn't taken.
    key_field: Field,
    key_problem: Option<String>,
    name_bad: bool,
    target_bad: bool,
    icon_pick_key: Option<String>,
    key_row: Option<usize>,
    /// The first half of a character Windows sends as two.
    half_char: Option<u16>,
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.redraw();
    }
}

/// A link's icon was read (or wasn't); say so in the open AI editor.
pub fn icon_tried(target: &str, ok: bool) {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        if w.view.icon_wait.as_deref() == Some(target) {
            w.view.icon_wait = None;
            w.view.icon_said = Some(if ok {
                tr("The icon was read from the link.").to_string()
            } else {
                tr("No icon was read from that link.").to_string()
            });
            w.redraw();
        }
    }
}

/// The settings themselves mean something else now.
pub fn reread() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.view.cfg = read_config();
        w.sync_web_field();
        w.sync_name_field();
        w.sync_key_field();
        w.retitle();
        w.redraw();
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("PixelPerch Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = SetWindowPos(hwnd, None, 0, 0, (START_W * scale) as i32, (START_H * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        glass(hwnd, false);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        if let Some(w) = state(hwnd) {
            w.layout();
        }
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
const CAPTION: u32 = 0xFFFF_FFFF;
const CAPTION_TEXT: u32 = 0xFFFF_FFFF;

/// The window's colour where Windows shows no Mica (transparency off).
const SOLID: Rgba = Rgba(0x20, 0x20, 0x20, 0xFF);
const SOLID_LIGHT: Rgba = Rgba(0xF3, 0xF3, 0xF3, 0xFF);
/// `TROUBLE` on a light window.
const TROUBLE_LIGHT: Rgba = Rgba(0xC4, 0x2B, 0x1C, 0xFF);

/// Dark or light title bar and Windows 11's Mica behind the whole window.
pub fn glass(hwnd: HWND, light: bool) {
    unsafe {
        let dark = BOOL::from(!light);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, CAPTION), (DWMWA_TEXT_COLOR, CAPTION_TEXT)] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
        if !crate::winver::is_11() {
            // No Mica: the window paints its own background.
            return;
        }
        let kind = DWMSBT_MAINWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const std::ffi::c_void, size_of_val(&kind) as u32);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // this window's procedure (one UI thread) touches it.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            drop(unsafe { Box::from_raw(p) });
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    match state(hwnd) {
        Some(w) => w.handle(msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }),
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        // What an earlier window was told is no news; a dialog still up is.
        backup::forget();
        apps::forget_image_pick();
        if backup::state() == backup::State::Choosing {
            unsafe {
                SetTimer(Some(hwnd), TIMER_BACKUP, CHECK_MS, None);
            }
        }
        if apps::picking_image() {
            unsafe {
                SetTimer(Some(hwnd), TIMER_IMAGE, CHECK_MS, None);
            }
        }
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view: {
                let cfg = read_config();
                let mut web_field = Field::with_room(512);
                web_field.text = cfg.search.web_url.clone();
                let name_field = Field::with_room(crate::ai::MAX_NAME);
                let mut key_field = Field::with_room(40);
                key_field.text = cfg.apps.key.to_string().to_ascii_lowercase();
                View { pages: pages(), page: 0, cfg, scroll: 0.0, sidebar_scroll: 0.0, tabs_expanded: false, drag: None, provider: 0, apps_said: None, unsaved: None, ptr: Pointer::default(), size: (0.0, 0.0), flip: None, web_field, web_problem: None, name_field, name_edit: None, name_problem: None, target_field: Field::with_room(400), icon_said: None, icon_wait: None, key_field, key_problem: None, name_bad: false, target_bad: false, icon_pick_key: None, key_row: None, half_char: None }
            },
            hits: Vec::new(),
            finger: None,
            tracking: false,
            scale,
            light: false,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                if wparam.0 & 0xFFFF == 0 {
                    self.view.web_field.let_go();
                    self.view.web_problem = None;
                    self.view.name_field.let_go();
                    self.view.target_field.let_go();
                    self.view.name_edit = None;
                    self.view.name_problem = None;
                    self.view.name_bad = false;
                    self.view.target_bad = false;
                    self.view.icon_said = None;
                    self.view.icon_wait = None;
                    self.view.icon_pick_key = None;
                    self.view.key_field.let_go();
                    self.view.key_problem = None;
                    self.view.key_row = None;
                }
                // Pick up edits made in the file or the island meanwhile.
                self.view.cfg = read_config();
                self.sync_web_field();
                self.sync_name_field();
                self.sync_key_field();
                self.redraw();
                return None;
            }
            WM_CHAR if self.editing().is_some() => {
                let which = self.editing();
                if let Some(c) = joined(&mut self.view.half_char, wparam.0 as u16) {
                    // The return of Enter and the like: the key already did its
                    // work, and a refused value must stay red.
                    if c == '\r' || c == '\n' {
                        return Some(LRESULT(0));
                    }
                    let keep_red = c.is_control() && c != '\u{8}' && c != '\u{7f}' && c != '\u{1}';
                    match which {
                        Some(Editing::Web) => {
                            self.view.web_field.type_char(c);
                            if !keep_red { self.view.web_problem = None; }
                        }
                        Some(Editing::Name) => {
                            self.view.name_field.type_char(c);
                            if !keep_red { self.view.name_problem = None; }
                        }
                        Some(Editing::Target) => {
                            self.view.target_field.type_char(c);
                            if !keep_red { self.view.name_problem = None; }
                        }
                        Some(Editing::Key) => {}
                        None => {}
                    }
                    self.redraw();
                }
                return Some(LRESULT(0));
            }
            // No other field in this window takes typing: a WM_CHAR left over
            // from this one mustn't beep.
            WM_CHAR => return Some(LRESULT(0)),
            WM_KEYDOWN if self.editing().is_some() => {
                let which = self.editing();
                let key = wparam.0 as u16;
                if key == VK_RETURN.0 {
                    match which {
                        Some(Editing::Web) => self.apply_web_url(),
                        Some(Editing::Name) | Some(Editing::Target) => self.save_name(),
                        Some(Editing::Key) => self.apply_key(),
                        None => {}
                    }
                } else if key == VK_ESCAPE.0 {
                    match which {
                        Some(Editing::Name) | Some(Editing::Target) => self.cancel_name(),
                        Some(Editing::Key) => {
                            self.view.key_field.let_go();
                            self.view.key_problem = None;
                            self.redraw();
                        }
                        _ => {
                            self.leave_other_fields(&[]);
                            self.redraw();
                        }
                    }
                } else if which == Some(Editing::Key) {
                    if let Some(combo) = View::capture_hotkey(key) {
                        self.view.key_field.text = combo;
                        self.view.key_problem = None;
                        self.redraw();
                        return Some(LRESULT(0));
                    }
                } else if key == b'V' as u16 && unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                    if let Some(text) = crate::clipboard::watch::read_text(self.hwnd) {
                        match which {
                            Some(Editing::Web) => self.view.web_field.paste(&text),
                            Some(Editing::Name) => self.view.name_field.paste(&text),
                            Some(Editing::Target) => self.view.target_field.paste(&text),
                            Some(Editing::Key) => self.view.key_field.paste(&text),
                            None => false,
                        };
                        self.redraw();
                    }
                }
                return Some(LRESULT(0));
            }
            WM_LBUTTONDOWN => {
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        self.view.scroll -= y - *last;
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
            }
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => self.on_leave(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let mut pt = windows::Win32::Foundation::POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt) };
                let s = self.scale.max(0.5);
                let x = pt.x as f32 / s;
                if x < SIDEBAR_W {
                    self.view.sidebar_scroll = (self.view.sidebar_scroll - delta / 120.0 * WHEEL_STEP).max(0.0);
                } else {
                    self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_BACKUP => {
                if backup::state() != backup::State::Choosing {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_BACKUP);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_IMAGE => {
                if let Some(picked) = apps::take_image_pick() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_IMAGE);
                    }
                    if let Some(path) = picked {
                        self.apply_picked_icon(path);
                    }
                    self.redraw();
                }
            }
            WM_CLOSE => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let x = x / self.scale;
        // Mirrored as the drawing is.
        (if crate::i18n::rtl() { self.view.size.0 - x } else { x }, y / self.scale)
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down);
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down) != was {
            self.redraw();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        // A theme with dark words is a light one, and the window follows it.
        let active = self.view.cfg.active_theme();
        let accent = active.accent;
        let light = is_light_theme(active);
        if light != self.light {
            self.light = light;
            glass(self.hwnd, light);
        }
        widgets::set_light(light);
        let theme = Theme { text: ink(), subtext: faint(0x9E), accent: widgets::window_accent(accent), ..Theme::default() };
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        self.view.clamp_scroll();
        let blur = crate::render::blur_behind();
        let view = &self.view;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| view.draw(p, !blur, &mut hits));
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        // The setup's window shares the controls and is always dark.
        widgets::set_light(false);
        self.hits = hits;
    }

    /// What is under (`x`, `y`): the topmost hit.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(_, h)| h.clone())
    }

    fn on_down(&mut self, (x, y): (f32, f32)) {
        let Some(hit) = self.hit_at((x, y)) else {
            if self.view.web_field.active() || self.view.name_field.active() || self.view.target_field.active() || self.view.key_field.active() || self.view.name_edit.is_some() {
                self.leave_other_fields(&[]);
                self.redraw();
            }
            return;
        };
        let keeps = |which: Editing| match which {
            Editing::Web => matches!(&hit, Hit::WebField | Hit::WebApply),
            Editing::Name | Editing::Target => matches!(
                &hit,
                Hit::Apps(
                    AppsHit::NameField
                        | AppsHit::TargetField
                        | AppsHit::SaveName
                        | AppsHit::CancelName
                        | AppsHit::RenameBuiltIn(_)
                        | AppsHit::RenameOwn(_)
                        | AppsHit::IconUpload
                        | AppsHit::IconLink
                        | AppsHit::IconClear
                )
            ),
            Editing::Key => matches!(&hit, Hit::KeyField | Hit::KeyApply),
        };
        // Keep only what the click is for; everything else is let go.
        let keep: Vec<Editing> = [Editing::Web, Editing::Name, Editing::Target, Editing::Key].into_iter().filter(|w| keeps(*w)).collect();
        self.leave_other_fields(&keep);
        match hit {
            Hit::ToggleTabsExpand => {
                self.view.tabs_expanded = !self.view.tabs_expanded;
            }
            Hit::Nav(i) => {
                if self.view.pages[i].title == "Tabs" && self.view.page == i {
                    self.view.tabs_expanded = !self.view.tabs_expanded;
                }
                self.view.page = i;
                self.view.scroll = 0.0;
                self.view.apps_said = None;
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::AiAdd | Control::AppPins)) {
                    // What was installed since is found too.
                    apps::look_again();
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
                    }
                }
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                let value = on.to_string();
                match needs(t, k, on) {
                    Some(other) => self.write_all(t, &[(k, &value), (other, "true")]),
                    None => self.write(t, k, &value),
                }
            }
            Hit::Choice(t, k, v) => {
                self.write(t, k, &toml_string(v));
            }
            Hit::WebField => {
                if !self.view.web_field.active() {
                    self.view.web_field.text = self.view.cfg.search.web_url.clone();
                }
                self.view.web_problem = None;
                self.leave_other_fields(&[Editing::Web]);
                self.view.web_field.focus(self.hwnd);
                self.redraw();
            }
            Hit::WebApply => self.apply_web_url(),
            Hit::KeyField => {
                if !self.view.key_field.active() {
                    self.view.key_field.text = self.view.cfg.apps.key.to_string().to_ascii_lowercase();
                }
                self.view.key_problem = None;
                self.leave_other_fields(&[Editing::Key]);
                self.view.key_field.focus(self.hwnd);
                self.redraw();
            }
            Hit::KeyApply => self.apply_key(),
            Hit::Panel(name, on) => {
                let list = toggle_panel(&self.view.cfg.panels, name, on);
                if list.is_empty() {
                    // At least one tab stays.
                    self.redraw();
                    return;
                }
                self.start_slide("panels", name, on);
                self.write_all("", &[("panels", &toml_array(&list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::Export | Hit::ChooseBackup => {
                if matches!(hit, Hit::Export) { backup::export() } else { backup::choose() }
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_BACKUP, CHECK_MS, None);
                }
            }
            Hit::Restore => {
                if backup::restore() {
                    crate::update::ask_restart();
                }
            }
            Hit::ForgetBackup => backup::forget(),
            Hit::Project => shell_open(crate::update::PAGE),
            Hit::Support => shell_open(crate::update::SPONSOR),
            Hit::Channel => shell_open(crate::update::CHANNEL),
            Hit::CheckUpdate => crate::update::check_now(),
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::Slider(i, track) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let cfg = &self.view.cfg;
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is in the AI tab already.")),
        };
        match h {
            AppsHit::Show(id, show) => {
                if let Some(list) = apps::hidden_after(cfg, id, show) {
                    self.write("ai", "hidden", &toml_array(&list));
                }
            }
            AppsHit::Remove(i) => {
                let list: Vec<config::AiApp> = cfg.ai.apps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("ai", "apps", &crate::ai::apps_toml(&list));
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
            AppsHit::RenameBuiltIn(id) => {
                if let Some(link) = crate::ai::LINKS.iter().find(|l| l.id == id) {
                    let name = crate::ai::shown_name(&self.view.cfg.ai, link);
                    let target = self.view.cfg.ai.targets.get(id).cloned().unwrap_or_else(|| link.url.to_string());
                    self.leave_other_fields(&[Editing::Name]);
                    self.view.name_edit = Some(apps::Rename::BuiltIn(id));
                    self.view.name_field.text = name;
                    self.view.target_field.text = target;
                    self.view.name_problem = None;
                    self.view.name_bad = false;
                    self.view.target_bad = false;
                    self.view.icon_said = None;
                    self.view.icon_wait = None;
                    self.view.icon_pick_key = None;
                    self.view.name_field.focus(self.hwnd);
                }
            }
            AppsHit::RenameOwn(j) => {
                if let Some(app) = self.view.cfg.ai.apps.get(j) {
                    let name = app.name.clone();
                    let target = app.target.clone();
                    self.leave_other_fields(&[Editing::Name]);
                    self.view.name_edit = Some(apps::Rename::Own(j));
                    self.view.name_field.text = name;
                    self.view.target_field.text = target;
                    self.view.name_problem = None;
                    self.view.name_bad = false;
                    self.view.target_bad = false;
                    self.view.icon_said = None;
                    self.view.icon_wait = None;
                    self.view.icon_pick_key = None;
                    self.view.name_field.focus(self.hwnd);
                }
            }
            AppsHit::NameField => {
                self.leave_other_fields(&[Editing::Name]);
                self.view.name_field.focus(self.hwnd);
            }
            AppsHit::TargetField => {
                self.leave_other_fields(&[Editing::Target]);
                self.view.target_field.focus(self.hwnd);
            }
            AppsHit::SaveName => {
                self.save_name();
                return;
            }
            AppsHit::CancelName => {
                self.cancel_name();
                return;
            }
            AppsHit::IconUpload => {
                self.view.icon_pick_key = self.current_icon_key();
                if apps::start_pick_image() {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_IMAGE, CHECK_MS, None);
                    }
                }
            }
            AppsHit::IconLink => {
                let raw = self.view.target_field.text.trim().to_string();
                let lower = raw.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    let host = raw.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("");
                    let favicon = if host.is_empty() {
                        raw.clone()
                    } else {
                        let scheme = if lower.starts_with("http://") { "http" } else { "https" };
                        format!("{scheme}://{host}/favicon.ico")
                    };
                    self.set_ai_icon(Some(favicon.clone()));
                    self.view.icon_said = Some(tr("Checking the link…").to_string());
                    self.view.icon_wait = Some(favicon.clone());
                    crate::ai::icons::reload(&favicon);
                    self.redraw();
                } else {
                    self.view.name_problem = Some(tr("Enter a web link first to fetch its site icon.").to_string());
                    self.redraw();
                }
            }
            AppsHit::IconClear => {
                self.view.icon_said = None;
                self.view.icon_wait = None;
                self.set_ai_icon(None);
            }
            AppsHit::PinRemove(i) => {
                let list: Vec<config::AiApp> = self.view.cfg.apps.pins.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("apps", "pins", &crate::ai::apps_toml(&list));
            }
            AppsHit::PinAdd(new) => {
                if let Some(list) = crate::apps::pins_after_adding(&self.view.cfg, new) {
                    self.write("apps", "pins", &crate::ai::apps_toml(&list));
                }
            }
            AppsHit::PinPaste => {
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => {
                        if let Some(list) = crate::apps::pins_after_adding(&self.view.cfg, new) {
                            self.write("apps", "pins", &crate::ai::apps_toml(&list));
                        }
                    }
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
        }
    }

    /// The tile key of the assistant whose name editor is open.
    fn ai_edit_key(&self) -> Option<String> {
        match self.view.name_edit.as_ref()? {
            apps::Rename::BuiltIn(id) => Some((*id).to_string()),
            apps::Rename::Own(j) => self.view.cfg.ai.apps.get(*j).map(|a| crate::ai::app_order_key(&a.target)),
        }
    }

    /// Sets (or clears) the open assistant's own picture.
    fn set_ai_icon(&mut self, icon: Option<String>) {
        let Some(key) = self.ai_edit_key() else { return };
        let mut icons = self.view.cfg.ai.icons.clone();
        match icon {
            Some(v) => {
                icons.insert(key, v);
            }
            None => {
                icons.remove(&key);
            }
        }
        self.write("ai", "icons", &crate::ai::icons_toml(&icons));
        self.view.name_problem = None;
        self.redraw();
    }

    /// The field the keyboard is in, if any.
    fn editing(&self) -> Option<Editing> {
        if self.view.web_field.has_keyboard() {
            Some(Editing::Web)
        } else if self.view.name_field.has_keyboard() {
            Some(Editing::Name)
        } else if self.view.target_field.has_keyboard() {
            Some(Editing::Target)
        } else if self.view.key_field.has_keyboard() {
            Some(Editing::Key)
        } else {
            None
        }
    }

    /// Lets go of every field not in `keep` (and of the rename editor with
    /// its field). What was refused stays red only while its field is kept.
    fn leave_other_fields(&mut self, keep: &[Editing]) {
        if !keep.contains(&Editing::Web) {
            self.view.web_field.let_go();
            self.view.web_problem = None;
        }
        let editing_name = keep.contains(&Editing::Name) || keep.contains(&Editing::Target);
        if !editing_name {
            self.view.name_field.let_go();
            self.view.name_problem = None;
            self.view.name_bad = false;
            self.view.target_bad = false;
            self.view.name_edit = None;
            self.view.icon_said = None;
            self.view.icon_wait = None;
            self.view.icon_pick_key = None;
        }
        if !keep.contains(&Editing::Target) {
            self.view.target_field.let_go();
        }
        if !keep.contains(&Editing::Key) {
            self.view.key_field.let_go();
            self.view.key_problem = None;
            self.view.key_row = None;
        }
    }

    /// Takes the typed assistant name when it is one; a bad one is refused
    /// and stays in the field, red. Built-in names go to `ai.names`; the
    /// user's own are written back with the rest of `ai.apps`.
    fn save_name(&mut self) {
        let Some(edit) = self.view.name_edit.clone() else {
            self.cancel_name();
            return;
        };
        let text = self.view.name_field.text.trim().to_string();
        if !crate::ai::rename_ok(&text) {
            self.view.name_bad = true;
            self.view.target_bad = false;
            self.view.name_problem = Some(tr("A name must have 1 to 24 characters.").to_string());
            self.redraw();
            return;
        }
        let target = self.view.target_field.text.trim().to_string();
        if !crate::ai::opens(&target) {
            self.view.name_bad = false;
            self.view.target_bad = true;
            self.view.name_problem = Some(tr("Not a web address or a program path.").to_string());
            self.redraw();
            return;
        }
        self.view.name_bad = false;
        self.view.target_bad = false;
        match edit {
            apps::Rename::BuiltIn(id) => {
                let link = crate::ai::LINKS.iter().find(|l| l.id == id);
                let mut names = self.view.cfg.ai.names.clone();
                let natural = link.map(|l| l.name).unwrap_or("");
                if text == natural {
                    names.remove(id);
                } else {
                    names.insert(id.to_string(), text);
                }
                let mut targets = self.view.cfg.ai.targets.clone();
                let natural_target = link.map(|l| l.url).unwrap_or("");
                if target == natural_target {
                    targets.remove(id);
                } else {
                    targets.insert(id.to_string(), target);
                }
                let names_toml = crate::ai::names_toml(&names);
                let targets_toml = crate::ai::targets_toml(&targets);
                self.write_all("ai", &[("names", &names_toml), ("targets", &targets_toml)]);
            }
            apps::Rename::Own(j) => {
                let mut list = self.view.cfg.ai.apps.clone();
                let Some(app) = list.get_mut(j) else {
                    self.cancel_name();
                    return;
                };
                let old_target = app.target.clone();
                app.name = text;
                app.target = target.clone();
                if old_target.eq_ignore_ascii_case(&target) {
                    let apps_toml = crate::ai::apps_toml(&list);
                    self.write("ai", "apps", &apps_toml);
                } else {
                    let old_key = crate::ai::app_order_key(&old_target);
                    let new_key = crate::ai::app_order_key(&target);
                    let mut icons = self.view.cfg.ai.icons.clone();
                    if let Some(v) = icons.remove(&old_key) {
                        icons.insert(new_key.clone(), v);
                    }
                    let mut order = self.view.cfg.ai.order.clone();
                    for item in &mut order {
                        if *item == old_key {
                            *item = new_key.clone();
                        }
                    }
                    let apps_toml = crate::ai::apps_toml(&list);
                    let icons_toml = crate::ai::icons_toml(&icons);
                    let order_toml = toml_array(&order);
                    self.write_all("ai", &[("apps", &apps_toml), ("icons", &icons_toml), ("order", &order_toml)]);
                }
            }
        }
        self.view.name_edit = None;
        self.view.name_field.let_go();
        self.view.target_field.let_go();
        self.view.name_problem = None;
        self.view.icon_said = None;
        self.view.icon_wait = None;
        self.redraw();
    }

    fn cancel_name(&mut self) {
        self.view.name_field.let_go();
        self.view.target_field.let_go();
        self.view.name_edit = None;
        self.view.name_problem = None;
        self.view.icon_said = None;
        self.view.icon_wait = None;
        self.redraw();
    }

    fn on_calendar(&mut self, h: CalHit) {
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        let Some((_, _, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
        }
        self.redraw();
    }

    /// Keeps the rename field in step with the assistant being renamed.
    fn sync_name_field(&mut self) {
        if self.view.name_field.active() || self.view.target_field.active() {
            return;
        }
        self.view.name_problem = None;
        let Some(edit) = self.view.name_edit.clone() else {
            self.view.name_field.text.clear();
            self.view.target_field.text.clear();
            return;
        };
        let current = match edit {
            apps::Rename::BuiltIn(id) => crate::ai::LINKS
                .iter()
                .find(|l| l.id == id)
                .map(|link| crate::ai::shown_name(&self.view.cfg.ai, link))
                .unwrap_or_default(),
            apps::Rename::Own(j) => self.view.cfg.ai.apps.get(j).map(|a| a.name.clone()).unwrap_or_default(),
        };
        let target = match self.view.name_edit.clone() {
            Some(apps::Rename::BuiltIn(id)) => crate::ai::LINKS
                .iter()
                .find(|l| l.id == id)
                .map(|l| self.view.cfg.ai.targets.get(id).cloned().unwrap_or_else(|| l.url.to_string()))
                .unwrap_or_default(),
            Some(apps::Rename::Own(j)) => self.view.cfg.ai.apps.get(j).map(|a| a.target.clone()).unwrap_or_default(),
            None => String::new(),
        };
        self.view.name_field.text = current;
        self.view.target_field.text = target;
    }

    /// Keeps the Apps hotkey field in step with the settings.
    fn sync_key_field(&mut self) {
        if !self.view.key_field.active() {
            self.view.key_field.text = self.view.cfg.apps.key.to_string().to_ascii_lowercase();
            self.view.key_problem = None;
        }
    }

    fn current_icon_key(&self) -> Option<String> {
        match self.view.name_edit.as_ref()? {
            apps::Rename::BuiltIn(id) => Some((*id).to_string()),
            apps::Rename::Own(j) => self.view.cfg.ai.apps.get(*j).map(|a| crate::ai::app_order_key(&a.target)),
        }
    }

    fn apply_picked_icon(&mut self, path: String) {
        let Some(expected) = self.view.icon_pick_key.take() else {
            return;
        };
        if self.current_icon_key().as_deref() != Some(expected.as_str()) {
            return;
        }
        self.set_ai_icon(Some(path.clone()));
        self.view.icon_said = Some(tr("Checking the link…").to_string());
        self.view.icon_wait = Some(path.clone());
        crate::ai::icons::reload(&path);
    }

    /// Writes a typed hotkey if it is one ("ctrl+shift+a", "alt+space" or
    /// "off"); a bad one stays in the field, red.
    fn apply_key(&mut self) {
        let text = self.view.key_field.text.trim().to_ascii_lowercase();
        if crate::window::hotkeys::Hotkey::parse(&text).is_none() {
            self.view.key_problem = Some(tr("Not a key: use e.g. Ctrl+Shift+A, alt+space or off. Letters need Ctrl, Alt, Shift or Win.").to_string());
            self.redraw();
            return;
        }
        self.view.key_problem = None;
        self.view.key_field.text = text.clone();
        self.view.key_field.let_go();
        self.write("apps", "key", &toml_string(&text));
        self.redraw();
    }

    /// Keeps the web page field in step with the settings.
    fn sync_web_field(&mut self) {
        if !self.view.web_field.active() {
            self.view.web_field.text = self.view.cfg.search.web_url.clone();
            self.view.web_problem = None;
        }
    }

    /// Takes the typed web page when it is one: http(s), with one `{}` for
    /// the words. A bad one stays in the field, red.
    fn apply_web_url(&mut self) {
        let text = self.view.web_field.text.trim().to_string();
        if !crate::search::web_url_ok(&text) {
            self.view.web_problem = Some(tr("Not a web address: start with http:// or https:// and put a pair of braces where the words go.").to_string());
            self.redraw();
            return;
        }
        self.view.web_problem = None;
        self.view.web_field.text = text.clone();
        self.view.web_field.let_go();
        let value = toml_string(&text);
        self.write("search", "web_url", &value);
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("PixelPerch Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
                self.view.unsaved = None;
            }
            Err(e) => {
                log::debug(&format!("settings: {e}"));
                self.view.unsaved = Some(why_unsaved(&e));
            }
        }
    }
}

impl View {
    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        if crate::i18n::rtl() {
            p.mirror(w);
        }
        if backdrop {
            p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, if widgets::is_light() { SOLID_LIGHT } else { SOLID });
        }
        self.draw_sidebar(p, h, hits);
        self.draw_page(p, RectF { x: SIDEBAR_W, y: 0.0, w: w - SIDEBAR_W, h }, hits);
    }

    fn draw_sidebar(&self, p: &mut Painter, h: f32, hits: &mut Vec<(RectF, Hit)>) {
        draw_brand(p);
        let show_tabs = self.tabs_expanded || self.pages.get(self.page).is_some_and(|cur| cur.tab.is_some());
        let visible: Vec<(usize, &Page)> = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, page)| match page.tab {
                Some(tab) => show_tabs && self.cfg.panels.iter().any(|p| p == tab),
                None => true,
            })
            .collect();
        let view_h = (h - NAV_TOP - 12.0).max(1.0);
        let total_h = visible.len() as f32 * NAV_STEP + 44.0;
        let max_scroll = (total_h - view_h).max(0.0);
        let scroll = self.sidebar_scroll.clamp(0.0, max_scroll);
        p.push_clip(RectF { x: 0.0, y: NAV_TOP, w: SIDEBAR_W, h: view_h });
        for (slot, &(i, page)) in visible.iter().enumerate() {
            let indent = if page.tab.is_some() { 16.0 } else { 0.0 };
            let r = RectF {
                x: NAV_X + indent,
                y: NAV_TOP + slot as f32 * NAV_STEP - scroll,
                w: SIDEBAR_W - 2.0 * NAV_X - indent,
                h: NAV_H,
            };
            self.draw_nav(p, r, page, i == self.page);
            if page.title == "Tabs" {
                let arrow_r = RectF { x: r.x + r.w - 24.0, y: r.y, w: 24.0, h: r.h };
                let glyph = if show_tabs { '\u{E70E}' } else { '\u{E70D}' };
                p.icon(glyph, arrow_r, 10.0, p.theme.subtext);
                hits.push((arrow_r, Hit::ToggleTabsExpand));
            }
            hits.push((r, Hit::Nav(i)));
        }
        if let Some(r) = support_spot(h, visible.len()) {
            let r = RectF { y: r.y - scroll, ..r };
            self.draw_support(p, r);
            hits.push((r, Hit::Support));
        }
        p.pop_clip();
        if max_scroll > 0.0 {
            let thumb_h = (view_h * (view_h / total_h)).max(24.0);
            let thumb_y = NAV_TOP + (scroll / max_scroll) * (view_h - thumb_h);
            let bar = RectF { x: SIDEBAR_W - 5.0, y: thumb_y, w: 3.0, h: thumb_h };
            p.round_rect(bar, 1.5, crate::config::Rgba(p.theme.subtext.0, p.theme.subtext.1, p.theme.subtext.2, 0x66));
        }
    }

    /// The sidebar's Support link: a heart and its words, lit on hover.
    fn draw_support(&self, p: &mut Painter, r: RectF) {
        nav_item(p, r, self.ptr.look(r), false, SUPPORT_PINK, '\u{EB52}', tr("Support PixelPerch"));
    }

    /// One page in the sidebar: its icon in its colour and its name, on a
    /// lighter layer with the accent's bar beside it when chosen.
    fn draw_nav(&self, p: &mut Painter, r: RectF, page: &Page, on: bool) {
        nav_item(p, r, self.ptr.look(r), on, page.colour, page.glyph, tr(page.title));
    }

    fn row_height(&self, r: &Row) -> f32 {
        row_height(r, self.content_w(), &self.cfg, self.name_edit.is_some())
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDEBAR_W - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// The preview's height and the gap under it, on the page that has one
    /// (the one with the themes).
    fn preview_room(page: &Page) -> f32 {
        if page.rows.iter().any(|r| matches!(r.control, Control::Themes)) { PREVIEW_H + CARD_GAP } else { 0.0 }
    }

    /// How tall each row of the page is.
    fn row_heights(&self) -> Vec<f32> {
        self.pages[self.page].rows.iter().map(|r| self.row_height(r)).collect()
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        let page = &self.pages[self.page];
        let (_, rows) = stack(&self.row_heights(), &cards(&page.rows));
        let total = Self::preview_room(page) + rows;
        let view_h = self.size.1 - TOP;
        self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        draw_head(p, page, self.unsaved.as_deref(), x, w);
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        if self.scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, TOP - 1.0, area.w);
        }
        p.push_clip(view);
        let mut y = TOP - self.scroll;
        if Self::preview_room(page) > 0.0 {
            self.draw_preview(p, RectF { x, y, w, h: PREVIEW_H });
            y += Self::preview_room(page);
        }
        let heights = self.row_heights();
        let groups = cards(&page.rows);
        let (ys, _) = stack(&heights, &groups);
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        for g in groups {
            let last = g.end - 1;
            for i in g.clone() {
                let r = RectF { x, y: y + ys[i], w, h: heights[i] };
                if !shows(r) {
                    continue;
                }
                // Each setting on a card of its own, a little apart.
                let c = row_card(r, i == g.start, i == last);
                widgets::card(p, c);
                if page.rows[i].control.flips() {
                    widgets::card_lit(p, c, self.ptr.look(r));
                }
                self.draw_row(p, r, i, &page.rows[i], hits);
            }
        }
        p.pop_clip();
        hits.retain(|(r, h)| matches!(h, Hit::Nav(_)) || shows(*r));
    }

    /// The island as it will look: closed and open, in the current theme.
    fn draw_preview(&self, p: &mut Painter, r: RectF) {
        widgets::card(p, r);
        let theme = self.cfg.active_theme();
        let isl = &self.cfg.island;
        let fill = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, theme.tint.3.max(0xC0));
        let cw = isl.collapsed_w.min(r.w / 2.0 - 40.0);
        let closed = RectF { x: r.x + r.w * 0.25 - cw / 2.0, y: r.y + r.h / 2.0 - isl.collapsed_h / 2.0, w: cw, h: isl.collapsed_h };
        p.round_rect(closed, isl.radius_collapsed.min(closed.h / 2.0), fill);
        p.circle(closed.x + closed.w - 18.0, closed.y + closed.h / 2.0, 3.5, theme.accent);
        let k = (r.h - 24.0) / isl.expanded_h;
        let open = RectF { w: isl.expanded_w * k, h: isl.expanded_h * k, x: r.x + r.w * 0.72 - isl.expanded_w * k / 2.0, y: r.y + 12.0 };
        p.round_rect(open, isl.radius_expanded * k, fill);
        let st = TextStyle { size: 11.0, align: Align::Center, ..TextStyle::default() };
        p.text(&format!("{} · {} · {}", tr("Music"), tr("Tasks"), tr("Clipboard")), RectF { y: open.y + 8.0, h: 16.0, ..open }, &TextStyle { color: theme.text, ..st });
        p.progress(RectF { x: open.x + 16.0, y: open.y + open.h - 22.0, w: open.w - 32.0, h: 4.0 }, 0.4, theme.accent);
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                let st = TextStyle { size: 14.0, ..TextStyle::default() };
                let words = p.text_width(tr("On"), &st).max(p.text_width(tr("Off"), &st)).ceil();
                widgets::SWITCH_W + widgets::SWITCH_WORDS_GAP + words
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::BoolChoice { on, off, .. } => widgets::segments_width(p, &[tr(on), tr(off)]),
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { self.ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row);
        let cy = r.y + r.h / 2.0;
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = self.cfg.panels.iter().any(|p| p == name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Panel(name, !on)));
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::BoolChoice { table, key, on, off, get } => {
                let names = [tr(on), tr(off)];
                let truth = get(&self.cfg);
                let chosen = if truth { 0 } else { 1 };
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, Some(chosen));
                for (s, value) in segs.into_iter().zip([true, false]) {
                    hits.push((s, Hit::Toggle(table, key, value)));
                }
            }
            Control::Slider { .. } => self.draw_slider(p, right, cy, i, row, hits),
            Control::WebUrl { get, .. } => self.draw_web_url(p, r, *get, hits),
            Control::Hotkey { get, .. } => self.draw_hotkey(p, r, *get, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, &self.ptr, r, hits),
            Control::Backup => draw_backup(p, &self.ptr, r, &backup::state(), hits),
            Control::Updates => draw_updates(p, &self.ptr, r, &crate::update::status(), hits),
            Control::Language => self.draw_languages(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                calendars::draw(p, &self.ptr, r, self.provider, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::AiAssistants | Control::AiAdd | Control::AppPins | Control::Player => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => apps::draw_assistants(
                        p,
                        &self.ptr,
                        r,
                        &self.cfg,
                        self.name_edit.as_ref(),
                        Some(&self.name_field),
                        Some(&self.target_field),
                        self.name_bad,
                        self.target_bad,
                        self.name_problem.as_deref(),
                        self.icon_said.as_deref(),
                        &mut got,
                    ),
                    Control::AiAdd => apps::draw_add(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    Control::AppPins => apps::draw_pins(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    _ => apps::draw_player(p, &self.ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row) {
        let room = self.control_w(p, row);
        let w = r.w - 2.0 * INSET - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x: r.x + INSET, y: top + 21.0, w, h: 18.0 }, &d);
        }
    }

    /// The page the Search tab's web row opens: a field and an Apply button.
    fn draw_web_url(&self, p: &mut Painter, r: RectF, get: fn(&Config) -> &str, hits: &mut Vec<(RectF, Hit)>) {
        let apply_w = widgets::button_width(p, tr("Apply"));
        let field = RectF { x: r.x + INSET, y: r.y + 58.0, w: DATE_FIELD_W, h: 32.0 };
        let button = RectF { x: field.x + field.w + 10.0, y: field.y + 1.0, w: apply_w, h: 30.0 };
        let bad = self.web_problem.is_some();
        let look = self.ptr.look(field);
        widgets::date_field_box(p, field, look, bad);
        if self.web_field.active() {
            self.web_field.draw(p, RectF { x: field.x + 10.0, y: field.y, w: field.w - 20.0, h: field.h }, tr("e.g. https://www.bing.com/search?q={}"), 13.0);
        } else {
            let shown = get(&self.cfg);
            let st = TextStyle { size: 13.0, color: if shown.is_empty() { faint(0x80) } else { ink() }, ..TextStyle::default() };
            p.text(if shown.is_empty() { tr("e.g. https://www.bing.com/search?q={}") } else { shown }, RectF { x: field.x + 10.0, y: field.y, w: field.w - 20.0, h: field.h }, &st);
        }
        hits.push((field, Hit::WebField));
        widgets::button(p, &self.ptr, button.x, button.y, tr("Apply"));
        hits.push((button, Hit::WebApply));
        if let Some(problem) = &self.web_problem {
            let st = TextStyle { size: 12.0, color: if widgets::is_light() { TROUBLE_LIGHT } else { TROUBLE }, ..TextStyle::default() };
            p.text(problem, RectF { x: r.x + INSET, y: r.y + 96.0, w: r.w - 2.0 * INSET, h: 16.0 }, &st);
        }
    }

    /// Turns a WM_KEYDOWN virtual key + held modifiers into a hotkey string.
    fn capture_hotkey(vk: u16) -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_BACK, VK_DELETE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE,
    };
    if matches!(
        vk,
        x if x == VK_CONTROL.0
            || x == VK_LCONTROL.0
            || x == VK_RCONTROL.0
            || x == VK_SHIFT.0
            || x == VK_LSHIFT.0
            || x == VK_RSHIFT.0
            || x == VK_MENU.0
            || x == VK_LMENU.0
            || x == VK_RMENU.0
            || x == VK_LWIN.0
            || x == VK_RWIN.0
    ) {
        return None;
    }
    let held = |k: u16| unsafe { (GetAsyncKeyState(k as i32) as u16 & 0x8000) != 0 };
    let ctrl = held(VK_CONTROL.0);
    let alt = held(VK_MENU.0);
    let shift = held(VK_SHIFT.0);
    let win = held(VK_LWIN.0) || held(VK_RWIN.0);
    if !ctrl && !alt && !shift && !win && (vk == VK_BACK.0 || vk == VK_DELETE.0) {
        return Some("off".into());
    }
    let key_name = match vk {
        x if x == VK_SPACE.0 => "Space".to_string(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0xC0 => "`".to_string(),
        _ => return None,
    };
    let mut parts = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    if parts.is_empty() && key_name.len() == 1 {
        return None;
    }
    parts.push(&key_name);
    Some(parts.join("+"))
}

/// A hotkey field and Apply; click to type the key in Settings.
    fn draw_hotkey(&self, p: &mut Painter, r: RectF, get: fn(&Config) -> crate::window::hotkeys::Hotkey, hits: &mut Vec<(RectF, Hit)>) {
        let apply_w = widgets::button_width(p, tr("Apply"));
        let field = RectF { x: r.x + INSET, y: r.y + 58.0, w: DATE_FIELD_W, h: 32.0 };
        let button = RectF { x: field.x + field.w + 10.0, y: field.y + 1.0, w: apply_w, h: 30.0 };
        let bad = self.key_problem.is_some();
        widgets::date_field_box(p, field, self.ptr.look(field), bad);
        if self.key_field.active() {
            self.key_field.draw(p, RectF { x: field.x + 10.0, y: field.y, w: field.w - 20.0, h: field.h }, tr("e.g. Ctrl+Shift+A or off"), 13.0);
        } else {
            let shown = get(&self.cfg).to_string().to_ascii_lowercase();
            let st = TextStyle { size: 13.0, color: ink(), ellipsis: true, ..TextStyle::default() };
            p.text(if shown.is_empty() { "off" } else { shown.as_str() }, RectF { x: field.x + 10.0, y: field.y, w: field.w - 20.0, h: field.h }, &st);
        }
        hits.push((field, Hit::KeyField));
        widgets::button(p, &self.ptr, button.x, button.y, tr("Apply"));
        hits.push((button, Hit::KeyApply));
        if let Some(problem) = &self.key_problem {
            let st = TextStyle { size: 12.0, color: if widgets::is_light() { TROUBLE_LIGHT } else { TROUBLE }, ..TextStyle::default() };
            p.text(problem, RectF { x: r.x + INSET, y: r.y + 96.0, w: r.w - 2.0 * INSET, h: 16.0 }, &st);
        }
    }

    fn draw_slider(&self, p: &mut Painter, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { min, max, step, unit, get, .. } = &row.control else { return };
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ => get(&self.cfg),
        };
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        let hit = RectF { x: track.x - 10.0, y: cy - 14.0, w: track.w + 20.0, h: 28.0 };
        let look = if dragged { Look::Pressed } else { self.ptr.look(hit) };
        widgets::slider(p, track, (v - min) / (max - min), look);
        let st = TextStyle { size: 12.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
        p.text(&format!("{}{unit}", slider_toml(v, *step)), RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, &st);
        hits.push((hit, Hit::Slider(i, track)));
    }

    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = themes_in_row(r.w);
        for (i, name) in self.cfg.theme_names().into_iter().enumerate() {
            let Some(t) = self.cfg.themes.get(name) else { continue };
            let x = r.x + INSET + (i % in_row) as f32 * (SWATCH_W + SWATCH_GAP);
            let card = RectF { x, y: r.y + 60.0 + (i / in_row) as f32 * SWATCH_STEP, w: SWATCH_W, h: 62.0 };
            let look = self.ptr.look(card);
            let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
            if *name == self.cfg.theme {
                p.round_rect_stroke(ring, R_CARD + 2.0, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(ring, R_CARD + 2.0, 1.5, lit(0x40, look));
            }
            // On a light window a see-through card would show grey.
            let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, if widgets::is_light() { 0xFF } else { t.tint.3.max(0xD0) });
            p.round_rect(card, R_CARD - 1.0, fill);
            p.sheen(card, R_CARD - 1.0, WHITE, 0x14);
            p.round_rect_stroke(card, R_CARD - 1.0, 1.0, faint(0x18));
            p.round_rect(RectF { x: card.x + 14.0, y: card.y + 14.0, w: 44.0, h: 10.0 }, 5.0, Rgba(t.text.0, t.text.1, t.text.2, 0xE0));
            p.circle(card.x + card.w - 18.0, card.y + 19.0, 5.0, t.accent);
            let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
            p.text(&theme_name(name), RectF { x: card.x + 14.0, y: card.y + 34.0, w: card.w - 20.0, h: 18.0 }, &st);
            if look == Look::Pressed {
                p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
            }
            hits.push((card, Hit::Theme(name.to_string())));
        }
    }

    /// Every language as a chip; "Same as Windows" says which one that is.
    fn draw_languages(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = languages_in_row(r.w);
        // The chips share the card's width.
        let w = (r.w - 2.0 * INSET - (in_row - 1) as f32 * LANG_GAP) / in_row as f32;
        let chosen = chosen_language(&self.cfg.general.language);
        for (i, (code, name)) in languages().into_iter().enumerate() {
            let x = r.x + INSET + (i % in_row) as f32 * (w + LANG_GAP);
            let chip = RectF { x, y: r.y + LANG_TOP + (i / in_row) as f32 * LANG_STEP, w, h: LANG_H };
            let system = code == crate::i18n::SYSTEM;
            let sub = system.then(|| crate::i18n::windows_lang().native_name());
            widgets::chip(p, &self.ptr, chip, if system { tr(name) } else { name }, sub, code == chosen);
            hits.push((chip, Hit::Language(code)));
        }
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: ink(), ..TextStyle::default() };
        let mut x = r.x + INSET;
        for app in list {
            let w = p.text_width(app, &st).ceil() + 40.0;
            let chip = RectF { x, y, w, h: 28.0 };
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: chip.w - 34.0, ..chip }, &st);
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => Some((table, key, min, max, step)),
            _ => None,
        }
    }
}

/// A tiny island as the logo, the app's name and "Settings".
/// Where the Support link sits: at the sidebar's foot, when that is
/// clear of the pages above it; otherwise only the About card has it.
fn support_spot(h: f32, pages: usize) -> Option<RectF> {
    let y = h - SUPPORT_FOOT - NAV_H;
    let below_pages = NAV_TOP + pages as f32 * NAV_STEP;
    (y >= below_pages).then_some(RectF { x: NAV_X, y, w: SIDEBAR_W - 2.0 * NAV_X, h: NAV_H })
}

/// A sidebar line, as Windows' navigation draws it: lit under the pointer;
/// when chosen, on a lighter layer with a short accent bar at its start.
fn nav_item(p: &mut Painter, r: RectF, look: Look, on: bool, colour: Rgba, glyph: char, name: &str) {
    let fill = match (on, look) {
        (true, Look::Pressed) | (false, Look::Hover) => 0x0A,
        (true, _) => 0x0F,
        (false, Look::Pressed) => 0x06,
        (false, Look::Idle) => 0x00,
    };
    if fill > 0 {
        p.round_rect(r, R_CONTROL, faint(fill));
    }
    if on {
        let bar = RectF { x: r.x, y: r.y + (r.h - NAV_BAR_H) / 2.0, w: NAV_BAR_W, h: NAV_BAR_H };
        p.round_rect(bar, NAV_BAR_W / 2.0, p.theme.accent);
    }
    p.icon(glyph, RectF { x: r.x + 14.0, w: NAV_ICON, ..r }, NAV_ICON, colour);
    let st = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &st);
}

/// The app's name over "Settings", beside its little notch.
fn draw_brand(p: &mut Painter) {
    let accent = p.theme.accent;
    p.round_rect(RectF { x: 20.0, y: 32.0, w: 26.0, h: 10.0 }, 5.0, Rgba(0, 0, 0, 0xFF));
    p.circle(41.0, 37.0, 2.0, accent);
    let title = TextStyle { size: 14.0, weight: 600, color: ink(), ..TextStyle::default() };
    p.text("PixelPerch", RectF { x: 56.0, y: 22.0, w: 160.0, h: 20.0 }, &title);
    let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: 56.0, y: 41.0, w: 160.0, h: 16.0 }, &sub);
}

/// The page's title, large as Windows' Settings has it, with its one line under it.
/// What the window says when a change couldn't be saved.
fn why_unsaved(e: &SaveError) -> String {
    match e {
        SaveError::Disk(_) => trf("Not saved. PixelPerch can't write to its folder: {}", &[&config::data_dir().display()]),
        SaveError::Refused(_) => tr("Not saved. There is a mistake in config.toml.").into(),
    }
}

/// The page's title and what it is about, or `trouble` in its place.
fn draw_head(p: &mut Painter, page: &Page, trouble: Option<&str>, x: f32, w: f32) {
    let title = TextStyle { size: 28.0, weight: 600, color: ink(), ..TextStyle::default() };
    p.text(tr(page.title), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
    let sub = TextStyle { size: 13.0, color: match trouble {
        Some(_) if widgets::is_light() => TROUBLE_LIGHT,
        Some(_) => TROUBLE,
        None => faint(0xA8),
    }, ..TextStyle::default() };
    p.text(trouble.unwrap_or(tr(page.subtitle)), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
}

/// Between two settings' cards in a group.
const ROW_GAP: f32 = 4.0;

/// A row's card: its rect, a little in from the next row on each side it has one.
fn row_card(r: RectF, first: bool, last: bool) -> RectF {
    let top = if first { 0.0 } else { ROW_GAP / 2.0 };
    let bottom = if last { 0.0 } else { ROW_GAP / 2.0 };
    RectF { y: r.y + top, h: r.h - top - bottom, ..r }
}

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;
/// The custom date format's field.
const DATE_FIELD_W: f32 = 220.0;

/// Theme cards.
const SWATCH_W: f32 = 104.0;
const SWATCH_GAP: f32 = 14.0;
const SWATCH_STEP: f32 = 76.0;

/// Language chips: from the row's top to the first, their least width and
/// their height, and the step from one line of them to the next.
const LANG_TOP: f32 = 60.0;
const LANG_W: f32 = 130.0;
const LANG_H: f32 = 42.0;
const LANG_GAP: f32 = 10.0;
const LANG_STEP: f32 = LANG_H + LANG_GAP;

fn languages_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + LANG_GAP) / (LANG_W + LANG_GAP)).max(1.0) as usize
}

/// The language row's height in a card this wide.
fn language_height(w: f32) -> f32 {
    LANG_TOP + languages().len().div_ceil(languages_in_row(w)) as f32 * LANG_STEP - LANG_GAP + 20.0
}

/// How many fit side by side in a row this wide.
fn themes_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + SWATCH_GAP) / (SWATCH_W + SWATCH_GAP)).max(1.0) as usize
}

fn row_height(r: &Row, w: f32, cfg: &Config, renaming: bool) -> f32 {
    match r.control {
        Control::Themes => 66.0 + cfg.themes.len().div_ceil(themes_in_row(w)) as f32 * SWATCH_STEP,
        Control::AiAssistants => apps::assistants_height(cfg, w, renaming),
        Control::AppPins => apps::pins_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::Player => apps::player_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::DataFolder => 150.0,
        Control::Backup => if backup_words(&backup::state()).is_some() { 134.0 } else { 108.0 },
        Control::Updates => {
            let rows = button_rows(&update_buttons(&crate::update::status()).map(|(label, _)| label), w - 2.0 * INSET).last().map_or(0, |last| *last);
            112.0 + rows as f32 * BUTTON_ROW
        }
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::WebUrl { .. } | Control::Hotkey { .. } => 120.0,
        Control::Language => language_height(w),
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// With Windows' transparency off there is no acrylic: paint a deep
/// background with soft colour glows so the frosted cards still read as glass.
pub fn aurora(p: &mut Painter, w: f32, h: f32) {
    p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, Rgba(0x0E, 0x0E, 0x14, 0xFF));
    let a = p.theme.accent;
    for (cx, cy, r, c) in [
        (w * 0.85, h * 0.10, h * 0.70, Rgba(a.0, a.1, a.2, 0x40)),
        (w * 0.30, h * 1.00, h * 0.80, Rgba(0x8A, 0x3F, 0xFC, 0x55)),
        (w * 0.02, h * 0.15, h * 0.45, Rgba(0xFF, 0x3D, 0x9A, 0x38)),
    ] {
        p.glow(cx, cy, r, c);
    }
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see the Notifications tab") };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

fn backup_words(s: &backup::State) -> Option<&'static str> {
    use backup::State;
    match s {
        State::Idle | State::Choosing => None,
        State::Saved => Some(tr("Saved. Anyone who has the file can read the notes in it.")),
        State::Ready => Some(tr("This replaces your settings, notes, tasks and reminders.")),
        State::Trouble(t) => Some(tr(t)),
    }
}

fn draw_backup(p: &mut Painter, ptr: &Pointer, r: RectF, s: &backup::State, hits: &mut Vec<(RectF, Hit)>) {
    let buttons = match s {
        backup::State::Ready => [(tr("Restore and restart"), Hit::Restore), (tr("Cancel"), Hit::ForgetBackup)],
        _ => [(tr("Export"), Hit::Export), (tr("Restore"), Hit::ChooseBackup)],
    };
    draw_buttons(p, ptr, r.x + INSET, r.y + 62.0, buttons, hits);
    if let Some(words) = backup_words(s) {
        let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
        p.text(words, RectF { x: r.x + INSET, y: r.y + 104.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    }
}

/// Where things stand (if there is anything to say), and what the button is for.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown if crate::store::STORE => check(tr("Updates come from the Microsoft Store")),
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let (words, ..) = update_words(status);
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let version = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    let line = match words {
        Some(w) => format!("{version} · {w}"),
        None => version,
    };
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    let all = update_buttons(status);
    let rows = button_rows(&all.each_ref().map(|(label, _)| *label), r.w - 2.0 * INSET);
    let mut x = r.x + INSET;
    for (i, (label, hit)) in all.into_iter().enumerate() {
        if i > 0 && rows[i] != rows[i - 1] {
            x = r.x + INSET;
        }
        let b = widgets::button(p, ptr, x, r.y + 68.0 + rows[i] as f32 * BUTTON_ROW, label);
        hits.push((b, hit));
        x += b.w + BUTTON_GAP;
    }
}

const BUTTON_GAP: f32 = 10.0;
/// From one line of buttons to the next.
const BUTTON_ROW: f32 = 40.0;

/// The buttons under the version.
fn update_buttons(status: &Status) -> [(&'static str, Hit); 4] {
    let (_, label, hit) = update_words(status);
    [(label, hit), (tr("Project page"), Hit::Project), ("YouTube", Hit::Channel), (tr("Support PixelPerch"), Hit::Support)]
}

/// Which line each button goes on in a card `w` wide. The widths are
/// estimates on the large side, so none reaches past the card.
fn button_rows(labels: &[&str], w: f32) -> Vec<usize> {
    let width = |s: &str| 40.0 + s.chars().map(|c| if c as u32 >= 0x2E80 { 13.5 } else { 7.5 }).sum::<f32>();
    let (mut x, mut row) = (0.0, 0);
    labels
        .iter()
        .map(|s| {
            let b = width(s);
            if x > 0.0 && x + b > w {
                (x, row) = (0.0, row + 1);
            }
            x += b + BUTTON_GAP;
            row
        })
        .collect()
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Black"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn is_light_theme(t: &Theme) -> bool {
    let Rgba(r, g, b, _) = t.text;
    u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b) < 1280
}

fn read_config() -> Config {
    let text = std::fs::read_to_string(config::config_path()).unwrap_or_default();
    config::parse(&text).unwrap_or_default()
}

fn shell_open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
/// The character a `WM_CHAR` completes: some (emoji) come as two.
fn joined(half: &mut Option<u16>, unit: u16) -> Option<char> {
    let first = half.take();
    if (0xD800..0xDC00).contains(&unit) {
        *half = Some(unit);
        return None;
    }
    char::decode_utf16(first.into_iter().chain([unit])).last()?.ok()
}

fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    let (x, y) = at?;
    hits.iter().rev().map(|(r, _)| *r).find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        let mut v = View { pages, page, cfg: Config::default(), scroll: 0.0, sidebar_scroll: 0.0, tabs_expanded: false, drag: None, provider: 0, apps_said: None, unsaved: None, ptr, size: (W, H), flip: None, web_field: Field::default(), web_problem: None, name_field: Field::with_room(crate::ai::MAX_NAME), name_edit: None, name_problem: None, target_field: Field::with_room(400), icon_said: None, icon_wait: None, key_field: Field::with_room(40), key_problem: None, name_bad: false, target_bad: false, icon_pick_key: None, key_row: None, half_char: None };
        v.clamp_scroll();
        v
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| v.draw(p, true, &mut hits));
        hits
    }

    #[test]
    fn support_sits_at_the_sidebar_foot_only_when_it_fits_under_the_pages() {
        let n = pages().len();
        let h = (NAV_TOP + n as f32 * NAV_STEP + 60.0).max(H);
        let r = support_spot(h, n).expect("room when tall enough");
        assert!(r.y >= NAV_TOP + n as f32 * NAV_STEP, "under the last page");
        assert!(r.y + r.h <= h, "inside the window");
        assert_eq!(support_spot(NAV_TOP + n as f32 * NAV_STEP, n), None, "no room, no link");
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn a_change_that_was_not_saved_says_why() {
        assert!(why_unsaved(&SaveError::Disk("denied".into())).contains("folder"));
        assert!(why_unsaved(&SaveError::Refused("bad".into())).contains("config.toml"));
        let mut v = view("General", Pointer::default());
        v.unsaved = Some("Not saved. PixelPerch can't write to its folder: C:\\Program Files\\PixelPerch\\data".into());
        crate::ui::painter::shot::take("settings-unsaved", 900, 300, |p| v.draw(p, true, &mut Vec::new()));
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDEBAR_W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko"), (Lang::Es, "es"), (Lang::He, "he")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Taskbar", Pointer::default()));
        }
        set(Lang::En);
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_hebrew() {
        use crate::i18n::{Lang, set};
        set(Lang::He);
        for (theme, light) in [("dark", false), ("light", true)] {
            widgets::set_light(light);
            for (title, name) in [("Appearance", "appearance"), ("General", "general")] {
                let mut v = view(title, Pointer::default());
                if light {
                    v.cfg = config::parse("theme = \"light\"").expect("config");
                }
                let mut hits = Vec::new();
                let accent = widgets::window_accent(v.cfg.active_theme().accent);
                crate::ui::painter::shot::take(&format!("settings-he-{theme}-{name}"), W as u32, H as u32, |p| {
                    let t = Theme { text: ink(), subtext: faint(0x9E), accent, ..Theme::default() };
                    let t: &'static Theme = Box::leak(Box::new(t));
                    p.theme = t;
                    v.draw(p, true, &mut hits);
                });
            }
        }
        widgets::set_light(false);
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_about() {
        drawn("settings-about", &view("Data & about", Pointer::default()));
        backup::pretend_chosen(&std::env::temp_dir().join("no-such-folder"));
        crate::i18n::set(crate::i18n::Lang::De);
        let mut narrow = view("Data & about", Pointer::default());
        narrow.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-backup-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut Vec::new()));
        crate::i18n::set(crate::i18n::Lang::En);
        backup::forget();
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("AI", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        language.clamp_scroll();
        drawn("settings-language", &language);
        drawn("settings-appearance", &view("Appearance", at(120.0, 98.0)));
        drawn("settings-taskbar", &view("Taskbar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("Data & about", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Taskbar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut hits));
    }

    #[test]
    fn buttons_that_dont_fit_go_on_the_next_line() {
        let labels = ["Check for updates", "Project page", "YouTube", "Support PixelPerch"];
        assert_eq!(button_rows(&labels, 900.0), [0, 0, 0, 0]);
        assert_eq!(button_rows(&labels, 460.0), [0, 0, 0, 1]);
        assert_eq!(button_rows(&labels, 10.0), [0, 1, 2, 3], "one a line at worst, never an empty line");
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
