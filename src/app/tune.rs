//! Окно настроек: поиск по нему, профили, перенос настроек в файл и обратно.

use super::*;

impl App {
    /// Строки, которые сейчас показывает окно настроек.
    pub fn lines(&self) -> Vec<Line> {
        let Some(tab) = self.settings else { return vec![] };
        if self.hunt.trim().is_empty() {
            return TABS[tab as usize].lines.to_vec();
        }
        let q = self.hunt.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let fits = |l: &Line| {
            let s = self.line_words(*l).to_lowercase();
            words.iter().all(|w| s.contains(w))
        };
        TABS.iter().flat_map(|t| t.lines).copied().filter(fits).collect()
    }

    /// Всё, по чему ищется строка.
    fn line_words(&self, l: Line) -> String {
        match l {
            Line::Bind(i) => format!("{} {}", tr(keys::BINDS[i as usize].name), keys::name(self.keys[i as usize])),
            Line::Key(k, what) => format!("{} {k}", tr(what)),
            Line::Lang(0) => tr("dev_win").into(),
            Line::Lang(i) => format!("{} {}", lang::ALL[i as usize - 1].name, lang::ALL[i as usize - 1].tag),
            l => {
                let (name, hint, ..) = self.line_text(l);
                format!("{name} {}", self.with_keys(&hint))
            }
        }
    }

    /// Буква, набранная в окне настроек.
    pub(super) fn hunt_type(&mut self, c: char) {
        if self.hunt.chars().count() < 40 && !(c == ' ' && self.hunt.is_empty()) {
            self.hunt.push(c);
            self.hunted();
        }
    }

    pub(super) fn hunted(&mut self) {
        (self.scroll, self.sure) = (0, None);
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.dirty = true;
    }

    /// Ставит настройки из c и применяет то, что изменилось.
    fn adopt(&mut self, c: &Config) {
        let old = std::mem::replace(&mut self.opts, c.opts);
        self.keys = c.keys;
        (0..old.len()).filter(|i| old[*i] != self.opts[*i]).collect::<Vec<_>>().into_iter().for_each(|i| self.apply_opt(i));
        self.dirty = true;
    }

    /// Переключает профиль: у каждого свои настройки, новый начинается с копии нынешних.
    pub(super) fn set_profile(&mut self, d: i32) {
        let mut c = Config::load();
        c.opts = self.opts;
        c.turn_profile(d);
        c.save();
        self.profile = c.profile;
        self.adopt(&c);
    }

    pub fn export(&mut self, to: &Path) {
        let ok = std::fs::write(to, Config::load().portable()).is_ok();
        self.say(tr(if ok { "set_saved" } else { "list_unsaved" }));
    }

    pub fn import(&mut self, from: &Path) {
        let s = crate::files::small(from).map(|b| subs::decode(&b)).unwrap_or_default();
        let mut c = Config::load();
        if !c.take(&s) {
            return self.say(tr("set_bad"));
        }
        c.save();
        self.profile = c.profile;
        self.adopt(&c);
        self.say(tr("set_loaded"));
    }
}
