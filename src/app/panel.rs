//! Окно настроек.

use super::*;

impl App {
    pub fn open_settings(&mut self, tab: u8) {
        self.hunt.clear();
        (self.menu, self.ask, self.naming) = (false, None, None);
        (self.settings, self.scroll, self.sure) = (Some(tab), 0, None);
        self.grab = None;
        self.note.clear();
        self.toast = None;
        if TABS[tab as usize].lines.contains(&Line::Device) {
            self.load_devices();
        }
        if tab == set::LANGUAGE {
            // Нынешний язык сразу на виду.
            let fit = self.lines_fit();
            self.scroll = (self.lang + 1).saturating_sub(fit);
        }
        self.poke();
    }

    /// Меняет настройку, сразу применяет и записывает в файл.
    pub(super) fn set_opt(&mut self, i: usize, v: u8) {
        self.opts[i] = v;
        let mut c = Config::load();
        c.opts = self.opts;
        c.save();
        self.apply_opt(i);
        self.dirty = true;
    }

    pub(super) fn apply_opt(&mut self, i: usize) {
        match i {
            set::CROP => self.set_crop(self.opts[i]),
            set::ASPECT => {
                self.layout_video();
                self.dirty = true;
            }
            set::BRIGHT..=set::SHARP | set::SCALE => self.relook(),
            set::FIELDS => {
                self.relook();
                self.refit_ff();
            }
            set::HDR => {
                self.leave_hdr();
                self.relook();
                self.check_hdr();
            }
            set::QUALITY => {
                self.step = 0;
                if let Engine::Mf(m) = &self.engine {
                    m.set_eco(self.opts[i] == set::ECO);
                }
                self.refit_ff();
            }
            // Не через set_volume: она включает звук, выключенный клавишей M.
            set::BOOST if self.opts[i] == 0 && self.volume > 1.0 => {
                self.volume = 1.0;
                self.apply_volume();
            }
            set::LANG => {
                self.want_audio = None;
                if let Some(n) = self.audio_by_lang()
                    && n != self.audio
                {
                    self.set_audio(n);
                }
            }
            set::SUBS => {
                self.want_sub = None;
                let n = self.auto_sub();
                if n != self.sub {
                    self.set_sub(n);
                }
            }
            set::PART | set::DARK => self.find_skips(),
            set::EVEN..=set::WAYS => {
                self.refx();
                // Каналы здесь сводит ffmpeg: запускаем его заново.
                if i == set::VOICE {
                    match (&mut self.engine, &mut self.ext) {
                        (_, Some(_)) => self.cue_sound(),
                        (Engine::Ff(f), _) if f.info.audio => f.seek(f.pos()),
                        _ => {}
                    }
                }
            }
            set::EQ | set::ALONE | set::MY.. => self.refx(),
            set::PRELOAD if self.photo.is_some() => self.preload(),
            set::PREVIEW if self.opts[i] == 0 => self.drop_look(),
            set::PANEL => {
                self.shell = None;
                self.arm_shell();
            }
            set::RECENT => {
                if self.opts[i] == 0 {
                    self.visited.clear();
                    files::forget_recent();
                    shell::update_jumps();
                }
                self.load_recent();
            }
            _ => {}
        }
    }

    pub(super) fn do_job(&mut self, j: Job) {
        // Необратимое просит второй щелчок.
        if !matches!(j, Job::Assoc | Job::Turn | Job::Mirror | Job::Picture | Job::Flat | Job::Export | Job::Import | Job::Report | Job::Update) && self.sure != Some(j) {
            self.sure = Some(j);
            return;
        }
        self.sure = None;
        match j {
            Job::Assoc => self.acts.push(Act::Register),
            Job::Export => self.acts.push(Act::SaveSet),
            Job::Update => self.acts.push(Act::Update),
            Job::Report => {
                let ok = files::to_clipboard(self.hwnd, &crate::report::text());
                if ok {
                    self.say(tr("copied"));
                }
            }
            Job::Import => self.acts.push(Act::LoadSet),
            Job::Turn => self.rotate(),
            Job::Mirror => self.mirror(),
            Job::Picture => {
                (self.turns, self.mirrored) = (0, false);
                for i in set::ASPECT..=set::SHARP {
                    if self.opts[i] != set::OPTS[i].def {
                        self.set_opt(i, set::OPTS[i].def);
                    }
                }
                self.turned();
            }
            Job::Flat => {
                for i in (set::EVEN..=set::WAYS).chain([set::EQ]) {
                    if self.opts[i] != set::OPTS[i].def {
                        self.set_opt(i, set::OPTS[i].def);
                    }
                }
            }
            Job::Forget => {
                self.visited.clear();
                files::forget();
                shell::update_jumps();
                self.forget_series();
                self.load_recent();
            }
            Job::Keys => {
                self.keys = keys::defaults();
                self.save_keys();
            }
            Job::Reset => {
                let old = std::mem::replace(&mut self.opts, set::defaults());
                let mut c = Config::load();
                c.opts = self.opts;
                c.save();
                self.load_devices();
                self.set_device(0);
                (0..old.len()).filter(|i| old[*i] != set::OPTS[*i].def).for_each(|i| self.apply_opt(i));
            }
        }
    }

    pub fn line(&self, n: u8) -> Option<Line> {
        self.lines().get(n as usize).copied()
    }

    /// d: стрелка в строке; 0: щелчок по самой строке.
    pub(super) fn set_line(&mut self, n: u8, d: i32) {
        let Some(l) = self.line(n) else { return };
        if !matches!(l, Line::Do(_)) {
            self.sure = None;
        }
        match l {
            Line::Opt(i) => {
                let step = if d == 0 { 1 } else { d };
                self.set_opt(i, (self.opts[i] as i32 + step).rem_euclid(set::OPTS[i].count() as i32) as u8);
            }
            Line::Now(k) => self.adjust(k, d),
            Line::Band(b) => {
                let mut o = self.opts;
                if !set::bend(&mut o, b as usize, if d == 0 { 1 } else { d }) {
                    return self.say(tr("eq_full"));
                }
                self.opts = o;
                self.set_opt(set::EQ, o[set::EQ]);
            }
            Line::Profile => self.set_profile(if d == 0 { 1 } else { d }),
            Line::Device => {
                let (n, step) = (self.devices.len().max(1) as i32, if d == 0 { 1 } else { d });
                self.set_device((self.device_at() as i32 + step).rem_euclid(n) as usize);
            }
            Line::Loop if self.is_media() => self.run(Cmd::Loop),
            Line::Top => self.run(Cmd::Top),
            Line::Stats => self.toggle_stats(),
            Line::Do(j) => self.do_job(j),
            Line::Lang(i) => self.set_lang(i as usize),
            Line::Bind(i) => {
                self.grab = Some(i as usize);
                self.note.clear();
            }
            _ => {}
        }
    }

    /// Меняет язык надписей: 0 как в Windows.
    pub(super) fn set_lang(&mut self, n: usize) {
        let tag = if n == 0 { "" } else { lang::ALL[n - 1].tag };
        let mut c = Config::load();
        c.lang = tag.into();
        c.save();
        lang::set(tag);
        self.lang = n;
        self.note.clear();
        self.g.relang();
        self.load_devices();
        self.load_recent();
        self.dirty = true;
    }

    /// Самый первый запуск: сначала спрашиваем язык, файлы подождут.
    pub fn welcome(&mut self, files: Vec<PathBuf>) {
        (self.picking, self.held) = (Some(lang::system()), files);
        self.dirty = true;
    }

    pub(super) fn pick_key(&mut self, n: usize, k: VIRTUAL_KEY, repeat: bool) {
        let (all, half) = (lang::ALL.len(), lang::ALL.len().div_ceil(2));
        let to = match k {
            VK_RETURN | VK_SPACE if !repeat => return self.pick_lang(n),
            VK_UP => n.checked_sub(1),
            VK_DOWN => Some(n + 1),
            VK_LEFT => n.checked_sub(half),
            VK_RIGHT => Some(n + half),
            _ => None,
        };
        if let Some(to) = to.filter(|t| *t < all) {
            self.picking = Some(to);
            self.dirty = true;
        }
    }

    pub(super) fn pick_lang(&mut self, n: usize) {
        self.picking = None;
        self.set_lang(n + 1);
        let v = std::mem::take(&mut self.held);
        if !v.is_empty() {
            self.open_many(v);
        }
    }

    /// Имеет ли смысл менять это прямо сейчас.
    pub fn can_adjust(&self, k: u8) -> bool {
        match k {
            set::SOUND_SHIFT => self.has_video && self.is_media() && !self.anim,
            set::SUB_SHIFT => self.has_video && self.is_media() && self.sub.is_some(),
            set::SPEED => self.is_media(),
            set::SLEEP => self.is_media() && !self.anim,
            _ => true,
        }
    }

    /// d: -1 меньше, 1 больше, 0 вернуть как было.
    pub(super) fn adjust(&mut self, k: u8, d: i32) {
        if !self.can_adjust(k) {
            return;
        }
        let step = |v: usize, def: usize, n: usize| if d == 0 { def } else { (v as i32 + d).clamp(0, n as i32 - 1) as usize };
        match k {
            set::SPEED => self.set_rate(step(self.rate, 2, SPEEDS.len())),
            set::SLEEP => self.set_sleep(step(self.sleep, 0, set::SLEEP_END + 1)),
            set::SIZE => self.set_opt(set::SUB_SIZE, step(self.opts[set::SUB_SIZE] as usize, 1, set::SUB_SCALE.len()) as u8),
            _ => self.set_shift(k as usize, d as f64),
        }
    }

    pub fn adjust_text(&self, k: u8) -> String {
        match k {
            set::SPEED => lang::dec(&format!("{}×", SPEEDS[self.rate])),
            set::SLEEP if self.sleep == set::SLEEP_END => tr("at_end").into(),
            set::SLEEP => self.sleep_left().map_or(tr("off").into(), |m| trf("min", &[&m])),
            set::SIZE => set::value(set::OPTS[set::SUB_SIZE].vals[self.opts[set::SUB_SIZE] as usize]),
            _ => match self.shift[k as usize] {
                v if v.abs() < 0.001 => trf("sec", &[&0]),
                v => trf("sec", &[&format!("{}{}", if v > 0.0 { "+" } else { "−" }, seconds(v.abs()))]),
            },
        }
    }

    pub(super) fn audio_by_lang(&self) -> Option<usize> {
        let l = set::OPTS[set::LANG].vals[self.opts[set::LANG] as usize];
        let l = lang::track_no(l.strip_prefix('@')?)?;
        // Если такая уже играет, другую с тем же языком не ищем.
        let fits = |a: &ff::Track| a.label.speaks(l);
        if self.audios.get(self.audio).is_some_and(fits) { Some(self.audio) } else { self.audios.iter().position(fits) }
    }

    /// Какие субтитры включить самим.
    pub(super) fn auto_sub(&self) -> Option<usize> {
        // Из подходящих берём лучшие, из одинаковых первые.
        let best = |fits: &dyn Fn(&Label) -> bool| {
            let all = self.subs.iter().enumerate().filter(|(_, s)| fits(&s.0));
            all.min_by_key(|(_, s)| s.0.rank()).map(|(i, _)| i)
        };
        let l = match self.opts[set::SUBS] {
            // Если рядом ничего нет, то файл, который сами бросили на окно.
            0 => return best(&|s| s.near).or_else(|| self.subs.iter().position(|s| matches!(s.1, SubSrc::File(_)))),
            set::NO_SUBS => return None,
            n => set::OPTS[set::SUBS].vals[n as usize],
        };
        let l = l.strip_prefix('@').and_then(lang::track_no)?;
        // Язык в файле бывает указан неверно, тогда выручает название дорожки.
        let find = |forced: bool| {
            let ok = |s: &Label| (s.rank() == lang::FORCED) == forced;
            best(&|s| ok(s) && s.speaks(l)).or_else(|| best(&|s| ok(s) && s.mentions(l)))
        };
        // Файл, в имени которого язык не указан.
        let plain = || best(&|s| s.near && s.lang.is_none() && matches!(&*s.text, "" | "full" | "default" | "sdh" | "cc"));
        find(false).or_else(plain).or_else(|| find(true))
    }

    pub fn recycled(&mut self, p: &Path, next: Option<PathBuf>, ok: bool) {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !ok {
            self.open(p);
            return self.say(tr("e_delete"));
        }
        files::set_resume(p, None);
        self.list.retain(|x| x != p);
        self.cache.retain(|c| c.0 != p);
        match next {
            Some(n) => self.open(&n),
            None => self.acts.push(Act::Title("Blik".into())),
        }
        self.say(&trf("binned", &[&name]));
    }

    pub(super) fn fps(&self) -> f64 {
        let i = match &self.engine {
            Engine::Ff(f) => Some(&f.info),
            _ => self.info.as_ref(),
        };
        i.map(|i| i.fps).filter(|f| *f > 1.0).unwrap_or(25.0)
    }

    pub(super) fn save_shot(&mut self, p: PathBuf) {
        if !self.has_video || self.busy_shot {
            return;
        }
        if !ff::available() {
            return self.say(tr("shot_ff"));
        }
        let (t, fps) = (self.pos().min(self.duration() - 0.5 / self.fps()).max(0.0), self.fps());
        // На экране последний кадр не позже t, а ffmpeg берёт первый не раньше указанного времени.
        let at = if let Engine::Ff(f) = &self.engine { f.frame_at(0.0) } else { (t - 1.0 / fps + 0.001).max(0.0) };
        self.busy_shot = true;
        let hdr = self.info.as_ref().is_some_and(|i| i.hdr);
        self.spawn(move || Msg::Shot { ok: files::shot_path(&p, t).is_some_and(|out| ff::save_frame(&p, at, &out, hdr)) });
    }

    /// Один кадр вперёд или назад, воспроизведение встаёт на паузу.
    pub(super) fn step(&mut self, d: f64) {
        if !self.has_video || !self.ready {
            return;
        }
        if self.playing {
            self.toggle();
        }
        if d > 0.0
            && self.seek_to.is_none()
            && let Engine::Mf(m) = &self.engine
            && m.step()
        {
            return;
        }
        if d < 0.0
            && self.seek_to.is_none()
            && let Engine::Mf(m) = &mut self.engine
            && m.back()
        {
            self.ended = false;
            return;
        }
        let t = if let Engine::Ff(f) = &self.engine { f.frame_at(d) } else { self.pos() + d / self.fps() };
        self.seek(t, false);
    }

    /// Есть из чего выбирать: единственная дорожка в меню не нужна, если она не из файла.
    pub(super) fn many_sounds(&self) -> bool {
        self.audios.len() > 1 || self.audios.iter().any(|a| a.file.is_some())
    }

    pub fn has_tracks(&self) -> bool {
        self.kind == Kind::Video && self.is_media() && (self.many_sounds() || !self.subs.is_empty())
    }

    pub fn items(&self) -> Vec<Item> {
        let mut v = vec![];
        if self.page == Page::Sound {
            v.push(Item::Head(tr("where_sound")));
            v.extend((0..self.devices.len()).map(Item::Device));
            return v;
        }
        if self.page == Page::Marks {
            v.push(Item::Do(Cmd::AddMark));
            v.extend((0..self.marks.len()).map(Item::Mark));
            return v;
        }
        if self.page == Page::Tools {
            v.push(Item::Head(tr("tools")));
            if self.has_video {
                v.push(Item::Do(Cmd::Sheet));
            }
            v.push(Item::Do(Cmd::Cut));
            if self.has_video {
                v.push(Item::Do(Cmd::Exact));
            }
            if self.sub.is_some() && self.has_video {
                v.push(Item::Do(Cmd::SubMark));
            }
            if self.sub_fixed() {
                v.push(Item::Do(Cmd::SubSave));
            }
            v.extend(self.part_items().into_iter().map(Item::Do));
            return v;
        }
        if self.page == Page::Find {
            v.push(Item::FindHead);
            v.extend((0..self.hits.len()).map(Item::Cue));
            return v;
        }
        if self.page == Page::Files {
            v.push(Item::FindHead);
            v.extend(self.hits.iter().map(|k| Item::File(*k as usize)));
            return v;
        }
        if self.page == Page::List {
            v.push(Item::ListHead);
            v.extend((0..self.list.len()).map(Item::File));
            return v;
        }
        if self.page == Page::Recent {
            if self.old_queue && !self.own_list {
                v.push(Item::Do(Cmd::Queue));
            }
            let mut n = (0..self.recent.len()).filter(|n| Some(&self.recent[*n].0) != self.path.as_ref()).map(Item::Recent).peekable();
            if n.peek().is_some() {
                v.push(Item::Head(tr("recents")));
                v.extend(n);
            }
            return v;
        }
        if self.page == Page::Quick {
            for k in [set::SPEED, set::SLEEP, set::SOUND_SHIFT, set::SUB_SHIFT, set::SIZE] {
                if self.can_adjust(k) && (k != set::SIZE || self.sub.is_some()) {
                    v.push(Item::Step(k));
                }
            }
            if self.is_media() {
                v.push(Item::Do(Cmd::Loop));
                if self.duration() > 0.0 {
                    v.push(Item::Do(Cmd::Ab));
                    v.push(Item::Do(Cmd::Goto));
                }
                v.push(Item::Do(Cmd::Sound));
                if self.sub.is_some_and(|n| self.wordy(n)) {
                    v.push(Item::Do(Cmd::Find));
                }
                if self.duration() > 0.0 && !self.anim {
                    v.extend([Cmd::Marks, Cmd::Tools].map(Item::Do));
                }
            }
            v.push(Item::Do(Cmd::Top));
            if self.has_video {
                v.push(Item::Do(Cmd::Shot));
            }
            if self.path.is_some() {
                v.extend([Cmd::Reveal, Cmd::Delete].map(Item::Do));
            }
            if self.opts[set::RECENT] == 1 {
                v.push(Item::Do(Cmd::Recent));
            }
            v.push(Item::Do(Cmd::Settings));
            return v;
        }
        if self.many_sounds() {
            v.push(Item::Head(tr("dub")));
            v.extend((0..self.audios.len()).map(Item::Audio));
        }
        if !self.subs.is_empty() {
            v.extend([Item::Head(tr("subs")), Item::NoSubs]);
            v.extend((0..self.subs.len()).map(Item::Sub));
            let more: Vec<_> = (0..self.subs.len()).filter(|n| Some(*n) != self.sub && self.wordy(*n)).collect();
            if self.sub.is_some() && !more.is_empty() {
                v.extend([Item::Head(tr("subs2")), Item::Sub2(None)]);
                v.extend(more.into_iter().map(|n| Item::Sub2(Some(n))));
            }
        }
        v
    }

    /// Дорожка из текста, а не из картинок.
    pub(super) fn wordy(&self, n: usize) -> bool {
        match &self.subs[n].1 {
            SubSrc::File(p) => !subs::is_pics(p),
            SubSrc::Inner(k) => !self.info.as_ref().and_then(|i| i.subs.get(*k)).is_some_and(|t| t.is_picture()),
        }
    }

    /// Есть ли сейчас субтитры на экране.
    pub fn subs_shown(&self) -> bool {
        !self.sub_text.is_empty() || !self.sub2_text.is_empty() || self.pic.as_ref().is_some_and(|p| !p.1.is_empty()) || self.painter.as_ref().is_some_and(|p| !p.is_empty())
    }

    /// Куда рисовать субтитры ASS: размеры кадра и окна в единицах интерфейса.
    pub fn sub_view(&self) -> Option<SubView> {
        let ((w, h), full) = match &self.engine {
            Engine::Mf(m) if m.size.0 > 0 => ((m.size.0 as f32, m.size.1 as f32), m.size.1 as f32),
            Engine::Ff(f) if f.info.w > 0 => ((f.info.w as f32, f.info.h as f32), f.info.full.1 as f32),
            _ => return None,
        };
        let (w, h) = self.shown(w, h);
        let (x, y, vw, vh) = self.fitted(w, h);
        let (sw, sh) = self.size();
        let px = sw / self.g.w.max(1) as f32;
        let video = R::new(x * px, y * px, vw * px, vh * px);
        let (l, t) = (video.x.max(0.0), video.y.max(0.0));
        Some(SubView {
            area: R::new(l, t, (video.x + video.w).min(sw) - l, (video.y + video.h).min(sh) - t - video.h * set::SUB_LIFT[self.opts[set::SUB_POS] as usize]),
            pixel: video.h / full.max(1.0),
            video,
            zoom: set::SUB_SCALE[self.opts[set::SUB_SIZE] as usize],
            back: self.opts[set::SUB_BACK] == 1,
        })
    }

    /// Обновляет субтитры к текущему моменту; true, если картинка изменилась.
    pub fn update_sub_text(&mut self) -> bool {
        let t = self.sub_time();
        let styled = matches!(self.cues, Lines::Ass(_)) && self.opts[set::SUB_LOOK] == 0 && self.has_video;
        let view = if styled { self.sub_view() } else { None };
        let mut moved = false;
        match (&self.cues, view) {
            (Lines::Ass(d), Some(v)) => {
                if self.painter.is_none() {
                    self.painter = self.g.painter().ok();
                    if let Some(p) = self.painter.as_mut().filter(|_| !self.font_files.is_empty()) {
                        p.add_fonts(&self.font_files);
                    }
                }
                if let Some(p) = &mut self.painter {
                    if self.playing && Instant::now() < self.sub_rest {
                        return false;
                    }
                    moved = p.update(d, t, v);
                }
            }
            _ => moved |= self.painter.take().is_some(),
        }
        let pic = if let Lines::Pics(p) = &self.cues { p.at(t).map(|i| (p, i)) } else { None };
        if pic.as_ref().map(|p| p.1) != self.pic.as_ref().map(|p| p.0) {
            let make = |p: crate::pics::Pic| Some((R::new(p.x, p.y, p.w as f32, p.h as f32), self.g.bitmap(p.w, p.h, &p.px).ok()?));
            self.pic = pic.map(|(p, i)| (i, p.show(i).into_iter().filter_map(make).collect()));
            moved = true;
        }
        let s2 = self.cues2.at(t);
        moved |= s2 != self.sub2_text;
        self.sub2_text = s2;
        let s = if self.cues.is_empty() || self.painter.is_some() { String::new() } else { self.cues.at(t) };
        let new = moved || s != self.sub_text;
        self.sub_text = s;
        new
    }

    /// Привязывает кадр Media Foundation к слою окна.
    pub(super) fn attach(&mut self) {
        if let Engine::Mf(m) = &self.engine
            && self.has_video
            && m.size.0 > 0
        {
            self.layout_video();
            let h = m.swapchain();
            if h.is_some() {
                let _ = self.g.set_video(h);
            }
        }
    }

    /// Размер кадра для зрителя: с выбранными пропорциями и поворотом.
    pub fn shown(&self, w: f32, h: f32) -> (f32, f32) {
        let a = if self.kind == Kind::Video && !self.anim { set::ASPECTS[self.opts[set::ASPECT] as usize] } else { 0.0 };
        let w = if a > 0.0 { (h * a).round() } else { w };
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// Переводит кадр w×h в место r с отражением и поворотом.
    pub fn turning(&self, r: (f32, f32, f32, f32), w: f32, h: f32) -> Matrix3x2 {
        let s = if self.mirrored { -1.0 } else { 1.0 };
        // Столбцы: куда смотрят оси кадра после поворота по часовой стрелке.
        let (c, n) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][self.turns as usize];
        let m = Matrix3x2 { m11: s * c, m12: s * n, m21: -n, m22: c, m31: 0.0, m32: 0.0 };
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        Matrix3x2 { m31: cx - (m.m11 * w + m.m21 * h) / 2.0, m32: cy - (m.m12 * w + m.m22 * h) / 2.0, ..m }
    }

    /// Полезная часть кадра без полос, тоже повёрнутая.
    pub(super) fn useful(&self) -> (f32, f32, f32, f32) {
        let mut a = self.area.unwrap_or(ff::WHOLE);
        if self.mirrored {
            a.0 = 1.0 - a.0 - a.2;
        }
        for _ in 0..self.turns {
            a = (1.0 - a.1 - a.3, a.0, a.3, a.2);
        }
        a
    }

    pub fn fitted(&self, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let (ww, wh) = (self.g.w as f32, self.g.h as f32);
        let crop = if self.kind == Kind::Video { self.crop } else { 0 };
        let a = if crop > 0 { self.useful() } else { ff::WHOLE };
        // Всё, что не влезло, просто выходит за край окна.
        let (kx, ky) = (ww / (w * a.2), wh / (h * a.3));
        let k = match crop {
            0 => kx.min(ky),
            1 => (kx * ky).sqrt(),
            _ => kx.max(ky),
        };
        let (vw, vh) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
        let (x, y) = (ww / 2.0 - (a.0 + a.2 / 2.0) * vw, wh / 2.0 - (a.1 + a.3 / 2.0) * vh);
        let l = self.lens;
        if l.k <= 1.0 || self.kind != Kind::Video {
            return (x.floor(), y.floor(), vw, vh);
        }
        // Приближаем от середины окна; дальше края картинки не сдвигаем.
        let (w, h) = ((vw * l.k).round(), (vh * l.k).round());
        let put = |p: f32, d: f32, size: f32, room: f32| {
            let v = room / 2.0 + (p - room / 2.0) * l.k + d;
            if size > room { v.clamp(room - size, 0.0) } else { (room - size) / 2.0 }
        };
        (put(x, l.x, w, ww).floor(), put(y, l.y, h, wh).floor(), w, h)
    }

    /// Есть ли что обрезать: полосы по краям окна или вшитые в видео.
    pub(super) fn can_crop(&self) -> bool {
        let (w, h) = match &self.engine {
            Engine::Mf(m) => (m.size.0 as f32, m.size.1 as f32),
            Engine::Ff(f) => (f.info.w as f32, f.info.h as f32),
            Engine::None => return false,
        };
        let (w, h) = self.shown(w, h);
        let a = self.useful();
        let (ww, wh) = (self.g.w as f32, self.g.h as f32);
        let whole = (ww / w).min(wh / h);
        let fill = (ww / (w * a.2)).max(wh / (h * a.3));
        w > 0.0 && h > 0.0 && fill / whole > 1.005
    }

    pub(super) fn set_crop(&mut self, m: u8) {
        self.crop = m;
        self.look_for_bars();
        self.layout_video();
        self.say(match m {
            0 => tr("whole"),
            _ if self.area.is_some() && !self.can_crop() => tr("no_bars"),
            1 => tr("crop_1"),
            _ => tr("crop_2"),
        });
    }

    /// Полосы ищем один раз на файл и только если обрезка включена.
    pub(super) fn look_for_bars(&mut self) {
        if self.crop == 0 || self.area.is_some() || self.looking || self.kind != Kind::Video || !self.has_video {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        self.looking = true;
        let (id, d) = (self.id, self.duration());
        self.spawn(move || Msg::Bars { id, area: ff::bars(&p, d) });
    }

    pub(super) fn layout_video(&self) {
        if let Engine::Mf(m) = &self.engine
            && m.size.0 > 0
            && m.size.1 > 0
        {
            let (w, h) = self.shown(m.size.0 as f32, m.size.1 as f32);
            let r = self.fitted(w, h);
            // Рисовать крупнее, чем кадр в файле, незачем: остальное растянет сама Windows.
            let less = if self.lens.k > 1.0 { (w.max(r.2 / self.lens.k) / r.2).min(1.0) } else { 1.0 };
            // Движок рисует неповёрнутый кадр, поворачивает его уже Windows.
            let (w, h) = if self.turns % 2 == 1 { (r.3, r.2) } else { (r.2, r.3) };
            let small = ((w * less).round().max(1.0), (h * less).round().max(1.0));
            m.set_size(small.0 as i32, small.1 as i32);
            let (kx, ky, t) = (w / small.0, h / small.1, self.turning(r, w, h));
            self.g.place_video(&Matrix3x2 { m11: t.m11 * kx, m12: t.m12 * kx, m21: t.m21 * ky, m22: t.m22 * ky, ..t });
        }
    }
}
