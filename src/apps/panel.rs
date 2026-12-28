//! The Apps tab: a grid of the apps and websites the user pinned.

use crate::config::AiApp;
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const COLUMNS: usize = 7;
const GAP: f32 = 8.0;
const RADIUS: f32 = 16.0;
const TILE_ALPHA: u8 = 0x12;
const LOGO: f32 = 30.0;
const LABEL_H: f32 = 16.0;
const SPACE: f32 = 10.0;
const GLYPH_APP: char = '\u{E71D}';
const GLYPH_SITE: char = '\u{E774}';

#[derive(Default)]
pub struct AppsPanel {
    pins: Vec<AiApp>,
    scroll: f32,
    max_scroll: f32,
    slots: Vec<RectF>,
    /// Right-click context menu: `(pin_index, menu_rect)`.
    menu: Option<(usize, RectF)>,
    /// Active drag reorder: `(from_index, current_target_index)`.
    dragging: Option<(usize, usize)>,
}

/// Tile width never fills the whole row: a few pinned apps stay a neat,
/// centred block instead of a couple of very wide cards.
const TILE_W: f32 = 96.0;

fn tiles(n: usize, area: RectF) -> Vec<RectF> {
    let cols = n.clamp(1, COLUMNS);
    let rows = n.div_ceil(cols).max(1);
    let w = ((area.w - GAP * (cols - 1) as f32) / cols as f32).min(TILE_W);
    let h = ((area.h - GAP * (rows - 1) as f32) / rows as f32).min(88.0);
    let grid_w = w * cols as f32 + GAP * (cols - 1) as f32;
    let used = h * rows as f32 + GAP * (rows - 1) as f32;
    let left = area.x + ((area.w - grid_w) / 2.0).max(0.0);
    let top = area.y + ((area.h - used) / 2.0).max(0.0);
    (0..n).map(|i| RectF { x: left + (i % cols) as f32 * (w + GAP), y: top + (i / cols) as f32 * (h + GAP), w, h }).collect()
}

impl AppsPanel {
    fn reload(&mut self, ctx: &mut Ctx) {
        self.pins = ctx.cfg.apps.pins.clone();
        if self.pins.iter().any(|p| crate::ai::is_site(&p.target)) {
            crate::ai::icons::start(ctx.tx.clone());
        }
        if self.pins.iter().any(|p| !crate::ai::is_site(&p.target)) {
            crate::ui::app_icons::start(ctx.tx.clone());
        }
    }

    fn open(&self, i: usize, ctx: &mut Ctx) {
        let Some(pin) = self.pins.get(i) else { return };
        crate::apps::launch(&pin.target);
        ctx.tx.send(AppEvent::CloseIsland);
    }

    fn draw_icon(&self, p: &mut Painter, icon: RectF, target: &str, theme: &crate::config::Theme) {
        if crate::ai::is_site(target) {
            match crate::ai::icons::get(target) {
                Some(bmp) => p.scaled_image(&bmp, icon),
                None => p.icon(GLYPH_SITE, icon, 22.0, theme.text),
            }
        } else {
            match crate::ui::app_icons::get(target) {
                Some(bmp) => p.scaled_image(&bmp, icon),
                None => p.icon(GLYPH_APP, icon, 22.0, theme.subtext),
            }
        }
    }
}

impl Panel for AppsPanel {
    fn id(&self) -> PanelId {
        PanelId::Apps
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.reload(ctx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {}

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let n = self.pins.len();
        if n == 0 {
            let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(crate::i18n::tr("No pinned apps. Right-click one in Search, or add one in Settings."), area, &st);
            return;
        }
        let slots = tiles(n, area);
        self.slots = slots.iter().map(|s| RectF { y: s.y - self.scroll, ..*s }).collect();
        let total_h = slots.last().map(|s| s.y + s.h - area.y).unwrap_or(0.0);
        self.max_scroll = (total_h - area.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
        p.push_clip(area);
        for i in 0..n {
            let slot = RectF { y: slots[i].y - self.scroll, ..slots[i] };
            if slot.y + slot.h < area.y || slot.y > area.y + area.h {
                continue;
            }
            let item = &self.pins[i];
            p.round_rect(slot, RADIUS, crate::config::Rgba(theme.text.0, theme.text.1, theme.text.2, TILE_ALPHA));
            let logo_size = LOGO;
            let y = slot.y + (slot.h - logo_size - SPACE - LABEL_H) / 2.0;
            let logo = RectF { x: slot.x + (slot.w - logo_size) / 2.0, y, w: logo_size, h: logo_size };
            self.draw_icon(p, logo, &item.target, &theme);
            let name = TextStyle { size: 11.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            p.text(&item.name, RectF { y: y + logo_size + SPACE, h: LABEL_H, ..slot }, &name);
            hits.push(HitRegion { rect: slot, action: Action::Apps(i), drag: true });
        }
        p.pop_clip();
        if let Some((_idx, mrect)) = self.menu {
            p.round_rect(mrect, 8.0, crate::config::Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xEE));
            p.round_rect_stroke(mrect, 8.0, 1.0, crate::config::Rgba(theme.text.0, theme.text.1, theme.text.2, 0x28));
            let row_h = mrect.h / 2.0;
            let st = TextStyle { size: 11.5, weight: 500, color: theme.text, align: Align::Center, ..TextStyle::default() };
            let pin_rc = RectF { x: mrect.x, y: mrect.y, w: mrect.w, h: row_h };
            let del_rc = RectF { x: mrect.x, y: mrect.y + row_h, w: mrect.w, h: row_h };
            p.text(crate::i18n::tr("Pin to top"), pin_rc, &st);
            p.text(crate::i18n::tr("Delete"), del_rc, &TextStyle { color: crate::config::Rgba(0xFF, 0x45, 0x3A, 0xFF), ..st });
            hits.push(HitRegion { rect: pin_rc, action: Action::Apps(usize::MAX - 1), drag: false });
            hits.push(HitRegion { rect: del_rc, action: Action::Apps(usize::MAX), drag: false });
        }
        if self.max_scroll > 0.0 {
            let thumb_h = (area.h * (area.h / (area.h + self.max_scroll))).max(24.0);
            let thumb_y = area.y + (self.scroll / self.max_scroll) * (area.h - thumb_h);
            p.round_rect(RectF { x: area.x + area.w - 4.0, y: thumb_y, w: 3.0, h: thumb_h }, 1.5, crate::config::Rgba(theme.subtext.0, theme.subtext.1, theme.subtext.2, 0x66));
        }
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.max_scroll <= 0.0 {
            return false;
        }
        self.scroll = (self.scroll - delta as f32 / 120.0 * 48.0).clamp(0.0, self.max_scroll);
        true
    }

    fn on_right_click(&mut self, x: f32, y: f32, _ctx: &mut Ctx) -> bool {
        let Some(idx) = self.slots.iter().position(|r| r.contains(x, y)) else {
            self.menu = None;
            return true;
        };
        let mw = 96.0;
        let mh = 52.0;
        self.menu = Some((idx, RectF { x, y, w: mw, h: mh }));
        true
    }

    fn on_action(&mut self, action: &Action, ctx: &mut Ctx) -> bool {
        if let Action::Apps(i) = *action {
            if i == usize::MAX - 1 {
                if let Some((idx, _)) = self.menu.take()
                    && idx < self.pins.len()
                    && idx > 0
                {
                    let item = self.pins.remove(idx);
                    self.pins.insert(0, item);
                    let toml_pins: Vec<String> = self.pins.iter().map(|p| format!("{{ name = {:?}, target = {:?} }}", p.name, p.target)).collect();
                    let _ = crate::settings::edit::save_key("apps", "pins", &format!("[{}]", toml_pins.join(", ")));
                }
                return true;
            }
            if i == usize::MAX {
                if let Some((idx, _)) = self.menu.take()
                    && idx < self.pins.len()
                {
                    self.pins.remove(idx);
                    let toml_pins: Vec<String> = self.pins.iter().map(|p| format!("{{ name = {:?}, target = {:?} }}", p.name, p.target)).collect();
                    let _ = crate::settings::edit::save_key("apps", "pins", &format!("[{}]", toml_pins.join(", ")));
                }
                return true;
            }
            if self.menu.is_some() {
                self.menu = None;
                return true;
            }
            self.open(i, ctx);
        }
        false
    }

    fn on_press(&mut self, x: f32, y: f32, _ctx: &mut Ctx) -> bool {
        if let Some(idx) = self.slots.iter().position(|r| r.contains(x, y)) {
            self.dragging = Some((idx, idx));
        }
        false
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        let Some((from, cur)) = self.dragging else { return };
        let Some(over) = self.slots.iter().position(|r| r.contains(x, y)) else { return };
        if over != cur && cur < self.pins.len() && over < self.pins.len() {
            let item = self.pins.remove(cur);
            self.pins.insert(over, item);
            self.dragging = Some((from, over));
        }
    }

    fn on_press_end(&mut self, _let_go: bool, _ctx: &mut Ctx) -> bool {
        if let Some((from, cur)) = self.dragging.take()
            && from != cur
        {
            let toml_pins: Vec<String> = self.pins.iter().map(|p| format!("{{ name = {:?}, target = {:?} }}", p.name, p.target)).collect();
            let _ = crate::settings::edit::save_key("apps", "pins", &format!("[{}]", toml_pins.join(", ")));
            return true;
        }
        false
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut Ctx) -> bool {
        if matches!(event, AppEvent::ConfigChanged) {
            self.dragging = None;
            self.reload(ctx);
            return true;
        }
        false
    }
}
