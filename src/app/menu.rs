//! Меню по правой кнопке и списки внизу.

use super::*;

impl App {
    pub fn menu_key(&mut self) {
        self.right_click((self.g.w / 2) as i32, (self.g.h / 3) as i32);
    }

    pub fn right_click(&mut self, x: i32, y: i32) {
        if self.picking.is_some() || self.settings.is_some() || self.drag.is_some() {
            return;
        }
        (self.ask, self.naming) = (None, None);
        self.mouse = self.dip(x, y);
        (self.menu, self.page, self.menu_at, self.scroll) = (true, Page::Quick, Some(self.mouse), 0);
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.poke();
        self.dirty = true;
    }

    pub(super) fn run(&mut self, c: Cmd) {
        match c {
            Cmd::Settings => return self.open_settings(self.settings.unwrap_or(0)),
            Cmd::Recent => return self.show_page(Page::Recent),
            Cmd::Find => return self.open_find(),
            Cmd::Intro | Cmd::Outro => return self.mark_part(c),
            Cmd::Queue => return self.restore_queue(),
            Cmd::Goto => return self.open_ask(),
            Cmd::Marks => return self.show_page(Page::Marks),
            Cmd::Tools => return self.show_page(Page::Tools),
            Cmd::AddMark => return self.add_mark(),
            Cmd::Cut => return self.save_part(),
            Cmd::Exact => return self.save_exact(),
            Cmd::Sheet => return self.save_sheet(),
            Cmd::SubMark => return self.mark_sub(),
            Cmd::SubSave => return self.save_sub(),
            Cmd::Ab => return self.mark_ab(),
            Cmd::Sound => return self.show_page(Page::Sound),
            Cmd::Loop => {
                self.looped = !self.looped;
                return self.say(if self.looped { tr("loop_on") } else { tr("loop_off") });
            }
            Cmd::Top => {
                self.top = !self.top;
                self.acts.push(Act::Top(self.top));
                return self.say(if self.top { tr("top") } else { tr("top_off") });
            }
            _ => {}
        }
        let Some(p) = self.path.clone() else { return };
        match c {
            Cmd::Shot => self.save_shot(p),
            Cmd::Reveal => self.acts.push(Act::Reveal(p)),
            Cmd::Delete => {
                // После последнего файла показываем предыдущий.
                let i = self.list.iter().position(|x| *x == p);
                let next = i.and_then(|i| self.list.get(i + 1).or_else(|| self.list.get(i.checked_sub(1)?))).cloned();
                // Файл надо отпустить, иначе Windows его не удалит.
                self.stop();
                self.id += 1;
                self.path = None;
                self.photo = None;
                self.error = None;
                self.playing = false;
                self.keep_awake();
                files::drop_recent(&p);
                self.visited.retain(|v| *v != p);
                self.load_recent();
                self.acts.push(Act::Recycle { path: p, next });
                self.dirty = true;
            }
            _ => {}
        }
    }

    pub(super) fn open_ask(&mut self) {
        if self.is_media() && self.duration() > 0.0 {
            self.menu = false;
            self.toast = None;
            self.ask = Some(String::new());
            self.poke();
        }
    }

    /// Клавиши, пока набирают время; остальные в это время не действуют.
    pub(super) fn ask_key(&mut self, k: VIRTUAL_KEY, repeat: bool) {
        let Some(s) = &mut self.ask else { return };
        match k.0 {
            n @ (0x30..=0x39 | 0x60..=0x69) if s.len() < 6 => {
                // Нули впереди ничего не значат.
                let c = (b'0' + (n & 0xf) as u8) as char;
                if !(s.is_empty() && c == '0') {
                    s.push(c);
                }
            }
            n if n == VK_BACK.0 => {
                s.pop();
            }
            n if n == VK_ESCAPE.0 => self.ask = None,
            n if n == VK_RETURN.0 && !repeat => {
                let t = files::typed_time(s);
                // Дальше конца идти некуда: пусть поправят.
                if t <= self.duration() {
                    self.ask = None;
                    self.seek(t, false);
                }
            }
            _ => {}
        }
        self.poke();
    }

    pub(super) fn load_devices(&mut self) {
        let mut v = sound::list();
        let main = sound::default_id().and_then(|id| v.iter().find(|d| d.0 == id)).map(|d| format!("  ·  {}", d.1));
        if let Some((id, name)) = sound::chosen()
            && !v.iter().any(|d| d.0 == id)
        {
            v.push((id, trf("off_dev", &[&name])));
        }
        v.insert(0, (String::new(), format!("{}{}", tr("dev_win"), main.unwrap_or_default())));
        self.devices = v;
    }

    /// Какая строка в списке устройств выбрана.
    pub fn device_at(&self) -> usize {
        let Some((id, _)) = sound::chosen() else { return 0 };
        self.devices.iter().position(|d| d.0 == id).unwrap_or(0)
    }

    pub(super) fn set_device(&mut self, n: usize) {
        let Some(d) = self.devices.get(n).cloned() else { return };
        // «Не подключено» только для глаз, в файл пишем настоящее имя.
        let old = sound::chosen().filter(|c| c.0 == d.0);
        let d = if n == 0 { None } else { old.or(Some(d)) };
        let mut c = Config::load();
        c.device = d.clone();
        c.save();
        sound::choose(d);
        self.device_changed();
        let on = sound::mine_id().is_some();
        self.say(&match sound::chosen() {
            None => trf("dev_is", &[&tr("dev_win")]),
            Some(d) if on => trf("dev_is", &[&d.1]),
            Some(d) => trf("dev_gone", &[&d.1]),
        });
    }

    /// Выбрали другое устройство, либо выбранное подключили или отключили.
    pub fn device_changed(&mut self) {
        // Звуковой поток ffmpeg следит за выбором сам. А Media Foundation «как в Windows»
        // обратно не умеет: до следующего файла ведём её за системным устройством сами.
        let now = sound::mine_id().or_else(|| self.device_now.as_ref().and_then(|_| sound::default_id()));
        if let Engine::Mf(m) = &self.engine
            && !m.is_own()
            && now != self.device_now
            && let Some(id) = &now
        {
            if self.has_video && self.device_turns >= 3 {
                // Каждая смена на ходу стоит Windows около 20 МБ до закрытия файла:
                // открываем его заново на том же месте.
                self.keep_place();
                if let Some(p) = self.path.clone() {
                    self.visit(&p, false);
                }
            } else {
                m.set_device(id);
                self.device_now = now;
                self.device_turns += 1;
            }
        }
        let any = sound::chosen().is_some() || self.device_now.is_some();
        if any != self.device_watch.is_some() {
            self.device_watch = if any { sound::Watch::new(self.hwnd, WM_SOUND) } else { None };
        }
        if self.menu && self.page == Page::Sound {
            self.load_devices();
            self.dirty = true;
        }
    }

    /// Показывает список вместо меню или убирает его.
    pub(super) fn show_page(&mut self, p: Page) {
        if self.menu && self.page == p {
            self.menu = false;
        } else {
            if !self.menu {
                self.menu_at = None;
            }
            (self.menu, self.page, self.scroll) = (true, p, 0);
            if p == Page::List {
                // Нынешний файл сразу на виду.
                let (now, fit) = (self.list.iter().position(|x| Some(x) == self.path.as_ref()).unwrap_or(0) + 1, self.rows_fit());
                self.scroll = now.saturating_sub(fit / 2).min((self.list.len() + 1).saturating_sub(fit));
            }
            if p == Page::Sound {
                self.load_devices();
            }
            if p == Page::Recent {
                self.load_recent();
                if self.items().is_empty() {
                    self.menu = false;
                    self.say(tr("recent_none"));
                }
            }
        }
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.poke();
    }
}
