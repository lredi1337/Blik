//! Закладки, вырезка фрагмента A–B и контактный лист.

use super::*;

/// Окошко с именем закладки: её место и набранное.
pub struct Naming {
    pub at: f64,
    pub text: String,
}

impl App {
    /// Закладка в этом месте; имя можно тут же набрать, а можно и не набирать.
    pub(super) fn add_mark(&mut self) {
        if !self.is_media() || self.anim || self.duration() <= 0.0 {
            return;
        }
        // Рядом уже стоит: переименуем её.
        let t = self.pos();
        let at = self.marks.iter().find(|m| (m.0 - t).abs() < 0.5).map(|m| m.0).unwrap_or_else(|| {
            let at = (t * 100.0).round() / 100.0;
            self.marks.push((at, String::new()));
            self.marks.sort_by(|a, b| a.0.total_cmp(&b.0));
            self.keep_marks();
            at
        });
        self.name_mark(at);
    }

    pub(super) fn name_mark(&mut self, at: f64) {
        let Some(m) = self.marks.iter().find(|m| m.0 == at) else { return };
        self.naming = Some(Naming { at, text: m.1.clone() });
        (self.menu, self.toast, self.skip_char) = (false, None, true);
        self.poke();
        self.dirty = true;
    }

    pub(super) fn name_key(&mut self, k: VIRTUAL_KEY) {
        self.skip_char = false;
        let Some(n) = &mut self.naming else { return };
        match k {
            VK_ESCAPE => self.naming = None,
            VK_BACK => {
                n.text.pop();
            }
            VK_RETURN => {
                let (at, text) = (n.at, n.text.trim().to_string());
                self.naming = None;
                if let Some(m) = self.marks.iter_mut().find(|m| m.0 == at) {
                    m.1 = text;
                    self.keep_marks();
                }
            }
            _ => {}
        }
        self.poke();
        self.dirty = true;
    }

    pub(super) fn drop_mark(&mut self, n: usize) {
        if n < self.marks.len() {
            self.marks.remove(n);
            self.keep_marks();
            self.hover = self.hit(self.mouse.0, self.mouse.1);
            self.dirty = true;
        }
    }

    fn keep_marks(&mut self) {
        if let Some(p) = &self.path
            && !files::set_marks(p, &self.marks)
        {
            self.say(tr("mark_lost"));
        }
    }

    /// Имя закладки, а у безымянной её номер.
    pub fn mark_name(&self, n: usize) -> String {
        match self.marks[n].1.as_str() {
            "" => trf("mark_n", &[&(n + 1)]),
            s => s.into(),
        }
    }

    /// Закладка под мышью на полосе времени.
    pub fn mark_near(&self, x: f32) -> Option<usize> {
        let (r, d) = (self.rect_of(Id::Seek), self.duration());
        let far = |t: f64| (r.x + r.w * (t / d) as f32 - x).abs();
        (0..self.marks.len()).filter(|_| d > 0.0).min_by(|a, b| far(self.marks[*a].0).total_cmp(&far(self.marks[*b].0))).filter(|n| far(self.marks[*n].0) < 5.0)
    }

    /// Вырезает фрагмент A–B в отдельный файл как есть, без потери качества.
    pub(super) fn save_part(&mut self) {
        let Some((a, Some(b))) = self.ab else { return self.say(tr("cut_first")) };
        if !ff::available() {
            return self.say(tr("cut_ff"));
        }
        let Some(p) = self.path.clone().filter(|_| !self.busy_shot) else { return };
        self.busy_shot = true;
        self.say(tr("cut_go"));
        self.spawn(move || Msg::Part { done: ff::cut(&p, a, b) });
    }

    pub(super) fn part_saved(&mut self, done: Option<(PathBuf, f64)>) {
        self.busy_shot = false;
        let Some((p, early)) = done else { return self.say(tr("cut_bad")) };
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.say(&if early >= 0.05 { trf("cut_early", &[&name, &trf("sec", &[&seconds(early)])]) } else { trf("sync_saved", &[&name]) });
    }

    /// То же, но ровно от A до B: края кодируются заново.
    pub(super) fn save_exact(&mut self) {
        let Some((a, Some(b))) = self.ab else { return self.say(tr("cut_first")) };
        if !ff::available() {
            return self.say(tr("cut_ff"));
        }
        let Some(p) = self.path.clone().filter(|_| !self.busy_shot) else { return };
        let known = self.info.clone().or_else(|| if let Engine::Ff(f) = &self.engine { Some(f.info.clone()) } else { None });
        self.busy_shot = true;
        self.say(tr("exact_go"));
        self.spawn(move || Msg::Exact { done: known.or_else(|| ff::probe(&p)).and_then(|i| crate::cut::exact(&p, a, b, &i)) });
    }

    pub(super) fn exact_saved(&mut self, done: Option<(PathBuf, bool)>) {
        self.busy_shot = false;
        let Some((p, smart)) = done else { return self.say(tr("cut_bad")) };
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.say(&trf(if smart { "sync_saved" } else { "exact_whole" }, &[&name]));
    }

    /// Кадры со всего видео на одной картинке.
    pub(super) fn save_sheet(&mut self) {
        if !self.has_video || self.busy_shot {
            return;
        }
        if !ff::available() {
            return self.say(tr("shot_ff"));
        }
        let (Some(p), d) = (self.path.clone(), self.duration()) else { return };
        let info = self.info.as_ref();
        let size = info.map(|i| i.full).filter(|s| s.0 > 0).unwrap_or(match &self.engine {
            Engine::Mf(m) => m.size,
            _ => (16, 9),
        });
        let hdr = info.is_some_and(|i| i.hdr);
        self.busy_shot = true;
        self.say(tr("sheet_go"));
        self.spawn(move || {
            let mb = std::fs::metadata(&p).map_or(0.0, |m| m.len() as f64 / 1048576.0);
            let weight = if mb >= 1024.0 { trf("gb", &[&crate::lang::dec(&format!("{:.2}", mb / 1024.0))]) } else { trf("mb", &[&mb.ceil()]) };
            let note = format!("{}×{}  ·  {}  ·  {weight}", size.0, size.1, files::time(d));
            Msg::Shot { ok: files::sheet_path(&p).is_some_and(|out| crate::sheet::save(&p, &out, d, size, hdr, &note)) }
        });
    }
}
