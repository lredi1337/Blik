//! Временное ускорение и жесты мыши.

use super::*;

/// Скорость, пока держат клавишу или кнопку мыши: номер в SPEEDS.
const FAST: usize = SPEEDS.len() - 1;
/// Через сколько удержание кнопки уже не щелчок, мс.
const LONG_PRESS: u32 = 450;

/// Чем держат ускорение и какая скорость была.
#[derive(Clone, Copy, PartialEq)]
pub struct Hold {
    rate: usize,
    /// Клавиша; None: кнопка мыши.
    key: Option<VIRTUAL_KEY>,
}

impl Hold {
    pub fn rate(&self) -> usize {
        self.rate
    }
    pub fn by_mouse(&self) -> bool {
        self.key.is_none()
    }
}

impl App {
    pub(super) fn start_hold(&mut self, key: Option<VIRTUAL_KEY>) -> bool {
        if self.hold.is_some() || !self.is_media() || !self.playing || !self.ready || self.rate == FAST {
            return false;
        }
        self.hold = Some(Hold { rate: self.rate, key });
        self.turn_rate(FAST);
        true
    }

    /// Отпустили: возвращаем прежнюю скорость.
    pub fn stop_hold(&mut self) {
        if let Some(h) = self.hold.take() {
            self.turn_rate(h.rate);
        }
    }

    pub fn key_up(&mut self, k: VIRTUAL_KEY) {
        if self.hold.is_some_and(|h| h.key == Some(k)) {
            self.stop_hold();
        }
    }

    /// Кнопку нажали на самом видео: возможно, это удержание.
    pub(super) fn arm_hold(&self) {
        if self.opts[set::HOLD] == 1 && self.is_media() && self.playing {
            unsafe { SetTimer(Some(self.hwnd), T_HOLD, LONG_PRESS, None) };
        }
    }

    pub(super) fn check_hold(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_HOLD);
        }
        let near = (self.mouse.0 - self.press_at.0).abs() + (self.mouse.1 - self.press_at.1).abs() < 8.0;
        if self.body && near && self.start_hold(None) {
            // Отпускание больше не щелчок: паузы не будет.
            self.body = false;
        }
    }

    /// Средняя кнопка мыши.
    pub fn middle_click(&mut self) {
        if self.picking.is_some() || self.settings.is_some() {
            return;
        }
        self.poke();
        match self.opts[set::MIDDLE] {
            1 => self.set_full(!self.full),
            2 if self.is_media() => self.toggle(),
            3 if self.is_media() => self.click(Id::Mute),
            4 => self.go(1),
            _ => {}
        }
    }

    /// Боковые кнопки; d: −1 назад, 1 вперёд.
    pub fn side_click(&mut self, d: i32) {
        if self.picking.is_some() || self.settings.is_some() {
            return;
        }
        match self.opts[set::SIDE] {
            0 => self.go(d),
            1 if self.is_media() => self.skip(set::ARROW_S[self.opts[set::ARROWS] as usize] * d as f64),
            2 if self.is_media() => self.go_chapter(d),
            _ => {}
        }
    }
}
