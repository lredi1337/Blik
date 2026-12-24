//! Повтор фрагмента и таймер сна.

use super::*;

impl App {
    /// Перематывает сама программа: кнопки ради этого не показываем.
    pub(super) fn jump(&mut self, t: f64) {
        let moved = self.moved;
        self.seek(t, false);
        self.moved = moved;
    }

    /// Первый раз отмечает начало фрагмента, второй конец, третий выключает повтор.
    pub(super) fn mark_ab(&mut self) {
        if !self.ready || self.duration() <= 0.0 {
            return;
        }
        let t = self.pos();
        match self.ab {
            None => {
                self.ab = Some((t, None));
                self.say(&self.with_keys(&trf("ab_a", &[&files::time(t)])));
            }
            Some((a, None)) if (t - a).abs() < 0.5 => self.say(tr("ab_short")),
            Some((a, None)) => {
                let (a, b) = (a.min(t), a.max(t));
                self.ab = Some((a, Some(b)));
                self.jump(a);
                self.say(&self.with_keys(&trf("ab_on", &[&files::time(a), &files::time(b)])));
            }
            Some(_) => {
                self.ab = None;
                self.say(tr("ab_off"));
            }
        }
        self.dirty = true;
    }

    /// Просыпаемся к концу фрагмента, но не реже четырёх раз в секунду: могут перемотать.
    /// Таймер нужен, только пока видео идёт к концу фрагмента. Дальше этого места он
    /// просыпался бы зря; когда вернутся назад, его снова заведёт seek.
    pub(super) fn arm_ab(&self) {
        if let Some((_, Some(b))) = self.ab.filter(|_| self.playing && self.ab_in) {
            let left = if self.seek_to.is_some() || !self.ready { 0.05 } else { (b - self.pos()) / SPEEDS[self.rate] };
            unsafe { SetTimer(Some(self.hwnd), T_AB, (left * 1000.0).clamp(10.0, 250.0) as u32, None) };
        }
    }

    pub(super) fn check_ab(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_AB);
        }
        let Some((a, Some(b))) = self.ab.filter(|_| self.playing && self.ab_in) else { return };
        if self.ready
            && self.seek_to.is_none()
            && self.pos() >= b
        {
            return self.jump(a);
        }
        self.arm_ab();
    }

    pub(super) fn set_sleep(&mut self, n: usize) {
        self.sleep = n;
        self.sleep_at = set::SLEEP_MIN.get(n.wrapping_sub(1)).map(|m| Instant::now() + Duration::from_secs(m * 60));
        self.fade_to(1.0);
        self.arm_sleep();
        let s = match n {
            0 => tr("sl_off").into(),
            set::SLEEP_END => tr("sl_end").into(),
            _ => trf("sl_on", &[&self.adjust_text(set::SLEEP)]),
        };
        self.say(&s);
    }

    /// Сколько минут осталось до паузы.
    pub fn sleep_left(&self) -> Option<u64> {
        self.sleep_at.map(|at| at.saturating_duration_since(Instant::now()).as_secs_f32()).map(|s| (s / 60.0).ceil() as u64)
    }

    pub(super) fn fade_to(&mut self, k: f32) {
        if k != self.fade {
            self.fade = k;
            self.push_volume();
        }
    }

    pub(super) fn arm_sleep(&self) {
        unsafe {
            if let Some(at) = self.sleep_at {
                let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
                SetTimer(Some(self.hwnd), T_SLEEP, ((left - FADE) * 1000.0).max(150.0) as u32, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), T_SLEEP);
            }
        }
    }

    pub(super) fn check_sleep(&mut self) {
        let Some(at) = self.sleep_at else { return self.arm_sleep() };
        let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
        if left > 0.0 {
            if left < FADE && self.fade == 1.0 && self.playing {
                self.say(&self.with_keys(tr("sl_soon")));
            }
            self.fade_to((left / FADE).min(1.0));
            return self.arm_sleep();
        }
        (self.sleep, self.sleep_at) = (0, None);
        self.arm_sleep();
        if self.playing && self.is_media() {
            // Громкость вернёт play(): остаток звука в буфере не должен грянуть.
            let moved = self.moved;
            self.toggle();
            self.moved = moved;
            self.remember_place();
            self.say(tr("sl_done"));
        } else {
            self.fade_to(1.0);
        }
    }

    pub(super) fn next_video(&self) -> Option<PathBuf> {
        let i = self.list.iter().position(|p| Some(p) == self.path.as_ref())?;
        self.list[i + 1..].iter().find(|p| files::kind(p) == Some(Kind::Video)).cloned()
    }
}
