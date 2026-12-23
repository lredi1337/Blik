//! Отрисовка интерфейса. Все размеры в DIP.

use crate::app::{App, Cmd, Drag, Engine, Id, Item, LOOK, Page, View};
use crate::files::{self, Kind};
use crate::gfx::{Font, R, rgba};
use crate::keys::{self, Do};
use crate::lang::{self, tr, trf};
use crate::settings::{self as set, Job, Line, OPTS, TABS};
use crate::subs::Lines;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Matrix3x2;

const BG: u32 = 0x111113;
const PANEL: u32 = 0x1c1c1f;
/// Высота строки меню.
pub const ROW: f32 = 32.0;
/// Высота строки недавних файлов на стартовом экране.
const RECENT_H: f32 = 46.0;
/// Сколько места справа занимают стрелки и значение между ними: в узкой строке меньше.
fn step(row: f32) -> f32 {
    if row < 440.0 { 164.0 } else { 200.0 }
}

impl App {
    /// Нижняя полоса управления: щелчок по ней не ставит на паузу.
    pub fn panel(&self) -> Option<R> {
        let (w, h) = self.size();
        self.is_media().then(|| R::new(0.0, h - 72.0, w, 72.0))
    }

    /// Все активные области; одна таблица и для рисования, и для мыши.
    pub fn layout(&self) -> Vec<(Id, R)> {
        let (w, h) = self.size();
        let mut v = vec![];
        if !self.full {
            let mut x = w;
            for id in [Id::Close, Id::Max, Id::Min] {
                x -= 46.0;
                v.push((id, R::new(x, 0.0, 46.0, 32.0)));
            }
        }
        if let Some(tab) = self.settings {
            // Окно настроек закрывает собой всё остальное.
            self.settings_layout(tab, &mut v);
            return v;
        }
        if self.menu {
            let m = self.menu_rect();
            let items = self.items();
            let n = items.len();
            for (k, i) in (self.scroll..n.min(self.scroll + self.rows_fit())).enumerate() {
                let y = m.y + 6.0 + k as f32 * ROW;
                if let Some(Item::Step(k)) = items.get(i) {
                    v.push((Id::Adj(*k, 1), R::new(m.x + m.w - 40.0, y + 2.0, 28.0, 28.0)));
                    v.push((Id::Adj(*k, -1), R::new(m.x + m.w - 136.0, y + 2.0, 28.0, 28.0)));
                }
                if matches!(items.get(i), Some(Item::File(_))) && self.list.len() > 1 {
                    v.push((Id::Drop(i as u16), R::new(m.x + m.w - 38.0, y + 2.0, 28.0, 28.0)));
                }
                if items.get(i) == Some(&Item::ListHead) {
                    v.push((Id::ListAdd, R::new(m.x + m.w - 38.0, y + 2.0, 28.0, 28.0)));
                    v.push((Id::ListSave, R::new(m.x + m.w - 70.0, y + 2.0, 28.0, 28.0)));
                }
                v.push((Id::Row(i as u16), R::new(m.x + 6.0, m.y + 6.0 + k as f32 * ROW, m.w - 12.0, ROW)));
            }
            v.push((Id::Blank, m));
        }
        if !self.full && self.path.is_some() {
            v.push((Id::Open, R::new(8.0, 4.0, 36.0, 32.0)));
        }
        if self.picking.is_some() {
            self.pick_layout(&mut v);
            return v;
        }
        if self.path.is_none() {
            v.push((Id::More, R::new(w - 50.0, h - 44.0, 36.0, 34.0)));
            let y = self.start_y();
            v.push((Id::Open, R::new((w / 2.0 - 80.0).round(), y + 98.0, 160.0, 40.0)));
            let rw = (w - 48.0).min(460.0).round();
            for i in 0..self.recent_fit() {
                v.push((Id::Recent(i as u8), R::new(((w - rw) / 2.0).round(), y + 196.0 + i as f32 * RECENT_H, rw, RECENT_H - 4.0)));
            }
            return v;
        }
        let many = self.list.len() > 1;
        let (cx, cy) = ((w / 2.0).round(), (h / 2.0).round());
        let around = |x: f32, y: f32, d: f32| R::new(x - d / 2.0, y - d / 2.0, d, d);
        // Правый нижний угол заполняется справа налево.
        let (row, mut x) = (h - 44.0, w - 14.0);
        let mut put = |v: &mut Vec<(Id, R)>, id: Id, bw: f32| {
            // В узком окне необязательные кнопки не налезают на левые.
            if matches!(id, Id::Loop | Id::Ab | Id::Speed | Id::Sleep) && x - bw < 126.0 {
                return;
            }
            x -= bw;
            v.push((id, R::new(x, row, bw, 34.0)));
        };
        put(&mut v, Id::Full, 36.0);
        put(&mut v, Id::More, 36.0);
        if self.is_media() {
            if many || self.own_list {
                put(&mut v, Id::List, 36.0);
            }
            if self.kind == Kind::Video && self.has_video {
                put(&mut v, Id::Crop, 36.0);
            }
            if !self.chapters().is_empty() {
                put(&mut v, Id::Chapter, 36.0);
            }
            if self.has_tracks() {
                put(&mut v, Id::Tracks, 36.0);
            }
            // Повторы, скорость и таймер сна видны, только когда включены.
            if self.looped {
                put(&mut v, Id::Loop, 36.0);
            }
            if self.rate != 2 {
                put(&mut v, Id::Speed, 52.0);
            }
            if self.ab.is_some() {
                put(&mut v, Id::Ab, 48.0);
            }
            if self.sleep > 0 {
                put(&mut v, Id::Sleep, if self.sleep_left().is_some() { 60.0 } else { 36.0 });
            }
            let end = v.iter().filter(|b| b.1.y == row).map(|b| b.1.x).fold(w, f32::min);
            let mut left = 14.0;
            v.push((Id::Seek, R::new(20.0, h - 66.0, w - 40.0, 20.0)));
            if self.kind == Kind::Audio && !self.has_video {
                let y = h - 112.0;
                v.push((Id::Play, around(cx, y, 60.0)));
                v.push((Id::Prev, around(cx - 72.0, y, 44.0)));
                v.push((Id::Next, around(cx + 72.0, y, 44.0)));
            } else {
                v.push((Id::Play, around(cx, cy, 76.0)));
                v.push((Id::Back, around(cx - 96.0, cy, 52.0)));
                v.push((Id::Forward, around(cx + 96.0, cy, 52.0)));
                if many {
                    v.push((Id::Prev, R::new(14.0, row, 36.0, 34.0)));
                    v.push((Id::Next, R::new(50.0, row, 36.0, 34.0)));
                    left = 86.0;
                }
            }
            v.push((Id::Mute, R::new(left, row, 36.0, 34.0)));
            // Громкость раскрывается, когда мышь подошла к значку.
            if matches!(self.hover, Some(Id::Mute | Id::Volume)) || self.drag == Some(Drag::Volume) {
                // В узком окне ползунок короче, чтобы не налезть на кнопки справа.
                let vw = (end - left - 40.0).clamp(40.0, 96.0);
                v.push((Id::Volume, R::new(left + 36.0, row, vw, 34.0)));
                left += vw;
            }
            // Время стоит сразу за громкостью и уступает место кнопкам справа.
            let d = self.duration();
            let cw = clock_width(&self.clock_text(d, d));
            if left + 38.0 + cw <= end {
                v.push((Id::Clock, R::new(left + 38.0, row, cw, 34.0)));
            }
        } else {
            if self.photo.is_some() {
                put(&mut v, Id::Rotate, 36.0);
                put(&mut v, Id::ZoomLabel, 56.0);
            }
            if many {
                v.push((Id::Prev, around(40.0, cy, 48.0)));
                v.push((Id::Next, around(w - 40.0, cy, 48.0)));
            }
        }
        v
    }

    /// Сколько недавних файлов помещается на стартовом экране.
    fn recent_fit(&self) -> usize {
        (((self.size().1 - 40.0 - 196.0 - 44.0) / RECENT_H).max(0.0) as usize).min(self.recent.len()).min(6)
    }

    /// Экран первого запуска: где заголовок и какой высоты строка.
    fn pick_place(&self) -> (f32, f32) {
        let (h, n) = (self.size().1, lang::ALL.len().div_ceil(2) as f32);
        let row = ((h - 150.0) / n).clamp(17.0, 38.0).floor();
        (((h - 84.0 - n * row) / 2.0).max(36.0).round(), row)
    }

    /// Языки в два столбца, сверху вниз.
    fn pick_layout(&self, v: &mut Vec<(Id, R)>) {
        let ((y, row), w, half) = (self.pick_place(), self.size().0, lang::ALL.len().div_ceil(2));
        let cw = ((w - 56.0) / 2.0).min(240.0).round();
        for i in 0..lang::ALL.len() {
            let x = (w / 2.0).round() + if i < half { -cw - 4.0 } else { 4.0 };
            v.push((Id::Pick(i as u8), R::new(x, y + 84.0 + (i % half) as f32 * row, cw, row - if row > 24.0 { 4.0 } else { 1.0 })));
        }
    }

    /// Верх надписи «Blik» на стартовом экране.
    fn start_y(&self) -> f32 {
        let n = self.recent_fit();
        let tall = if n > 0 { 196.0 + n as f32 * RECENT_H } else { 138.0 };
        ((self.size().1 - tall) / 2.0 + if n > 0 { 8.0 } else { 3.0 }).round()
    }

    /// Сколько строк меню помещается над полосой управления.
    pub fn rows_fit(&self) -> usize {
        (((self.size().1 - 72.0 - 60.0) / ROW) as usize).max(3)
    }

    pub fn menu_rect(&self) -> R {
        let (w, h) = self.size();
        let n = self.items().len().min(self.rows_fit());
        let wide = if matches!(self.page, Page::Recent | Page::List | Page::Sound) { 420.0f32 } else { 320.0 };
        let (mw, mh) = (wide.min(w - 28.0), n as f32 * ROW + 12.0);
        match self.menu_at {
            Some((x, y)) => R::new(x.min(w - mw - 8.0).max(8.0), y.min(h - mh - 8.0).max(8.0), mw, mh),
            None => R::new(w - 14.0 - mw, h - 76.0 - mh, mw, mh),
        }
    }

    /// Окно настроек и ширина списка разделов слева.
    fn settings_rect(&self) -> (R, f32) {
        let (w, h) = self.size();
        let (pw, ph) = ((w - 24.0).min(740.0), (h - 72.0).min(500.0));
        let r = R::new(((w - pw) / 2.0).round(), ((h - ph) / 2.0).max(36.0).round(), pw.round(), ph.round());
        // В узком окне от разделов остаются только значки.
        (r, if pw >= 600.0 { 186.0 } else { 52.0 })
    }

    fn line_h(&self) -> f32 {
        if matches!(self.settings, Some(set::KEYS | set::LANGUAGE)) { 27.0 } else { 52.0 }
    }

    /// Сколько строк настроек видно сразу.
    pub fn lines_fit(&self) -> usize {
        (((self.settings_rect().0.h - 68.0) / self.line_h()) as usize).max(1)
    }

    fn settings_layout(&self, tab: u8, v: &mut Vec<(Id, R)>) {
        let (p, side) = self.settings_rect();
        v.push((Id::Shut, R::new(p.x + p.w - 44.0, p.y + 12.0, 32.0, 32.0)));
        let th = ((p.h - 62.0) / TABS.len() as f32).min(40.0);
        for i in 0..TABS.len() {
            v.push((Id::Tab(i as u8), R::new(p.x + 8.0, p.y + 56.0 + i as f32 * th, side - 16.0, th - 4.0)));
        }
        let lh = self.line_h();
        let (x, w) = (p.x + side + 8.0, p.w - side - 20.0);
        for (k, (i, l)) in TABS[tab as usize].lines.iter().enumerate().skip(self.scroll).take(self.lines_fit()).enumerate() {
            let y = p.y + 56.0 + k as f32 * lh;
            let arrows = match l {
                Line::Opt(o) => !OPTS[*o].vals.is_empty(),
                Line::Now(a) => self.can_adjust(*a),
                Line::Device => self.devices.len() > 1,
                _ => false,
            };
            if arrows {
                v.push((Id::SetBy(i as u8, 1), R::new(x + w - 40.0, y + 11.0, 28.0, 28.0)));
                v.push((Id::SetBy(i as u8, -1), R::new(x + w - step(w), y + 11.0, 28.0, 28.0)));
            }
            v.push((Id::Set(i as u8), R::new(x, y, w, lh - 2.0)));
        }
        v.push((Id::Blank, p));
    }

    fn draw_settings(&self, tab: u8, all: Vec<(Id, R)>) {
        let (g, a) = (&self.g, self.alpha);
        let white = |o: f32| rgba(0xffffff, o * a);
        let (w, h) = self.size();
        // Затемняем слегка: видно, как меняются субтитры и кадр.
        g.fill(R::new(0.0, 0.0, w, h), 0.0, rgba(0, 0.4 * a));
        let (p, side) = self.settings_rect();
        for (id, r) in all.into_iter().rev() {
            self.draw_control(id, r);
            if id == Id::Blank {
                g.fill(R::new(p.x + side, p.y + 12.0, 1.0, p.h - 24.0), 0.0, white(0.08));
                let title = tr(TABS[tab as usize].name);
                g.text(title, Font::Head, R::new(p.x + side + 20.0, p.y + 10.0, p.w - side - 70.0, 36.0), white(0.96));
                if tab == set::KEYS {
                    let tw = g.width(title, Font::Head);
                    let hint = match self.grab {
                        Some(_) => tr("grab"),
                        None if self.note.is_empty() => tr("grab_tip"),
                        None => &self.note,
                    };
                    g.text(hint, Font::Small, R::new(p.x + side + 36.0 + tw, p.y + 12.0, p.w - side - 86.0 - tw, 36.0), white(0.55));
                }
                if side > 60.0 {
                    g.text(tr("settings"), Font::Text, R::new(p.x + 20.0, p.y + 10.0, side - 28.0, 36.0), white(0.55));
                }
            }
        }
        // Есть что прокрутить: тонкая полоска справа.
        let (n, fit) = (TABS[tab as usize].lines.len(), self.lines_fit());
        if n > fit {
            let (y, len) = (p.y + 56.0, p.h - 68.0);
            let k = len / n as f32;
            g.fill(R::new(p.x + p.w - 7.0, y + k * self.scroll as f32, 3.0, k * fit as f32), 1.5, white(0.3));
        }
    }

    fn draw_line(&self, l: Line, r: R, glow: f32) {
        let (g, a) = (&self.g, self.alpha);
        let white = |o: f32| rgba(0xffffff, o * a);
        let kw = (r.w * 0.36).min(150.0);
        if let Line::Bind(i) = l {
            let (i, code) = (i as usize, self.keys[i as usize]);
            let grab = self.grab == Some(i);
            g.fill(r, 6.0, white(if grab { 0.18 } else { 0.05 + 0.07 * glow }));
            let (key, ink) = match code {
                _ if grab => (tr("press").into(), rgba(0xffb340, a)),
                0 => (tr("key_none").into(), white(0.4)),
                _ => (keys::name(code), white(0.96)),
            };
            g.text(&key, Font::Text, R::new(r.x + 12.0, r.y, kw - 12.0, r.h), ink);
            return g.text(tr(keys::BINDS[i].name), Font::Text, R::new(r.x + 12.0 + kw, r.y, r.w - kw - 16.0, r.h), white(0.75));
        }
        if let Line::Lang(i) = l {
            let on = self.lang == i as usize;
            g.fill(r, 6.0, white(if on { 0.14 } else { 0.05 + 0.07 * glow }));
            if on {
                g.text("\u{E73E}", Font::SmallIcon, R::new(r.x + 4.0, r.y, 28.0, r.h), white(1.0));
            }
            let name = if i == 0 { tr("dev_win") } else { lang::ALL[i as usize - 1].name };
            return g.text(name, Font::Text, R::new(r.x + 34.0, r.y, r.w - 46.0, r.h), white(if on { 1.0 } else { 0.86 }));
        }
        if let Line::Key(k, what) = l {
            // Рядом с «+» и «−» ещё и колесо мыши.
            let wheel = if what == "fx_zoom" { format!("{k},  {}", tr("wheel")) } else { k.into() };
            g.text(&wheel, Font::Text, R::new(r.x + 12.0, r.y, kw - 12.0, r.h), white(0.6));
            return g.text(tr(what), Font::Text, R::new(r.x + 12.0 + kw, r.y, r.w - kw - 16.0, r.h), white(0.5));
        }
        let live = match l {
            Line::Now(k) => self.can_adjust(k),
            Line::Loop => self.is_media(),
            _ => true,
        };
        let now = tr("h_until");
        let version = format!("{}  ·  {}  ·  {}", trf("version", &[&env!("CARGO_PKG_VERSION")]), env!("CARGO_PKG_AUTHORS"), env!("CARGO_PKG_LICENSE"));
        // Название, пояснение, значение, положение выключателя.
        let (name, hint, val, on): (&str, &str, String, Option<bool>) = match l {
            Line::Opt(i) => {
                let (o, v) = (&OPTS[i], self.opts[i]);
                let hint = if o.hint.is_empty() { "" } else { tr(o.hint) };
                if o.vals.is_empty() { (tr(o.name), hint, String::new(), Some(v == 1)) } else { (tr(o.name), hint, set::value(o.vals[v as usize]), None) }
            }
            Line::Now(k) => {
                let (name, off) = match k {
                    set::SPEED => (tr("speed"), tr("h_media")),
                    set::SLEEP => (tr("sleep"), tr("h_media")),
                    set::SOUND_SHIFT => (tr("sh_sound"), tr("h_video")),
                    _ => (tr("sh_subs"), tr("h_subs")),
                };
                let on = match k {
                    set::SPEED => tr("h_speed"),
                    set::SLEEP => tr("h_sleep"),
                    _ => tr("h_file"),
                };
                (name, if live { on } else { off }, if live { self.adjust_text(k) } else { String::new() }, None)
            }
            Line::Device => {
                // В узкую строку помещается только начало: «Наушники (…)».
                let name = self.devices.get(self.device_at()).map_or("", |d| if self.device_at() == 0 { tr("dev_win") } else { d.1.split(" (").next().unwrap_or("") });
                (tr("device"), tr("h_device"), name.into(), None)
            }
            Line::Loop => (tr("loop"), if live { now } else { tr("h_media") }, String::new(), Some(self.looped)),
            Line::Top => (tr("top"), now, String::new(), Some(self.top)),
            Line::Stats => (tr("stats"), tr("h_stats"), String::new(), Some(self.stats.is_some())),
            Line::Do(j) => {
                let sure = self.sure == Some(j);
                match j {
                    Job::Assoc => (tr("assoc"), tr("h_assoc"), "\u{E8A7}".into(), None),
                    Job::Forget if sure => (tr("forget_sure"), tr("h_forget_sure"), String::new(), None),
                    Job::Forget => (tr("forget"), tr("h_forget"), String::new(), None),
                    Job::Keys if sure => (tr("keys_sure"), tr("h_keys_sure"), String::new(), None),
                    Job::Keys => (tr("keys_back"), tr("h_keys"), String::new(), None),
                    Job::Reset if sure => (tr("reset_sure"), tr("h_reset_sure"), String::new(), None),
                    Job::Reset => (tr("reset"), tr("h_reset"), String::new(), None),
                }
            }
            Line::Version => ("Blik", &version, String::new(), None),
            Line::Ffmpeg => ("FFmpeg", if crate::ff::available() { tr("ff_yes") } else { tr("ff_no") }, String::new(), None),
            Line::Key(..) | Line::Bind(_) | Line::Lang(_) => return,
        };
        let k = if live { 1.0 } else { 0.4 };
        let idle = matches!(l, Line::Version | Line::Ffmpeg) || !live;
        if !idle {
            g.fill(r, 8.0, white(0.05 + 0.07 * glow));
        }
        let side = if !val.is_empty() && !matches!(l, Line::Do(_)) { step(r.w) + 8.0 } else { 60.0 };
        let tw = (r.w - 12.0 - side).max(0.0);
        let warn = matches!(l, Line::Do(j) if self.sure == Some(j));
        let ink = if warn { rgba(0xffb340, a) } else { white(0.94 * k) };
        if hint.is_empty() {
            g.text(name, Font::Text, R::new(r.x + 12.0, r.y, tw, r.h), ink);
        } else {
            g.text(name, Font::Text, R::new(r.x + 12.0, r.y + 6.0, tw, 20.0), ink);
            g.text(&self.with_keys(hint), Font::Small, R::new(r.x + 12.0, r.y + 25.0, tw, 18.0), white(0.5 * k));
        }
        if let Some(on) = on {
            let b = R::new(r.x + r.w - 52.0, r.y + (r.h - 22.0) / 2.0, 40.0, 22.0);
            g.fill(b, 11.0, white(if on { 0.95 } else { 0.18 + 0.1 * glow } * k));
            let x = if on { b.x + b.w - 19.0 } else { b.x + 3.0 };
            g.fill(R::new(x, b.y + 3.0, 16.0, 16.0), 8.0, if on { rgba(PANEL, a) } else { white(0.8 * k) });
        } else if matches!(l, Line::Do(_)) {
            g.text(&val, Font::Icon, R::new(r.x + r.w - 52.0, r.y, 40.0, r.h), white(0.6));
        } else if !val.is_empty() {
            g.text(&val, Font::Center, R::new(r.x + r.w - step(r.w) + 28.0, r.y, step(r.w) - 68.0, r.h), white(0.94));
        }
    }

    fn draw_stats(&self, v: &[(&'static str, String)]) {
        let g = &self.g;
        let w = (self.size().0 - 32.0).min(400.0);
        let r = R::new(16.0, 48.0, w, v.len() as f32 * 21.0 + 18.0);
        g.fill(r, 10.0, rgba(PANEL, 0.86));
        for (i, (k, s)) in v.iter().enumerate() {
            let y = r.y + 9.0 + i as f32 * 21.0;
            g.text(k, Font::Text, R::new(r.x + 14.0, y, 90.0, 21.0), rgba(0xffffff, 0.5));
            g.text(s, Font::Text, R::new(r.x + 106.0, y, w - 118.0, 21.0), rgba(0xffffff, 0.94));
        }
    }

    fn animate(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;
        let want = if self.ui_wanted() { 1.0 } else { 0.0 };
        if self.alpha != want {
            let up = want > self.alpha;
            self.alpha = if up { (self.alpha + dt / 0.12).min(1.0) } else { (self.alpha - dt / 0.25).max(0.0) };
            self.dirty = true;
        }
        if let Some(id) = self.hover
            && !self.fx.iter().any(|f| f.0 == id)
        {
            self.fx.push((id, 0.0, 0.0));
        }
        let (hover, press) = (self.hover, self.press);
        let step = |v: f32, on: bool, up: f32, down: f32| if on { (v + dt / up).min(1.0) } else { (v - dt / down).max(0.0) };
        for f in &mut self.fx {
            let on = hover == Some(f.0);
            let n = (f.0, step(f.1, on, 0.08, 0.16), step(f.2, on && press == Some(f.0), 0.05, 0.2));
            if n != *f {
                *f = n;
                self.dirty = true;
            }
        }
        self.fx.retain(|f| f.1 > 0.0 || f.2 > 0.0 || hover == Some(f.0));
        if self.view != self.target {
            let f = 1.0 - (-dt * 18.0).exp();
            let (v, t) = (self.view, self.target);
            let n = View { k: v.k + (t.k - v.k) * f, x: v.x + (t.x - v.x) * f, y: v.y + (t.y - v.y) * f };
            let near = (n.k / t.k - 1.0).abs() < 0.002 && (n.x - t.x).abs() < 0.5 && (n.y - t.y).abs() < 0.5;
            self.view = if near { t } else { n };
            self.dirty = true;
        }
    }

    pub fn render(&mut self) {
        self.dirty = false;
        let began = Instant::now();
        self.animate();
        self.update_sub_text();
        let ta = self.toast_alpha();
        if ta == 0.0 {
            self.toast = None;
        } else if ta < 1.0 {
            self.dirty = true;
        }

        // Чистое видео: наш слой не нужен вообще.
        let direct = matches!(self.engine, Engine::Mf(_)) && self.has_video;
        if direct && self.alpha == 0.0 && ta == 0.0 && !self.subs_shown() && self.stats.is_none() {
            let hid = self.g.show_ui(false);
            if self.cues.is_empty() {
                self.g.free_ui();
            } else if hid {
                // Между репликами буферы держим: пересоздавать их сотни раз за серию дороже.
                self.free_later();
            }
            self.tick();
            return;
        }

        if self.g.wake_ui().is_err() {
            return self.recover();
        }
        self.g.begin();
        let (w, h) = self.size();
        if !direct {
            self.g.fill(R::new(0.0, 0.0, w, h), 0.0, rgba(if self.has_video && !self.anim { 0 } else { BG }, 1.0));
        }
        self.draw_content(w, h);
        self.draw_shade(w, h);
        if let (Some(p), Lines::Ass(d)) = (&self.painter, &self.cues) {
            // Панель управления не должна закрывать нижние реплики.
            let lift = (p.bottom() - (h - 84.0)).max(0.0) * self.alpha;
            self.g.styled(p, d, lift);
        }
        if !self.sub_text.is_empty() {
            // Над полосой управления, если она видна.
            let low = (h * 0.05).max(84.0 * self.alpha);
            self.g.subtitle(&self.sub_text, R::new(w * 0.08, 0.0, w * 0.84, h - low), (h * 0.045).clamp(16.0, 60.0) * set::SUB_SCALE[self.opts[set::SUB_SIZE] as usize], self.opts[set::SUB_BACK] == 1);
        }
        if let Some(v) = self.stats.as_ref().filter(|_| self.settings.is_none()) {
            self.draw_stats(v);
        }
        if self.alpha > 0.0 {
            self.draw_ui(w);
        }
        if let Some((s, _)) = &self.toast {
            let tw = (40.0 + self.g.width(s, Font::Center)).min(w - 16.0);
            let r = R::new(((w - tw) / 2.0).round(), 52.0, tw, 34.0);
            self.g.fill(r, 17.0, rgba(PANEL, 0.92 * ta));
            self.g.text(s, Font::Center, r, rgba(0xffffff, ta));
        }
        if self.g.end().is_err() {
            return self.recover();
        }
        // Слишком сложные надписи: даём окну и видео время между обновлениями.
        let took = began.elapsed();
        if self.painter.is_some() && took.as_millis() > 35 {
            self.sub_rest = Instant::now() + took * 2;
        }
        self.g.show_ui(true);
        self.tick();
    }

    fn draw_content(&self, w: f32, h: f32) {
        let g = &self.g;
        let px = 96.0 / g.dpi;
        if let Some(e) = &self.error {
            g.text("\u{E783}", Font::BigIcon, R::new(0.0, h / 2.0 - 110.0, w, 90.0), rgba(0xffffff, 0.35));
            g.text(e, Font::Center, R::new(24.0, h / 2.0 - 6.0, w - 48.0, 28.0), rgba(0xffffff, 0.8));
            return;
        }
        if self.picking.is_some() {
            // Язык ещё не выбран, поэтому здесь всегда по-английски.
            let y = self.pick_place().0;
            g.text("Choose your language", Font::Title, R::new(0.0, y, w, 36.0), rgba(0xffffff, 0.96));
            g.text("You can change it later in Settings", Font::Center, R::new(0.0, y + 38.0, w, 28.0), rgba(0xffffff, 0.6));
            return;
        }
        if self.path.is_none() {
            let y = self.start_y();
            g.text("Blik", Font::Title, R::new(0.0, y, w, 36.0), rgba(0xffffff, 0.96));
            g.text(tr("drop"), Font::Center, R::new(0.0, y + 44.0, w, 28.0), rgba(0xffffff, 0.6));
            if self.recent_fit() > 0 {
                let rw = (w - 48.0).min(460.0);
                g.text(tr("recent"), Font::Text, R::new((w - rw) / 2.0 + 12.0, y + 164.0, rw, 28.0), rgba(0xffffff, 0.5));
            }
            return;
        }
        self.draw_photo(px);
        if let (Some(f), Engine::Ff(e)) = (&self.frame, &self.engine) {
            let (fw, fh) = (e.info.w as f32, e.info.h as f32);
            let (mut x, mut y, mut vw, mut vh) = self.fitted(fw, fh);
            if self.anim && vw > fw {
                // Маленькие анимации не растягиваем.
                (x, y, vw, vh) = (((g.w as f32 - fw) / 2.0).floor(), ((g.h as f32 - fh) / 2.0).floor(), fw, fh);
            }
            g.image(f, R::new(x * px, y * px, vw * px, vh * px), 1.0, D2D1_INTERPOLATION_MODE_LINEAR);
        }
        if self.kind == Kind::Audio && !self.has_video {
            self.draw_audio(w, h);
        }
    }

    fn draw_photo(&self, px: f32) {
        let Some(p) = &self.photo else { return };
        let (g, v, (iw, ih)) = (&self.g, self.view, p.size);
        // EXIF 1..8, затем поворот пользователя; строки матрицы [a b; c d].
        let mut m: [f32; 4] = match p.orient {
            2 => [-1.0, 0.0, 0.0, 1.0],
            3 => [-1.0, 0.0, 0.0, -1.0],
            4 => [1.0, 0.0, 0.0, -1.0],
            5 => [0.0, 1.0, 1.0, 0.0],
            6 => [0.0, 1.0, -1.0, 0.0],
            7 => [0.0, -1.0, -1.0, 0.0],
            8 => [0.0, -1.0, 1.0, 0.0],
            _ => [1.0, 0.0, 0.0, 1.0],
        };
        for _ in 0..self.turns {
            m = [-m[1], m[0], -m[3], m[2]];
        }
        let k = v.k * px;
        let (sw, sh) = self.shown_size();
        // Угол картинки попадает в целый пиксель, иначе 1:1 мылится.
        let snap = |c: f32, s: f32| (c - s / 2.0).round() + s / 2.0;
        let cx = snap(g.w as f32 / 2.0 + v.x, sw * v.k) * px;
        let cy = snap(g.h as f32 / 2.0 + v.y, sh * v.k) * px;
        unsafe {
            g.dc.SetTransform(&Matrix3x2 { m11: m[0] * k, m12: m[1] * k, m21: m[2] * k, m22: m[3] * k, m31: cx, m32: cy });
            let real = v.k * iw / p.bmp.GetPixelSize().width as f32;
            let mode = if (real - 1.0).abs() < 0.004 {
                // Точка в точку: дорогое сглаживание не нужно.
                D2D1_INTERPOLATION_MODE_LINEAR
            } else if real < 1.0 {
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
            } else if real >= 4.0 && p.full {
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
            } else {
                D2D1_INTERPOLATION_MODE_LINEAR
            };
            g.image(&p.bmp, R::new(-iw / 2.0, -ih / 2.0, iw, ih), 1.0, mode);
            g.dc.SetTransform(&Matrix3x2::identity());
        }
    }

    fn draw_audio(&self, w: f32, h: f32) {
        let g = &self.g;
        if let Some((_, tiny)) = &self.art {
            let s = w.max(h) * 1.2;
            g.image(tiny, R::new((w - s) / 2.0, (h - s) / 2.0, s, s), 0.42, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC);
        }
        // Место между заголовком окна и кнопками; 78 под подписи.
        let (top, bottom) = (48.0, h - 156.0);
        let s = (bottom - top - 78.0).min(w - 80.0).clamp(0.0, 340.0).round();
        let r = R::new(((w - s) / 2.0).round(), (top + (bottom - top - 78.0 - s) / 2.0).round(), s, s);
        if s >= 90.0 {
            match &self.art {
                Some((a, _)) => g.rounded_image(a, r, 14.0),
                None => {
                    g.fill(r, 14.0, rgba(0x1e1e21, 1.0));
                    g.text("\u{E8D6}", Font::BigIcon, r, rgba(0xffffff, 0.3));
                }
            }
        }
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).unwrap_or_default().to_string_lossy();
        let title = if self.tags.title.is_empty() { &*stem } else { &self.tags.title };
        let y = r.y + r.h;
        g.text(title, Font::Title, R::new(32.0, y + 16.0, w - 64.0, 34.0), rgba(0xffffff, 0.96));
        g.text(&self.tags.artist, Font::Center, R::new(32.0, y + 50.0, w - 64.0, 24.0), rgba(0xffffff, 0.65));
    }

    /// Кадр целиком не затемняем: только мягкая тень под текстом у краёв.
    /// Рисуется до субтитров, чтобы не гасить их нижнюю строку.
    fn draw_shade(&self, w: f32, h: f32) {
        let a = self.alpha;
        if a > 0.0 && (self.photo.is_some() || self.has_video) {
            if !self.full {
                self.g.shade(R::new(0.0, 0.0, w, 72.0), 0.55 * a, 0.0);
            }
            if self.is_media() {
                self.g.shade(R::new(0.0, h - 140.0, w, 140.0), 0.0, 0.7 * a);
            }
        }
    }

    fn draw_ui(&self, w: f32) {
        let (g, a) = (&self.g, self.alpha);
        if !self.full
            && let Some(p) = &self.path
        {
            let t = p.file_name().unwrap_or_default().to_string_lossy();
            g.text(&t, Font::Text, R::new(50.0, 4.0, (w - 200.0).max(0.0), 32.0), rgba(0xffffff, 0.8 * a));
        }
        let all = self.layout();
        if let Some(tab) = self.settings {
            return self.draw_settings(tab, all);
        }
        let (menu, mut rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|b| matches!(b.0, Id::Row(_) | Id::Adj(..) | Id::Blank | Id::Drop(_) | Id::ListAdd | Id::ListSave));
        // Полоса времени последняя: в маленьком окне её кадр ложится поверх кнопок.
        rest.sort_by_key(|b| b.0 == Id::Seek);
        for (id, r) in rest {
            self.draw_control(id, r);
        }
        // Подложка меню в списке последняя, а рисуется первой.
        for (id, r) in menu.into_iter().rev() {
            self.draw_control(id, r);
        }
        if let Some(s) = &self.ask {
            self.draw_ask(s);
        }
        if let Some(Drag::Row(_)) = self.drag {
            // Черта там, куда встанет строка.
            let m = self.menu_rect();
            let k = (self.slot() + 1).saturating_sub(self.scroll).min(self.rows_fit());
            g.fill(R::new(m.x + 14.0, m.y + 5.0 + k as f32 * ROW, m.w - 28.0, 2.0), 1.0, rgba(0xffffff, a));
        }
    }

    /// t: прошедшее или оставшееся, что сейчас показываем; d: длина файла.
    fn clock_text(&self, t: f64, d: f64) -> String {
        let known = |ok: bool, t: f64| if ok { files::time(t) } else { "–:––".into() };
        let minus = if self.opts[set::LEFT] == 1 && d > 0.0 { "−" } else { "" };
        format!("{minus}{}  /  {}", known(self.ready, t), known(d > 0.0, d))
    }

    /// Окошко перехода ко времени.
    fn draw_ask(&self, s: &str) {
        let (g, a, (w, h)) = (&self.g, self.alpha, self.size());
        let r = R::new(((w - 300.0) / 2.0).round(), ((h - 150.0) / 2.0).round(), 300.0, 150.0);
        g.fill(r, 12.0, rgba(PANEL, a));
        g.text(tr("goto"), Font::Center, R::new(r.x, r.y + 12.0, r.w, 24.0), rgba(0xffffff, 0.6 * a));
        let d = self.duration();
        // Оранжевое: такого времени в файле нет.
        let ink = if files::typed_time(s) > d { rgba(0xffb340, a) } else { rgba(0xffffff, if s.is_empty() { 0.35 } else { 1.0 } * a) };
        g.text(&files::typed_text(s), Font::Title, R::new(r.x, r.y + 44.0, r.w, 40.0), ink);
        g.text(&trf("of_total", &[&files::time(d)]), Font::Center, R::new(r.x, r.y + 82.0, r.w, 22.0), rgba(0xffffff, 0.5 * a));
        g.text(tr("goto_tip"), Font::Center, R::new(r.x, r.y + 112.0, r.w, 24.0), rgba(0xffffff, 0.6 * a));
    }

    /// Подложка кнопок поверх фото; в заголовке окна не нужна.
    fn backing(&self, r: R, hot: f32) -> D2D1_COLOR_F {
        if r.y > 40.0 {
            // Над видео и музыкой значки лежат на тени, подложка появляется только под мышью.
            self.lit(R::new(r.x + 1.0, r.y, r.w - 2.0, r.h), 9.0, if self.is_media() { 0.0 } else { 0.5 }, hot)
        } else {
            self.g.fill(r, 9.0, rgba(0xffffff, 0.2 * hot * self.alpha));
            rgba(0xffffff, (0.86 + 0.14 * hot) * self.alpha)
        }
    }

    /// Полупрозрачный кружок: значок читается на любом кадре.
    fn disc(&self, r: R, hot: f32) -> D2D1_COLOR_F {
        self.lit(r, r.w / 2.0, 0.5, hot)
    }

    /// Под мышью тёмная подложка становится белой, а значок тёмным: заметно на любом кадре.
    /// Возвращает цвет значка.
    fn lit(&self, r: R, radius: f32, base: f32, hot: f32) -> D2D1_COLOR_F {
        let mix = |a: f32, b: f32| a + (b - a) * hot;
        let (bg, ink) = (hot, mix(1.0, 0.07));
        self.g.fill(r, radius, D2D1_COLOR_F { r: bg, g: bg, b: bg, a: mix(base, 0.94) * self.alpha });
        D2D1_COLOR_F { r: ink, g: ink, b: ink, a: mix(0.9, 1.0) * self.alpha }
    }

    fn draw_control(&self, id: Id, r: R) {
        let (hot, down) = self.fx.iter().find(|f| f.0 == id).map_or((0.0, 0.0), |f| (f.1, f.2));
        // Ползунки и кнопки заголовка не масштабируем.
        let still = matches!(id, Id::Seek | Id::Volume | Id::Min | Id::Max | Id::Close | Id::Row(_) | Id::Set(_) | Id::Tab(_) | Id::Pick(_) | Id::Blank);
        let k = if still { 1.0 } else { 1.0 + 0.06 * hot - 0.16 * down };
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        unsafe {
            self.g.dc.SetTransform(&Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: cx * (1.0 - k), m32: cy * (1.0 - k) });
            self.draw_button(id, r, hot);
            self.g.dc.SetTransform(&Matrix3x2::identity());
        }
    }

    fn draw_button(&self, id: Id, r: R, glow: f32) {
        let (g, a) = (&self.g, self.alpha);
        let white = |o: f32| rgba(0xffffff, o * a);
        let hot = self.hover == Some(id);
        let ink = white(0.86 + 0.14 * glow);
        match id {
            Id::Close | Id::Max | Id::Min => {
                if hot {
                    g.fill(r, 0.0, if id == Id::Close { rgba(0xc42b1c, a) } else { white(0.12) });
                }
                let s = match id {
                    Id::Close => "\u{E8BB}",
                    Id::Min => "\u{E921}",
                    _ if self.maximized => "\u{E923}",
                    _ => "\u{E922}",
                };
                g.text(s, Font::SmallIcon, r, ink);
            }
            Id::Pick(n) => {
                // Белая строка: этот язык включит Enter, сначала это язык Windows.
                let on = self.picking == Some(n as usize);
                g.fill(r, 8.0, white(if on { 0.92 } else { 0.06 + 0.1 * glow }));
                g.text(lang::ALL[n as usize].name, Font::Center, r, if on { rgba(0x141416, a) } else { white(0.9) });
            }
            Id::Open if self.path.is_none() => {
                g.fill(r, 20.0, rgba(0xffffff, if hot { 1.0 } else { 0.92 } * a));
                g.text(tr("open"), Font::Center, r, rgba(0x141416, a));
            }
            Id::Seek => {
                let (d, t) = (self.duration(), self.pos());
                let k = if d > 0.0 { (t / d).clamp(0.0, 1.0) as f32 } else { 0.0 };
                let on = hot || self.drag == Some(Drag::Seek);
                self.track(r, k, on, white(1.0), 0.0);
                let marks = self.chapters();
                if d > 0.0 {
                    // Начала глав: засечки поперёк полосы, на пройденной части тёмные.
                    let hh = if on { 9.0 } else { 7.0 };
                    for (s, _) in marks.iter().filter(|c| c.0 > 0.5 && c.0 < d) {
                        let x = (r.x + r.w * (s / d) as f32).round();
                        g.fill(R::new(x - 2.0, r.y + (r.h - hh) / 2.0 - 1.0, 4.0, hh + 2.0), 1.0, rgba(0, 0.55 * a));
                        g.fill(R::new(x - 1.0, r.y + (r.h - hh) / 2.0, 2.0, hh), 0.5, white(1.0));
                    }
                }
                if let Some((s, e)) = self.ab.filter(|_| d > 0.0) {
                    // Повторяемый фрагмент: скобка под полосой.
                    let c = rgba(0xffb340, a);
                    let at = |t: f64| (r.x + r.w * (t / d) as f32).round();
                    let y = r.y + r.h / 2.0;
                    g.fill(R::new(at(s) - 1.0, y + 3.0, 2.0, 6.0), 0.5, c);
                    if let Some(e) = e {
                        g.fill(R::new(at(e) - 1.0, y + 3.0, 2.0, 6.0), 0.5, c);
                        g.fill(R::new(at(s), y + 7.0, at(e) - at(s), 2.0), 0.0, c);
                    }
                }
                if hot && d > 0.0 && self.drag.is_none() {
                    let at = self.seek_at(self.mouse.0);
                    let mut s = files::time(at);
                    let mut bw = 64.0;
                    if let Some(n) = self.chapter_at(at) {
                        s = format!("{}  ·  {s}", self.chapter_name(n));
                        bw = (28.0 + g.width(&s, Font::Center)).clamp(64.0, 320.0);
                    }
                    let place = |w: f32, h: f32| R::new((self.mouse.0 - w / 2.0).clamp(8.0, (self.size().0 - w - 8.0).max(8.0)).round(), r.y - 4.0 - h, w, h);
                    let pic = self.look.shown.and_then(|k| self.look.pics.iter().find(|p| p.0 == k)?.1.as_ref());
                    // Выше заголовка окна не залезаем.
                    let room = r.y - 86.0;
                    if let Some(p) = pic.filter(|_| room > 50.0) {
                        let (pw, ph) = unsafe { (p.GetSize().width, p.GetSize().height) };
                        let k = (LOOK.0 / pw).min(LOOK.1 / ph).min(room / ph);
                        let (pw, ph) = (pw * k, ph * k);
                        let b = place(bw.max(pw + 8.0), ph + 32.0);
                        g.fill(b, 10.0, rgba(PANEL, 0.95 * a));
                        g.rounded_image(p, R::new(b.x + (b.w - pw) / 2.0, b.y + 4.0, pw, ph), 7.0);
                        g.text(&s, Font::Center, R::new(b.x, b.y + ph + 4.0, b.w, 28.0), white(1.0));
                    } else {
                        let b = place(bw, 26.0);
                        g.fill(b, 8.0, rgba(PANEL, 0.95 * a));
                        g.text(&s, Font::Center, b, white(1.0));
                    }
                }
            }
            Id::Blank => g.fill(r, 12.0, rgba(PANEL, a)),
            Id::Adj(_, d) => {
                g.fill(r, 14.0, white(0.12 + 0.2 * glow));
                g.text(if d > 0 { "\u{E710}" } else { "\u{E738}" }, Font::SmallIcon, r, ink);
            }
            Id::Set(n) => {
                if let Some(l) = self.line(n) {
                    self.draw_line(l, r, glow);
                }
            }
            Id::SetBy(_, d) => {
                g.fill(r, 14.0, white(0.08 + 0.2 * glow));
                g.text(if d > 0 { "\u{E76C}" } else { "\u{E76B}" }, Font::SmallIcon, r, ink);
            }
            Id::Tab(n) => {
                let t = &TABS[n as usize];
                let on = self.settings == Some(n);
                g.fill(r, 8.0, white(if on { 0.12 } else { 0.08 * glow }));
                if on {
                    g.fill(R::new(r.x, r.y + 10.0, 3.0, r.h - 20.0), 1.5, white(0.95));
                }
                g.text(t.icon, Font::Icon, R::new(r.x + 2.0, r.y, 36.0, r.h), white(if on { 1.0 } else { 0.7 }));
                if r.w > 60.0 {
                    g.text(tr(t.name), Font::Text, R::new(r.x + 42.0, r.y, r.w - 46.0, r.h), white(if on { 1.0 } else { 0.8 }));
                }
            }
            Id::Shut => {
                g.fill(r, 8.0, white(0.12 * glow));
                g.text("\u{E8BB}", Font::SmallIcon, r, ink);
            }
            Id::ListAdd | Id::ListSave => {
                g.fill(r, 7.0, white(0.14 * glow));
                g.text(if id == Id::ListAdd { "\u{E710}" } else { "\u{E74E}" }, Font::SmallIcon, r, white(0.75 + 0.25 * glow));
            }
            Id::Drop(n) => {
                // Крестик виден только в строке под мышью.
                if hot || self.hover == Some(Id::Row(n)) {
                    g.fill(r, 14.0, white(0.2 * glow));
                    g.text("\u{E8BB}", Font::SmallIcon, r, ink);
                }
            }
            Id::Recent(n) => {
                let Some((p, note)) = self.recent.get(n as usize) else { return };
                g.fill(r, 8.0, white(0.05 + 0.09 * glow));
                let icon = match files::kind(p) {
                    Some(Kind::Image) => "\u{E91B}",
                    Some(Kind::Audio) => "\u{E8D6}",
                    _ => "\u{E714}",
                };
                g.text(icon, Font::Icon, R::new(r.x + 4.0, r.y, 40.0, r.h), white(0.7));
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                g.text(&name, Font::Text, R::new(r.x + 48.0, r.y + 3.0, r.w - 60.0, 20.0), white(0.94));
                g.text(note, Font::Small, R::new(r.x + 48.0, r.y + 21.0, r.w - 60.0, 18.0), white(0.5));
            }
            Id::Row(n) => {
                let items = self.items();
                let Some(it) = items.get(n as usize) else { return };
                let name: std::borrow::Cow<str>;
                let (text, on) = match *it {
                    Item::Head(s) => return g.text(s, Font::Text, R::new(r.x + 12.0, r.y, r.w - 24.0, r.h), white(0.5)),
                    Item::Audio(k) => {
                        name = self.audios[k].label.to_string().into();
                        (&*name, k == self.audio)
                    }
                    Item::ListHead => {
                        let at = self.list.iter().position(|p| Some(p) == self.path.as_ref()).map_or(1, |n| n + 1);
                        let s = format!("{}  ·  {}", if self.own_list { tr("queue") } else { tr("folder") }, trf("of", &[&at, &self.list.len()]));
                        return g.text(&s, Font::Text, R::new(r.x + 12.0, r.y, r.w - 84.0, r.h), white(0.5));
                    }
                    Item::File(k) => {
                        name = self.list[k].file_name().unwrap_or_default().to_string_lossy();
                        (&*name, Some(&self.list[k]) == self.path.as_ref())
                    }
                    Item::Device(k) => (self.devices[k].1.as_str(), k == self.device_at()),
                    Item::Recent(k) => {
                        name = self.recent[k].0.file_name().unwrap_or_default().to_string_lossy();
                        (&*name, false)
                    }
                    Item::NoSubs => (tr("subs_none"), self.sub.is_none()),
                    Item::Sub(k) => {
                        name = self.subs[k].0.to_string().into();
                        (&*name, self.sub == Some(k))
                    }
                    Item::Step(k) => (
                        match k {
                            set::SPEED => tr("speed"),
                            set::SLEEP => tr("sleep"),
                            set::SIZE => tr("o_sub_size"),
                            set::SOUND_SHIFT => tr("sh_sound"),
                            _ => tr("sh_subs"),
                        },
                        false,
                    ),
                    Item::Do(c) => match c {
                        Cmd::Shot => (tr("shot"), false),
                        Cmd::Loop => (tr("loop"), self.looped),
                        Cmd::Ab => match self.ab {
                            None => (tr("ab_1"), false),
                            Some((_, None)) => (tr("ab_2"), false),
                            Some(_) => (tr("ab_3"), true),
                        },
                        Cmd::Settings => (tr("all_settings"), false),
                        Cmd::Top => (tr("top"), self.top),
                        Cmd::Reveal => (tr("reveal"), false),
                        Cmd::Delete => (tr("delete"), false),
                        Cmd::Sound => (tr("device"), false),
                        Cmd::Goto => (tr("goto"), false),
                        Cmd::Recent => (tr("recents"), false),
                    },
                };
                let key = match *it {
                    Item::Do(c) => match c {
                        Cmd::Shot => Some(Do::Shot),
                        Cmd::Top => Some(Do::Top),
                        Cmd::Loop => Some(Do::Loop),
                        Cmd::Ab => Some(Do::Ab),
                        Cmd::Settings => Some(Do::Settings),
                        Cmd::Recent => Some(Do::Recent),
                        Cmd::Goto => Some(Do::Goto),
                        Cmd::Sound => Some(Do::Device),
                        Cmd::Delete => Some(Do::Delete),
                        Cmd::Reveal => None,
                    },
                    _ => None,
                };
                let key = key.map(|d| self.keys[d as usize]).filter(|k| *k != 0).map(keys::name);
                let file = matches!(*it, Item::File(_));
                let moved = matches!((*it, self.drag), (Item::File(k), Some(Drag::Row(n))) if k == n);
                g.fill(r, 7.0, white(if moved { 0.2 } else { 0.14 * glow }));
                if on {
                    g.text(if file { "\u{E768}" } else { "\u{E73E}" }, Font::SmallIcon, R::new(r.x + 4.0, r.y, 28.0, r.h), white(1.0));
                }
                g.text(text, Font::Text, R::new(r.x + 34.0, r.y, r.w - if file { 70.0 } else { 44.0 }, r.h), white(if on { 1.0 } else { 0.86 }));
                // Черта между быстрыми настройками, действиями и окном настроек.
                let group = |it: &Item| match it {
                    Item::Do(Cmd::Settings | Cmd::Recent) => 2,
                    Item::Do(Cmd::Shot | Cmd::Reveal | Cmd::Delete) => 1,
                    _ => 0,
                };
                if n as usize > self.scroll && group(it) != group(&items[n as usize - 1]) {
                    g.fill(R::new(r.x + 8.0, r.y, r.w - 16.0, 1.0), 0.0, white(0.12));
                }
                if let Item::Step(k) = *it {
                    g.text(&self.adjust_text(k), Font::Center, R::new(r.x + r.w - 102.0, r.y, 68.0, r.h), white(0.86));
                }
                if let Some(key) = key {
                    let kw = (g.width(&key, Font::Center) + 12.0).max(60.0);
                    g.text(&key, Font::Center, R::new(r.x + r.w - 6.0 - kw, r.y, kw, r.h), white(0.45));
                }
            }
            Id::Volume => {
                let k = if self.muted { 0.0 } else { self.volume };
                // Оранжевый: громче 100%.
                let c = if k > 1.0 { rgba(0xffb340, a) } else { white(0.9) };
                self.track(r, k.min(1.0), hot || self.drag == Some(Drag::Volume), c, 6.0);
            }
            Id::Play => {
                let s = if self.playing { "\u{F8AE}" } else { "\u{F5B0}" };
                if self.kind == Kind::Audio && !self.has_video {
                    // На тёмном фоне музыки чёрный кружок не виден.
                    g.fill(r, r.w / 2.0, white(0.3 * (1.0 - glow)));
                }
                let c = self.disc(r, glow);
                g.text(s, Font::MidIcon, r, c);
            }
            Id::Back | Id::Forward => {
                let c = self.disc(r, glow);
                g.text(if id == Id::Back { "\u{EB9E}" } else { "\u{EB9D}" }, Font::Icon, r, c);
            }
            Id::Prev | Id::Next if !self.is_media() => {
                let c = self.disc(r, glow);
                g.text(if id == Id::Prev { "\u{E76B}" } else { "\u{E76C}" }, Font::Icon, r, c);
            }
            Id::Clock => {
                let c = self.backing(r, glow);
                let (t, d) = (self.pos(), self.duration());
                let t = if self.opts[set::LEFT] == 1 && d > 0.0 { (d - t).max(0.0) } else { t };
                g.text(&self.clock_text(t, d), Font::Text, R::new(r.x + 8.0, r.y, r.w, r.h), c);
            }
            Id::Ab => {
                let c = self.backing(r, glow);
                // Конец ещё не отмечен: вместо него многоточие.
                g.text(if matches!(self.ab, Some((_, Some(_)))) { "A–B" } else { "A…" }, Font::Center, r, c);
            }
            Id::Sleep => {
                let c = self.backing(r, glow);
                g.text("\u{E708}", Font::Icon, R::new(r.x, r.y, 36.0, r.h), c);
                if let Some(m) = self.sleep_left() {
                    g.text(&m.to_string(), Font::Text, R::new(r.x + 33.0, r.y, 28.0, r.h), c);
                }
            }
            Id::Speed => {
                let c = self.backing(r, glow);
                g.text(&self.adjust_text(set::SPEED), Font::Center, r, c);
            }
            Id::ZoomLabel => {
                let c = self.backing(r, glow);
                g.text(&format!("{}%", (self.target.k * 100.0).round()), Font::Center, r, c);
            }
            _ => {
                let ink = self.backing(r, glow);
                let c = if matches!(id, Id::Prev | Id::Next) && self.list.len() < 2 {
                    white(0.3)
                } else {
                    ink
                };
                let s = match id {
                    Id::Prev => "\u{E892}",
                    Id::Next => "\u{E893}",
                    Id::Mute if self.muted || self.volume == 0.0 => "\u{E74F}",
                    Id::Mute => "\u{E767}",
                    Id::Loop => "\u{E8EE}",
                    Id::Full if self.full => "\u{E73F}",
                    Id::Full => "\u{E740}",
                    Id::Rotate => "\u{E7AD}",
                    Id::Crop => "\u{E799}",
                    Id::Chapter => "\u{E8A4}",
                    Id::Tracks => "\u{E7F0}",
                    Id::List => "\u{E81E}",
                    Id::More => "\u{E713}",
                    _ => "\u{E8E5}",
                };
                g.text(s, Font::Icon, r, c);
                if id == Id::Crop && self.crop > 0 {
                    // Чёрточка под значком: обрезка включена, длина показывает насколько.
                    let w = if self.crop == 1 { 8.0 } else { 18.0 };
                    g.fill(R::new(r.x + (r.w - w) / 2.0, r.y + r.h - 5.0, w, 2.0), 1.0, c);
                }
            }
        }
    }

    fn track(&self, r: R, k: f32, on: bool, c: D2D1_COLOR_F, pad: f32) {
        let g = &self.g;
        let th = if on { 5.0 } else { 3.0 };
        let (x, w) = (r.x + pad, r.w - pad * 2.0);
        let y = r.y + (r.h - th) / 2.0;
        g.fill(R::new(x, y, w, th), th / 2.0, rgba(0xffffff, 0.28 * self.alpha));
        if k > 0.0 {
            g.fill(R::new(x, y, (w * k).max(th), th), th / 2.0, c);
        }
        if on {
            g.fill(R::new(x + w * k - 6.0, r.y + r.h / 2.0 - 6.0, 12.0, 12.0), 6.0, rgba(0xffffff, self.alpha));
        }
    }
}

/// Ширина кнопки со временем: цифры в шрифте одинаковые, остальное уже.
fn clock_width(s: &str) -> f32 {
    16.0 + s.chars().map(|c| match c {
        '0'..='9' => 7.6,
        '−' | '–' => 9.0,
        '/' => 5.5,
        _ => 3.8,
    }).sum::<f32>()
}
