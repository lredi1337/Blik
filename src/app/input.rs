//! Мышь и клавиши.

use super::*;

impl App {
    pub(super) fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        let k = 96.0 / self.g.dpi;
        (x as f32 * k, y as f32 * k)
    }
    pub fn size(&self) -> (f32, f32) {
        self.dip(self.g.w as i32, self.g.h as i32)
    }

    /// Пользователь что-то сделал: показать панель.
    pub(super) fn poke(&mut self) {
        self.moved = Instant::now();
        self.dirty = true;
        self.tick();
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<Id> {
        self.layout().into_iter().find(|b| b.1.has(x, y)).map(|b| b.0)
    }

    pub fn nc_hit(&mut self, x: i32, y: i32) -> u32 {
        if self.full {
            return HTCLIENT;
        }
        let (dx, dy) = self.dip(x, y);
        match self.hit(dx, dy) {
            Some(Id::Min) => return HTMINBUTTON,
            Some(Id::Max) => return HTMAXBUTTON,
            Some(Id::Close) => return HTCLOSE,
            Some(_) => return HTCLIENT,
            None => {}
        }
        if dy < 5.0 && !self.maximized {
            HTTOP
        } else if dy < TITLE_H {
            HTCAPTION
        } else {
            HTCLIENT
        }
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) {
        if (x, y) == self.raw && self.inside {
            return; // Windows шлёт ложные движения при смене слоёв
        }
        self.raw = (x, y);
        self.inside = true;
        let (dx, dy) = self.dip(x, y);
        self.mouse = (dx, dy);
        match self.drag {
            Some(Drag::Seek) => {
                let t = self.seek_at(dx);
                self.seek(t, true);
            }
            Some(Drag::Volume) => {
                let v = self.volume_at(dx);
                self.set_volume(v);
            }
            Some(Drag::Pan(px, py)) => {
                let (fx, fy) = (x as f32, y as f32);
                let t = View { x: self.target.x + fx - px, y: self.target.y + fy - py, ..self.target };
                self.target = self.clamp_view(t);
                self.view = self.target;
                self.drag = Some(Drag::Pan(fx, fy));
            }
            Some(Drag::Lens(px, py)) => {
                self.shift_lens(x as f32 - px, y as f32 - py);
                self.drag = Some(Drag::Lens(x as f32, y as f32));
            }
            Some(Drag::Row(_)) => {}
            None => {
                let far = (dx - self.press_at.0).abs() + (dy - self.press_at.1).abs() > 6.0;
                if self.body && far && self.lens.k > 1.0 && self.hold.is_none() {
                    // Это уже не щелчок: паузы не будет.
                    self.body = false;
                    self.drag = Some(Drag::Lens(x as f32, y as f32));
                }
                if let Some(Id::Row(n)) = self.press
                    && (dy - self.press_at.1).abs() > 6.0
                    && self.page == Page::List
                    && let Some(Item::File(k)) = self.items().get(n as usize)
                {
                    self.drag = Some(Drag::Row(*k));
                }
            }
        }
        let was = self.hover;
        self.hover = self.hit(dx, dy);
        if was == Some(Id::Seek) && self.hover != was {
            self.drop_look_later();
        }
        self.update_look();
        self.poke();
    }

    pub fn mouse_leave(&mut self) {
        self.inside = false;
        if self.hover.take() == Some(Id::Seek) {
            self.drop_look_later();
        }
        self.look.shown = None;
        self.mouse = (-1.0, -1.0);
        self.dirty = true;
    }

    pub(super) fn rect_of(&self, id: Id) -> R {
        self.layout().into_iter().find(|b| b.0 == id).map_or(R::default(), |b| b.1)
    }
    pub fn seek_at(&self, x: f32) -> f64 {
        // Щелчок по закладке ведёт точно к ней.
        if let Some(n) = self.mark_near(x) {
            return self.marks[n].0;
        }
        let r = self.rect_of(Id::Seek);
        ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0) as f64 * self.duration()
    }
    pub(super) fn volume_at(&self, x: f32) -> f32 {
        let r = self.rect_of(Id::Volume);
        ((x - r.x - 6.0) / (r.w - 12.0).max(1.0)).clamp(0.0, 1.0)
    }

    pub fn mouse_down(&mut self, x: i32, y: i32, dbl: bool) {
        if self.stay() {
            return;
        }
        let (dx, dy) = self.dip(x, y);
        self.mouse = (dx, dy);
        self.grab = None;
        self.poke();
        if self.ask.take().is_some() | self.naming.take().is_some() {
            // Щелчок только закрывает окошко.
            (self.press, self.body) = (None, false);
            return;
        }
        (self.press, self.press_at) = (self.hit(dx, dy), (dx, dy));
        if self.settings.is_some() && self.press.is_none() {
            // Щелчок мимо окна настроек закрывает его.
            self.settings = None;
            return;
        }
        if self.menu && !matches!(self.press, Some(Id::Row(_) | Id::Adj(..) | Id::Blank | Id::Tracks | Id::List | Id::Drop(_) | Id::Pen(_) | Id::ListAdd | Id::ListSave | Id::ListFind | Id::ListSort | Id::ListMix)) {
            // Щелчок мимо меню только закрывает его.
            self.menu = false;
            self.press = None;
            return;
        }
        // Отклик виден сразу, даже при очень коротком щелчке.
        if let Some(id) = self.press {
            self.fx.retain(|f| f.0 != id);
            self.fx.push((id, 1.0, 1.0));
        }
        match self.press {
            Some(Id::Seek) => {
                self.drag = Some(Drag::Seek);
                let t = self.seek_at(dx);
                self.seek(t, true);
            }
            Some(Id::Volume) => {
                self.drag = Some(Drag::Volume);
                let v = self.volume_at(dx);
                self.set_volume(v);
            }
            Some(_) => {}
            None if self.panel().is_some_and(|p| p.has(dx, dy)) => {}
            None if dbl => {
                if self.photo.is_some() {
                    self.toggle_fit(Some((x as f32, y as f32)));
                } else if self.is_media() {
                    // Первый щелчок уже переключил паузу: возвращаем.
                    self.toggle();
                    self.set_full(!self.full);
                }
            }
            None if self.photo.is_some() => self.drag = Some(Drag::Pan(x as f32, y as f32)),
            None => {
                self.body = true;
                self.arm_hold();
            }
        }
    }

    pub fn mouse_up(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        let body = std::mem::take(&mut self.body);
        if self.hold.is_some_and(|h| h.by_mouse()) {
            self.stop_hold();
        }
        let press = self.press.take();
        match self.drag.take() {
            Some(Drag::Seek) => {
                let t = self.seek_at(dx);
                self.seek(t, false);
            }
            Some(Drag::Row(n)) => self.move_row(n),
            Some(_) => {}
            None => {
                let hit = self.hit(dx, dy);
                if let Some(id) = press.filter(|p| Some(*p) == hit) {
                    self.click(id);
                } else if body && self.is_media() {
                    self.toggle();
                }
            }
        }
        self.dirty = true;
    }

    pub fn capture_lost(&mut self) {
        if self.hold.is_some_and(|h| h.by_mouse()) {
            self.stop_hold();
        }
        self.drag = None;
        self.press = None;
        self.body = false;
        self.dirty = true;
    }

    pub(super) fn click(&mut self, id: Id) {
        match id {
            Id::Mute => {
                self.muted = !self.muted;
                self.apply_volume();
            }
            Id::Skip => self.skip_part(),
            Id::NextNow => self.go_next(),
            Id::NextNo => {
                self.cancel_next();
            }
            Id::Prev => self.go(-1),
            Id::Next => self.go(1),
            Id::Play => self.toggle(),
            Id::Speed => self.set_rate((self.rate + 1) % SPEEDS.len()),
            Id::Loop => self.run(Cmd::Loop),
            Id::Ab => self.mark_ab(),
            Id::Sleep => self.set_sleep((self.sleep + 1) % (set::SLEEP_END + 1)),
            Id::Clock => self.set_opt(set::LEFT, 1 - self.opts[set::LEFT]),
            Id::Full => self.set_full(!self.full),
            Id::Crop => self.set_crop((self.crop + 1) % 3),
            Id::Chapter => self.go_chapter(1),
            Id::Pick(n) => self.pick_lang(n as usize),
            Id::More => self.open_settings(0),
            Id::Tab(n) => self.open_settings(n),
            Id::Shut => self.settings = None,
            Id::Set(n) => self.set_line(n, 0),
            Id::SetBy(n, d) => self.set_line(n, d as i32),
            Id::Queue => self.restore_queue(),
            Id::ListFind => self.open_search(),
            Id::ListSort => self.sort_list(),
            Id::ListMix => self.mix_list(),
            Id::Tracks => {
                self.menu &= self.menu_at.is_none();
                self.show_page(Page::Tracks);
            }
            Id::Recent(n) => self.open_recent(n as usize),
            Id::List => {
                self.menu &= self.menu_at.is_none();
                self.show_page(Page::List);
            }
            Id::ListAdd => self.acts.push(Act::OpenDialog { add: true }),
            Id::ListSave => self.acts.push(Act::SaveList),
            Id::Drop(n) => match self.items().get(n as usize) {
                Some(Item::File(k)) => self.drop_row(*k),
                Some(Item::Mark(k)) => self.drop_mark(*k),
                _ => {}
            },
            Id::Pen(n) => {
                if let Some(Item::Mark(k)) = self.items().get(n as usize) {
                    self.name_mark(self.marks[*k].0);
                }
            }
            Id::Adj(k, d) => self.adjust(k, d as i32),
            Id::Row(n) => {
                // Список зависит от того, какое меню открыто: берём пункт до закрытия.
                match self.items().get(n as usize).copied() {
                    // Быстрые настройки меню не закрывают; щелчок по строке с «−» и «+» возвращает как было.
                    Some(Item::Step(k)) => self.adjust(k, 0),
                    Some(Item::Do(c @ (Cmd::Loop | Cmd::Top | Cmd::Recent | Cmd::Sound | Cmd::Marks | Cmd::Tools))) => self.run(c),
                    // Заголовок списка.
                    Some(Item::Head(_) | Item::ListHead) => {}
                    it => {
                        self.menu = false;
                        if let Some(it) = it {
                            self.pick(it);
                        }
                    }
                }
            }
            Id::Blank => {}
            Id::Back => self.skip(-set::SKIP_S[self.opts[set::SKIP] as usize]),
            Id::Forward => self.skip(set::SKIP_S[self.opts[set::SKIP] as usize]),
            Id::ZoomLabel => self.toggle_fit(None),
            Id::Rotate => self.rotate(),
            Id::Open => self.acts.push(Act::OpenDialog { add: false }),
            // Кнопки окна обрабатывает WM_NCLBUTTONUP, ползунки — перетаскивание.
            Id::Min | Id::Max | Id::Close | Id::Seek | Id::Volume => {}
        }
        self.dirty = true;
    }

    pub fn wheel(&mut self, x: i32, y: i32, d: f32) {
        if self.menu || self.settings.is_some() {
            let max = match self.settings {
                Some(_) => self.lines().len().saturating_sub(self.lines_fit()),
                None => self.items().len().saturating_sub(self.rows_fit()),
            };
            // Клавиш много, а строки там низкие.
            let step = if matches!(self.settings, Some(set::KEYS | set::LANGUAGE)) && self.hunt.is_empty() { 3 } else { 1 };
            self.scroll = (self.scroll as i32 - d.signum() as i32 * step).clamp(0, max as i32) as usize;
            self.dirty = true;
        } else if self.is_media() && self.has_video && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
            self.magnify(1.15f32.powf(d), Some((x as f32, y as f32)));
        } else if self.is_media() && self.opts[set::WHEEL_V] == 1 {
            self.skip(set::ARROW_S[self.opts[set::ARROWS] as usize] * d as f64);
        } else if self.is_media() {
            let v = self.volume + d * 0.05;
            self.set_volume(v);
        } else if self.opts[set::WHEEL] == 1 && unsafe { GetKeyState(VK_CONTROL.0 as i32) } >= 0 {
            // Тачпад крутит по чуть-чуть: листаем, когда набралось целое деление.
            self.flip += d;
            if self.flip.abs() >= 1.0 {
                self.go(-self.flip.signum() as i32);
                self.flip = 0.0;
            }
        } else {
            self.zoom(1.2f32.powf(d), Some((x as f32, y as f32)));
        }
    }

    pub fn key(&mut self, k: VIRTUAL_KEY, ctrl: bool, shift: bool, repeat: bool) {
        if self.stay() {
            return;
        }
        self.skip_char = false;
        if let Some(n) = self.picking {
            return self.pick_key(n, k, repeat);
        }
        if self.ask.is_some() {
            return self.ask_key(k, repeat);
        }
        if self.naming.is_some() {
            return self.name_key(k);
        }
        let code = k.0 | if ctrl { keys::CTRL } else { 0 } | if shift { keys::SHIFT } else { 0 };
        if let Some(i) = self.grab {
            return if repeat { () } else { self.rebind(i, code) };
        }
        if self.menu && matches!(self.page, Page::Find | Page::Files) && self.find_key(k, ctrl) {
            return;
        }
        let what = keys::find(&self.keys, code);
        if self.settings.is_some() {
            if (k == VK_BACK || k == VK_ESCAPE) && !self.hunt.is_empty() {
                if k == VK_BACK {
                    self.hunt.pop();
                } else {
                    self.hunt.clear();
                }
                return self.hunted();
            }
            if !repeat && (k == VK_ESCAPE || what == Some(Do::Settings)) {
                self.settings = None;
                self.dirty = true;
                return;
            }
            // Буквы и цифры идут в поиск.
            if !ctrl && matches!(k.0, 0x30..=0x5A | 0x60..=0x6F | 0xBA..=0xE2) || k == VK_SPACE && !self.hunt.is_empty() {
                return;
            }
            // Случайная клавиша не должна удалить или переключить файл под окном настроек.
            if !matches!(what, Some(Do::Pause | Do::Louder | Do::Quieter | Do::Mute | Do::Full | Do::Stats)) {
                return;
            }
            self.dirty = true;
        }
        if let Some(d) = what {
            return self.hotkey(d, repeat);
        }
        // Постоянные клавиши.
        match k {
            VK_ESCAPE if self.coming.is_some() => {
                self.cancel_next();
            }
            VK_RETURN if self.coming.is_some() => self.go_next(),
            VK_ESCAPE if self.menu => {
                self.menu = false;
                self.dirty = true;
            }
            VK_ESCAPE => self.set_full(false),
            VK_F11 | VK_RETURN if !repeat => self.set_full(!self.full),
            VK_O if ctrl && !repeat => self.hotkey(Do::Open, repeat),
            VK_LEFT if ctrl => self.go(-1),
            VK_RIGHT if ctrl => self.go(1),
            VK_OEM_PLUS | VK_ADD if ctrl && self.is_media() => self.magnify(1.25, None),
            VK_OEM_PLUS | VK_ADD => self.zoom(1.25, None),
            VK_OEM_MINUS | VK_SUBTRACT if ctrl && self.is_media() => self.magnify(1.0 / 1.25, None),
            VK_OEM_MINUS | VK_SUBTRACT => self.zoom(0.8, None),
            VK_NUMPAD0 => self.hotkey(Do::Fit, repeat),
            VK_NUMPAD1 => self.hotkey(Do::Real, repeat),
            _ => {}
        }
    }

    pub(super) fn hotkey(&mut self, what: Do, repeat: bool) {
        let media = self.is_media();
        let photo = self.photo.is_some();
        match what {
            // Эти можно держать нажатыми.
            Do::Prev => self.go(-1),
            Do::Next => self.go(1),
            Do::Back | Do::Fwd => {
                let d = if what == Do::Fwd { 1 } else { -1 };
                if media {
                    self.skip(set::ARROW_S[self.opts[set::ARROWS] as usize] * d as f64);
                } else {
                    self.go(d);
                }
            }
            Do::Louder | Do::Quieter => {
                let d = if what == Do::Louder { 1.0 } else { -1.0 };
                if media {
                    let v = self.volume + 0.05 * d;
                    self.set_volume(v);
                } else {
                    self.zoom(1.2f32.powf(d), None);
                }
            }
            Do::Fit if photo => self.zoom_to(self.fit_view().k, None),
            Do::Fit if self.lens.k > 1.0 => self.magnify(0.0, None),
            Do::Real if photo => self.zoom_to(1.0, None),
            Do::Rotate => self.rotate(),
            Do::Mirror => self.mirror(),
            Do::SubMinus => self.set_shift(1, -1.0),
            Do::SubPlus => self.set_shift(1, 1.0),
            Do::CuePrev if media => self.go_cue(-1),
            Do::CueNext if media => self.go_cue(1),
            Do::Skip if !repeat && self.coming.is_some() => self.go_next(),
            Do::Skip if !repeat && self.skip_now.is_some() => self.skip_part(),
            Do::SoundMinus => self.set_shift(0, -1.0),
            Do::SoundPlus => self.set_shift(0, 1.0),
            Do::FrameBack if media => self.step(-1.0),
            Do::FrameFwd if media => self.step(1.0),
            Do::Fast if media => {
                if !repeat {
                    let k = VIRTUAL_KEY(self.keys[Do::Fast as usize] & 0xFF);
                    self.start_hold(Some(k));
                }
            }
            Do::Slower if media => self.set_rate(self.rate.saturating_sub(1)),
            Do::Faster if media => self.set_rate(self.rate + 1),
            Do::Home if media => self.seek(0.0, false),
            Do::Pause if self.cut_off() => self.retry(),
            Do::Pause if !media => self.go(1),
            // В открытой очереди Delete убирает строку, а не файл с диска.
            Do::Delete if self.menu && self.page == Page::List => {
                if let Some(Id::Row(n) | Id::Drop(n)) = self.hover
                    && let Some(Item::File(k)) = self.items().get(n as usize)
                {
                    self.drop_row(*k);
                }
            }
            _ if repeat => {}
            Do::Pause => self.toggle(),
            Do::Settings => {
                self.open_settings(0);
                self.skip_char = true;
            }
            Do::Screen => self.acts.push(Act::Screen),
            Do::Stats => self.toggle_stats(),
            Do::ChapNext => self.go_chapter(1),
            Do::ChapPrev => self.go_chapter(-1),
            Do::Open => self.acts.push(Act::OpenDialog { add: false }),
            Do::List if self.path.is_some() && self.error.is_none() => self.show_page(Page::List),
            Do::Close => self.acts.push(Act::Close),
            Do::Full => self.set_full(!self.full),
            Do::Device => self.show_page(Page::Sound),
            Do::Goto => self.open_ask(),
            Do::Mark => self.add_mark(),
            Do::Find if self.menu && self.page == Page::Find => self.menu = false,
            Do::Find if self.menu && self.page == Page::List => {
                self.open_search();
                self.skip_char = true;
            }
            Do::Find if media && self.has_video => {
                self.open_find();
                self.skip_char = true;
            }
            Do::CueCopy if media && self.has_video => self.copy_cue(),
            Do::Recent => self.show_page(Page::Recent),
            Do::Last => self.open_last(),
            Do::Mute if media => self.click(Id::Mute),
            Do::Loop if media => self.click(Id::Loop),
            Do::Ab if media => self.mark_ab(),
            Do::Sleep if self.can_adjust(set::SLEEP) => self.set_sleep((self.sleep + 1) % (set::SLEEP_END + 1)),
            Do::Crop if self.kind == Kind::Video && self.has_video => self.click(Id::Crop),
            Do::Subs if !self.subs.is_empty() => {
                let n = self.sub.map_or(0, |n| n + 1);
                self.pick(if n < self.subs.len() { Item::Sub(n) } else { Item::NoSubs });
            }
            Do::Audio if self.audios.len() > 1 => self.pick(Item::Audio((self.audio + 1) % self.audios.len())),
            Do::Shot if self.has_video => self.pick(Item::Do(Cmd::Shot)),
            Do::Top => self.pick(Item::Do(Cmd::Top)),
            Do::Delete if self.drag.is_none() => self.pick(Item::Do(Cmd::Delete)),
            _ => {}
        }
    }

    /// Нажали клавишу, пока строка в настройках её ждёт.
    pub(super) fn rebind(&mut self, i: usize, code: u16) {
        self.dirty = true;
        self.note.clear();
        let new = match VIRTUAL_KEY(code & 0xFF) {
            VK_ESCAPE => return self.grab = None,
            VK_BACK => 0,
            // Ctrl и Shift сами по себе: ждём саму клавишу.
            _ if !keys::allowed(code) => return,
            _ => code,
        };
        self.grab = None;
        self.skip_char = true;
        if let Some(n) = keys::assign(&mut self.keys, i, new) {
            self.note = trf("unbound", &[&keys::name(new), &tr(keys::BINDS[n].name)]);
        }
        self.save_keys();
    }

    pub(super) fn save_keys(&self) {
        let mut c = Config::load();
        c.keys = self.keys;
        c.save();
    }

    /// Подсказка с нынешними клавишами вместо {имён}.
    pub fn with_keys(&self, s: &str) -> String {
        keys::fill(&self.keys, s)
    }

    pub fn media_key(&mut self, code: u32) -> bool {
        // Коды APPCOMMAND_MEDIA_* из winuser.h.
        if !matches!(code, 11..=14 | 46 | 47) {
            return false;
        }
        if !self.first_way(false) {
            return true;
        }
        match code {
            14 => self.toggle(),
            46 if !self.playing => self.toggle(),
            47 | 13 if self.playing => self.toggle(),
            11 => self.go(1),
            12 => self.go(-1),
            _ => return false,
        }
        true
    }
}
