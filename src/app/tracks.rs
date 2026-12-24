//! Озвучка, субтитры, их сдвиг и главы.

use super::*;

impl App {
    // ---------- озвучка и субтитры ----------

    /// info: сведения о файле, если их уже прочитали; второй раз ffprobe не запускаем.
    pub(super) fn look_for_tracks(&mut self, info: Option<ff::Info>, mute: bool) {
        if self.tracks_asked || self.kind != Kind::Video {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        self.tracks_asked = true;
        let id = self.id;
        self.spawn(move || Msg::Tracks { id, mute, info: info.or_else(|| ff::probe(&p)).unwrap_or_default(), files: subs::near(&p), sounds: subs::beside(&p, |p| files::kind(p) == Some(Kind::Audio)) });
    }

    /// Файл нынешней дорожки, если она внешняя.
    pub(super) fn sound_file(&self) -> Option<PathBuf> {
        self.audios.get(self.audio)?.file.clone()
    }

    /// Запускает внешнюю дорожку с места, где сейчас видео, или убирает её.
    pub(super) fn cue_sound(&mut self) {
        let (g, rate, d) = (self.gain(), SPEEDS[self.rate], self.shift[0]);
        let file = self.sound_file();
        let Engine::Mf(m) = &self.engine else { return self.ext = None };
        let t = m.pos();
        self.ext = match (self.ext.take(), file) {
            (_, None) => None,
            (Some(mut e), Some(f)) if e.path() == f => {
                e.tune(rate, d);
                e.seek(t);
                Some(e)
            }
            (_, Some(f)) => {
                unsafe { SetTimer(Some(self.hwnd), T_SOUND, 500, None) };
                Some(Ff::sound(self.hwnd, WM_FF, self.id | EXT, &f, g, rate, d, self.lead.clone(), t))
            }
        };
        self.push_volume();
        self.sync_sound();
    }

    /// Сообщает внешней дорожке, где видео и идёт ли оно.
    pub(super) fn sync_sound(&mut self) {
        if self.ext.is_some() && let Engine::Mf(m) = &self.engine {
            let run = self.playing && self.rolling && !self.ended && self.seek_to.is_none() && !m.seeking();
            self.lead.lock().unwrap().follow(m.pos(), run, SPEEDS[self.rate]);
        }
    }

    pub(super) fn got_tracks(&mut self, info: ff::Info, files: Vec<(PathBuf, Label)>, sounds: Vec<(PathBuf, Label)>) {
        if let Engine::Mf(m) = &self.engine {
            self.audio = m.audio_now().unwrap_or(0);
            self.inner = self.audio;
        }
        self.audios = info.audios.clone();
        if ff::available() {
            self.audios.extend(sounds.into_iter().map(|(p, label)| ff::Track { file: Some(p), label, ..ff::Track::default() }));
        }
        let own = self.own_track().filter(|_| self.own.play);
        // В самом видео звука нет, а рядом он лежит.
        let only = (!info.audio && !self.audios.is_empty()).then_some(0);
        self.subs = files.into_iter().map(|(p, l)| (l, SubSrc::File(p))).collect();
        self.subs.extend(info.subs.iter().enumerate().map(|(n, t)| (t.label.clone(), SubSrc::Inner(n))));
        // Текст лучше картинок: его можно искать, копировать и менять ему вид.
        let rough = |s: &SubSrc| match s {
            SubSrc::File(p) => subs::is_pics(p),
            SubSrc::Inner(n) => info.subs[*n].is_picture(),
        };
        self.subs.sort_by_key(|s| rough(&s.1));
        self.info = Some(info);
        self.quiet = true;
        let want = self.want_audio.as_ref().and_then(|w| alike(self.audios.iter().map(|a| &a.label), w)).or_else(|| self.audio_by_lang()).or(only);
        let want = own.or(want);
        // Windows иногда включает не ту дорожку, что помечена в файле основной.
        let main = || self.audios.iter().position(|a| a.main).filter(|n| self.easy(*n));
        if let Some(n) = want.or_else(main)
            && (n != self.audio || self.audios[n].file.is_some())
        {
            self.set_audio(n);
        }
        for p in self.own_files().subs.clone() {
            self.own_sub(p);
        }
        let show = self.own.show.clone().map(|p| self.own_sub(p));
        // Файл рядом с видео включается сам, вшитые только по выбору.
        let n = match &self.want_sub {
            _ if show.is_some() => show,
            Some(None) => None,
            Some(Some(w)) => alike(self.subs.iter().map(|s| &s.0), w).or_else(|| self.auto_sub()),
            None => self.auto_sub(),
        };
        if n.is_some() {
            self.set_sub(n);
        }
        let second = self.want_sub2.as_ref().and_then(|w| alike(self.subs.iter().map(|s| &s.0), w));
        if second.is_some() && second != self.sub {
            self.set_sub2(second);
        }
        self.find_skips();
        self.dirty = true;
    }

    /// Знает ли Windows кодек дорожки наверняка; остальные надёжнее отдать ffmpeg.
    pub(super) fn easy(&self, n: usize) -> bool {
        let codec = |n: usize| self.audios.get(n).map_or("", |a| a.codec.as_str());
        codec(n) == codec(self.inner) || matches!(codec(n), "aac" | "mp3" | "flac" | "opus" | "alac")
    }

    pub(super) fn set_audio(&mut self, n: usize) {
        let Some(t) = self.audios.get(n) else { return };
        let (label, easy, file) = (t.label.clone(), self.easy(n), t.file.clone());
        let inside = self.audios.iter().filter(|a| a.file.is_none()).count();
        let at = self.pos();
        self.audio = n;
        let done = match &mut self.engine {
            Engine::Mf(_) if file.is_some() => true,
            Engine::Mf(m) => {
                let ok = n == self.inner || (easy && m.select_audio(n, inside));
                if ok {
                    self.inner = n;
                }
                ok
            }
            Engine::Ff(f) => {
                f.set_track(n, file);
                true
            }
            Engine::None => true,
        };
        if done && (self.ext.is_some() || self.audios[n].file.is_some()) {
            self.cue_sound();
        }
        if !done && let Some(i) = self.info.clone() {
            self.start_ff(i, at);
        }
        if !self.quiet {
            self.say(&trf("audio_is", &[&label]));
        }
    }

    pub(super) fn set_sub(&mut self, n: Option<usize>) {
        self.sub_job.cancel();
        self.sub_job = ff::Job::default();
        self.sub_load += 1;
        self.cues = Lines::default();
        self.painter = None;
        self.pic = None;
        self.sub = n;
        if n.is_some() && n == self.sub2 {
            self.set_sub2(None);
        }
        let Some(n) = n else { return self.say(tr("subs_off")) };
        self.read_sub(n, self.sub_load, self.sub_job.clone(), false);
        if !self.quiet {
            self.say(tr("subs_load"));
        }
    }

    /// Читает субтитры n; готовое придёт сообщением с номером load.
    pub(super) fn read_sub(&mut self, n: usize, load: u32, job: ff::Job, second: bool) {
        let Some((_, src)) = self.subs.get(n) else { return };
        let (p, inner) = match src {
            SubSrc::File(p) => (p.clone(), None),
            SubSrc::Inner(k) => (self.path.clone().unwrap_or_default(), Some(*k)),
        };
        let (tx, hwnd) = (self.tx.clone(), self.hwnd.0 as isize);
        let codec = inner.and_then(|k| self.info.as_ref()?.subs.get(k)).map_or("", |t| t.codec.as_str());
        if ff::is_picture(codec) || subs::is_pics(&p) {
            let copy = !matches!(codec, "dvb_subtitle" | "xsub");
            self.spawn(move || {
                let first = |p| unsafe {
                    let _ = tx.send(Msg::Subs { load, cues: Lines::Pics(p), done: false });
                    let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
                };
                let p = ff::pictures(&p, inner.unwrap_or(0), copy, &job, first);
                Msg::Subs { load, cues: p.map(Lines::Pics).unwrap_or_default(), done: true }
            });
            return;
        }
        let ass = match inner {
            Some(_) => matches!(codec, "ass" | "ssa"),
            None => p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ass") || e.eq_ignore_ascii_case("ssa")),
        };
        let fonts = self.info.as_ref().map_or(vec![], |i| i.fonts.clone());
        if ass && !second && !fonts.is_empty() && !std::mem::replace(&mut self.fonts_asked, true) {
            let (id, p, job) = (self.id, self.path.clone().unwrap_or_default(), self.font_job.clone());
            self.spawn(move || {
                sweep_fonts();
                Msg::Fonts { id, files: ff::fonts(&p, &fonts, &font_dir(id), &job) }
            });
        }
        self.spawn(move || {
            let more = |s: &str| unsafe {
                let _ = tx.send(Msg::Subs { load, cues: Lines::parse(s.into()), done: false });
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            };
            let text = match inner {
                Some(k) => ff::subtitles(&p, k, ass, &job, more),
                None if std::fs::metadata(&p).is_ok_and(|m| m.len() > ff::SUB_ROOM) => None,
                None => std::fs::read(&p).ok().map(|b| subs::decode(&b)),
            };
            Msg::Subs { load, cues: text.map(Lines::parse).unwrap_or_default(), done: true }
        });
    }

    /// Включает вторую дорожку или убирает её.
    pub(super) fn set_sub2(&mut self, n: Option<usize>) {
        self.sub2_job.cancel();
        self.sub2_job = ff::Job::default();
        self.sub2_load += 1;
        (self.cues2, self.sub2, self.dirty) = (Lines::default(), n, true);
        self.sub2_text.clear();
        if let Some(n) = n {
            self.read_sub(n, self.sub2_load | SECOND, self.sub2_job.clone(), true);
        }
    }

    // ---------- реплики ----------

    /// Переходит к соседней реплике.
    pub(super) fn go_cue(&mut self, d: i32) {
        let t = self.sub_time();
        // Только что начавшаяся реплика не в счёт: иначе назад не уйти.
        if let Some(to) = self.cues.near(if d > 0 { t + 0.05 } else { t - 1.0 }, d) {
            self.seek((to * self.stretch.unwrap_or(1.0) + self.shift[1]).max(0.0), false);
        }
    }

    pub(super) fn copy_cue(&mut self) {
        let s = self.cues.at(self.sub_time());
        let ok = !s.is_empty() && files::to_clipboard(self.hwnd, &s);
        self.say(tr(if ok { "copied" } else { "cue_none" }));
    }

    pub(super) fn open_find(&mut self) {
        if self.cues.is_empty() || matches!(self.cues, Lines::Pics(_)) {
            return self.say(tr("cue_none"));
        }
        self.said = self.cues.all();
        self.find.clear();
        self.show_page(Page::Find);
        self.search();
    }

    /// Обновляет найденное; без запроса показывает все реплики, начиная с нынешней.
    pub(super) fn search(&mut self) {
        if self.page == Page::Files {
            return self.search_list();
        }
        let q = self.find.to_lowercase();
        self.hits = (0..self.said.len() as u32).filter(|i| q.is_empty() || self.said[*i as usize].1.to_lowercase().contains(&q)).collect();
        let t = self.sub_time();
        let now = self.hits.iter().take_while(|i| self.said[**i as usize].0 <= t).count();
        let fit = self.rows_fit();
        self.scroll = now.saturating_sub(fit / 2).min((self.hits.len() + 1).saturating_sub(fit));
        self.dirty = true;
    }

    /// Набранная буква: сейчас нужна только поиску.
    pub fn typed(&mut self, c: u32) {
        if std::mem::take(&mut self.skip_char) {
            return;
        }
        let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) else { return };
        if self.settings.is_some() && self.grab.is_none() {
            return self.hunt_type(c);
        }
        if let Some(n) = &mut self.naming {
            if n.text.chars().count() < 60 {
                n.text.push(c);
            }
            self.poke();
            self.dirty = true;
            return;
        }
        if self.menu && matches!(self.page, Page::Find | Page::Files) && self.find.chars().count() < 60 {
            self.find.push(c);
            self.search();
        }
    }

    /// Клавиши, пока открыт поиск; true, если клавиша уже отработала.
    pub(super) fn find_key(&mut self, k: VIRTUAL_KEY, ctrl: bool) -> bool {
        let max = (self.hits.len() + 1).saturating_sub(self.rows_fit()) as i32;
        let mut turn = |d: i32| self.scroll = (self.scroll as i32 + d).clamp(0, max) as usize;
        match k {
            VK_ESCAPE => self.menu = false,
            VK_BACK => {
                self.find.pop();
                self.search();
            }
            VK_UP => turn(-1),
            VK_DOWN => turn(1),
            VK_PRIOR => turn(-10),
            VK_NEXT => turn(10),
            VK_RETURN if self.page == Page::Files => {
                if let Some(k) = self.hits.first() {
                    self.pick(Item::File(*k as usize));
                }
            }
            VK_RETURN => {
                // Следующая найденная после нынешнего места, а после последней снова первая.
                let t = self.sub_time() + 0.05;
                let k = self.hits.iter().position(|i| self.said[*i as usize].0 > t).unwrap_or(0);
                if k < self.hits.len() {
                    self.pick(Item::Cue(k));
                }
            }
            _ => return !ctrl,
        }
        self.poke();
        true
    }

    pub(super) fn pick(&mut self, it: Item) {
        self.quiet = false;
        if let Item::Do(c) = it {
            return self.run(c);
        }
        match it {
            Item::Head(_) | Item::Do(_) | Item::Step(_) => {}
            Item::ListHead => {}
            Item::Device(n) => self.set_device(n),
            Item::Mark(n) => self.seek(self.marks[n].0, false),
            Item::File(n) => {
                if let Some(p) = self.list.get(n).cloned().filter(|p| Some(p) != self.path.as_ref()) {
                    // Над видео список мешает, а под музыкой удобен.
                    self.menu = files::kind(&p) == Some(Kind::Audio);
                    self.visit(&p, false);
                }
            }
            Item::Recent(n) => self.open_recent(n),
            Item::Audio(n) => {
                self.own.play = false;
                self.want_audio = self.audios.get(n).map(|a| a.label.clone());
                let l = self.want_audio.clone();
                self.note_series(|s| s.audio = l);
                if n != self.audio {
                    self.set_audio(n);
                }
            }
            Item::NoSubs => {
                self.own.show = None;
                self.want_sub = Some(None);
                self.note_series(|s| s.sub = Some(None));
                self.set_sub(None);
            }
            Item::Sub2(n) => {
                self.want_sub2 = n.and_then(|n| self.subs.get(n)).map(|s| s.0.clone());
                let l = self.want_sub2.clone();
                self.note_series(|s| s.sub2 = l);
                self.set_sub2(n);
            }
            Item::FindHead => {}
            Item::Cue(k) => {
                if let Some((t, _)) = self.hits.get(k).and_then(|i| self.said.get(*i as usize)) {
                    self.seek((*t * self.stretch.unwrap_or(1.0) + self.shift[1]).max(0.0), false);
                }
            }
            Item::Sub(n) => {
                self.own.show = None;
                self.want_sub = self.subs.get(n).map(|s| Some(s.0.clone()));
                let l = self.want_sub.clone();
                self.note_series(|s| s.sub = l);
                self.set_sub(Some(n));
            }
        }
    }

    // ---------- сдвиг звука и субтитров ----------

    /// d: -1 раньше, 1 позже, 0 убрать сдвиг.
    pub(super) fn set_shift(&mut self, k: usize, d: f64) {
        if !self.has_video || self.anim || (k == 1 && self.sub.is_none()) {
            return;
        }
        let (step, max) = [(0.05, 5.0), (0.1, 60.0)][k];
        let v = match (d, self.stretch) {
            (0.0, _) => 0.0,
            // Точную поправку до круглых долей не портим.
            (_, Some(_)) if k == 1 => (self.shift[1] + d * step).clamp(-max, max),
            _ => (((self.shift[k] / step).round() + d) * step).clamp(-max, max),
        };
        if k == 1 && d == 0.0 {
            (self.stretch, self.sub_mark) = (None, None);
            self.note_series(|s| s.stretch = None);
        }
        self.shift[k] = v;
        self.note_series(|s| s.shift[k] = v);
        if k == 0 {
            // Звук перезапускается, поэтому ждём, пока закончат нажимать.
            unsafe { SetTimer(Some(self.hwnd), T_SHIFT, 250, None) };
        }
        let what = [tr("sound"), tr("subs")][k];
        let s = match v {
            v if v.abs() < 0.001 => trf("sh_none", &[&what]),
            v => trf(if v > 0.0 { "sh_later" } else { "sh_sooner" }, &[&what, &trf("sec", &[&seconds(v.abs())])]),
        };
        self.say(&s);
    }

    /// Какое сейчас время по часам субтитров.
    pub(super) fn sub_time(&self) -> f64 {
        (self.pos() - self.shift[1]) / self.stretch.unwrap_or(1.0)
    }

    /// Субтитры здесь идут вовремя. По двум таким местам убираем отставание, которое растёт к концу.
    pub(super) fn mark_sub(&mut self) {
        let here = (self.sub_time(), self.pos());
        let Some(first) = self.sub_mark.take() else {
            self.sub_mark = Some(here);
            return self.say(tr("sync_next"));
        };
        if (here.1 - first.1).abs() < 60.0 {
            self.sub_mark = Some(first);
            return self.say(tr("sync_near"));
        }
        let Some((k, b)) = subs::line_up(first, here) else { return self.say(tr("sync_bad")) };
        (self.stretch, self.shift[1]) = (Some(k), b);
        self.note_series(|s| (s.stretch, s.shift[1]) = (Some(k), b));
        let part = (k - 1.0) * 100.0;
        self.say(&trf("sync_ok", &[&lang::dec(&format!("{}{:.2}", if part < 0.0 { "−" } else { "+" }, part.abs()))]));
    }

    /// Есть что сохранять: субтитры текстовые, и время у них поправлено.
    pub(super) fn sub_fixed(&self) -> bool {
        self.sub.is_some_and(|n| self.wordy(n)) && (self.stretch.is_some() || self.shift[1].abs() > 0.001)
    }

    pub(super) fn save_sub(&mut self) {
        let (Some(video), Some((_, src))) = (self.path.clone(), self.sub.and_then(|n| self.subs.get(n))) else { return };
        let (id, k, b) = (self.id, self.stretch.unwrap_or(1.0), self.shift[1]);
        let inner = if let SubSrc::Inner(n) = src { Some(*n) } else { None };
        let old = if let SubSrc::File(p) = src { Some(p.clone()) } else { None };
        let job = self.sub_job.clone();
        self.spawn(move || {
            let text = match (&old, inner) {
                (Some(p), _) if std::fs::metadata(p).is_ok_and(|m| m.len() <= ff::SUB_ROOM) => std::fs::read(p).ok().map(|b| subs::decode(&b)),
                (None, Some(n)) => {
                    let codec = ff::probe(&video).and_then(|i| Some(i.subs.get(n)?.codec.clone())).unwrap_or_default();
                    ff::subtitles(&video, n, matches!(&*codec, "ass" | "ssa"), &job, |_| {})
                }
                _ => None,
            };
            let to = text.and_then(|s| {
                let own = old.as_ref().and_then(|p| p.extension()).map(|e| e.to_string_lossy().to_lowercase());
                let ext = own.unwrap_or_else(|| if crate::ass::is_ass(&s) { "ass".into() } else { "srt".into() });
                subs::save_near(&video, old.as_deref(), &ext, &subs::retimed(&s, |t| t * k + b))
            });
            Msg::SubSaved { id, to }
        });
    }

    /// Исправленный файл готов: показываем его, а поправку убираем, она уже внутри.
    pub(super) fn sub_saved(&mut self, id: u32, to: Option<PathBuf>) {
        let Some(p) = to else { return self.say(tr("sync_lost")) };
        if id == self.id
            && let Some(v) = &self.path
            && let Some(new) = subs::near(v).into_iter().find(|s| s.0 == p)
        {
            self.subs.push((new.1, SubSrc::File(new.0)));
            (self.shift[1], self.stretch, self.sub_mark) = (0.0, None, None);
            self.note_series(|s| (s.stretch, s.shift[1]) = (None, 0.0));
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.set_sub(Some(self.subs.len() - 1));
            self.quiet = quiet;
        }
        self.say(&trf("sync_saved", &[&p.file_name().unwrap_or_default().to_string_lossy()]));
    }

    pub(super) fn apply_shift(&mut self) {
        let d = self.shift[0];
        match &mut self.engine {
            Engine::Mf(_) if self.ext.is_some() => self.cue_sound(),
            Engine::Mf(m) => m.set_delay(d),
            Engine::Ff(f) => f.set_delay(d),
            Engine::None => {}
        }
    }

    // ---------- главы ----------

    pub fn chapters(&self) -> &[(f64, String)] {
        self.info.as_ref().filter(|_| self.is_media()).map_or(&[], |i| &i.chapters)
    }

    /// Глава, в которую попадает момент t.
    pub fn chapter_at(&self, t: f64) -> Option<usize> {
        self.chapters().iter().rposition(|c| c.0 <= t)
    }

    pub fn chapter_name(&self, n: usize) -> String {
        match self.chapters()[n].1.as_str() {
            "" => trf("chapter", &[&(n + 1)]),
            s => s.into(),
        }
    }

    pub(super) fn go_chapter(&mut self, d: i32) {
        let all = self.chapters();
        if all.is_empty() {
            if self.is_media() {
                self.say(tr("no_chap"));
            }
            return;
        }
        // После перемотки позиция бывает на долю кадра раньше начала главы.
        let t = self.pos() + 0.1;
        let n = if d > 0 {
            all.iter().position(|c| c.0 > t)
        } else {
            // В начале главы идём к предыдущей, дальше сначала возвращаемся к началу этой.
            Some(all.iter().rposition(|c| c.0 <= t - 3.0).unwrap_or(0))
        };
        let Some(n) = n else { return self.say(tr("last_chap")) };
        let (at, s) = (all[n].0, format!("{}  ·  {}", trf("of", &[&(n + 1), &all.len()]), self.chapter_name(n)));
        self.seek(at, false);
        self.say(&s);
    }
}
