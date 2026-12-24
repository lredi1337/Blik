//! Чтение заголовков сжатого видео по битам.

/// Находит части потока: каждая начинается с метки 00 00 01.
pub fn split(d: &[u8]) -> Vec<&[u8]> {
    let (mut v, mut from, mut i) = (vec![], None, 0);
    while i + 2 < d.len() {
        if d[i + 2] > 1 {
            i += 3;
        } else if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            if let Some(f) = from.replace(i + 3) {
                v.push(trim(&d[f..i]));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    if let Some(f) = from {
        v.push(trim(&d[f..]));
    }
    v.retain(|n| n.len() > 2);
    v
}

/// Нули в конце части её данными не бывают.
fn trim(d: &[u8]) -> &[u8] {
    &d[..d.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1)]
}

/// Биты части потока без вставленных в неё защитных байтов. За концом данных идут нули.
pub struct Bits {
    d: Vec<u8>,
    at: usize,
}

impl Bits {
    /// head: сколько байтов в начале занимает заголовок самой части.
    pub fn new(nal: &[u8], head: usize) -> Bits {
        // Заголовку больше не нужно, а сами данные кадра читает видеокарта.
        let nal = &nal[head.min(nal.len())..];
        let nal = &nal[..nal.len().min(4096)];
        let (mut d, mut zeros) = (Vec::with_capacity(nal.len()), 0);
        for b in nal {
            if zeros >= 2 && *b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if *b == 0 { zeros + 1 } else { 0 };
            d.push(*b);
        }
        Bits { d, at: 0 }
    }
    pub fn bit(&mut self) -> bool {
        let b = self.d.get(self.at / 8).is_some_and(|b| b >> (7 - self.at % 8) & 1 == 1);
        self.at += 1;
        b
    }
    pub fn u(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| v << 1 | self.bit() as u32)
    }
    pub fn skip(&mut self, n: usize) {
        self.at += n;
    }
    pub fn ue(&mut self) -> u32 {
        let mut n = 0;
        while !self.bit() {
            n += 1;
            if n > 31 {
                return u32::MAX;
            }
        }
        (1 << n) - 1 + self.u(n)
    }
    pub fn se(&mut self) -> i32 {
        let v = self.ue() as i64;
        (if v & 1 == 1 { (v + 1) / 2 } else { -v / 2 }) as i32
    }
    pub fn pos(&self) -> usize {
        self.at
    }
    /// Прочитали больше, чем было: заголовок повреждён.
    pub fn over(&self) -> bool {
        self.at > self.d.len() * 8
    }
    /// Есть ли что-то до завершающей единицы.
    pub fn more(&self) -> bool {
        let Some(i) = self.d.iter().rposition(|b| *b != 0) else { return false };
        self.at < i * 8 + 7 - self.d[i].trailing_zeros() as usize
    }
}

/// Что поток говорит о цвете и форме точки; 0: ничего.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Look {
    pub full: bool,
    pub transfer: u32,
    pub matrix: u32,
    pub primaries: u32,
    pub sar: (u32, u32),
}

impl Look {
    /// Начало раздела VUI, одинаковое у H.264 и HEVC.
    pub fn read(b: &mut Bits) -> Look {
        const SAR: [(u32, u32); 17] = [(0, 0), (1, 1), (12, 11), (10, 11), (16, 11), (40, 33), (24, 11), (20, 11), (32, 11), (80, 33), (18, 11), (15, 11), (64, 33), (160, 99), (4, 3), (3, 2), (2, 1)];
        let mut l = Look::default();
        if b.bit() {
            let n = b.u(8);
            l.sar = if n == 255 { (b.u(16), b.u(16)) } else { SAR.get(n as usize).copied().unwrap_or_default() };
        }
        if b.bit() {
            b.bit();
        }
        if b.bit() {
            b.u(3);
            l.full = b.bit();
            if b.bit() {
                (l.primaries, l.transfer, l.matrix) = (b.u(8), b.u(8), b.u(8));
            }
        }
        if b.bit() {
            (b.ue(), b.ue());
        }
        l
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_stream() {
        let v = split(&[0, 0, 0, 1, 0x67, 5, 6, 0, 0, 1, 0x68, 7, 8, 9, 0, 0]);
        assert_eq!(v, [&[0x67u8, 5, 6][..], &[0x68, 7, 8, 9]]);
        assert!(split(&[1, 2, 3]).is_empty() && split(&[]).is_empty());
    }
    #[test]
    fn reads_codes() {
        // 1 | 010 | 011 | 00100 | 1 (конец)
        let mut b = Bits::new(&[0, 0b1010_0110, 0b0100_1000], 1);
        assert_eq!((b.ue(), b.ue(), b.ue(), b.more()), (0, 1, 2, true));
        assert_eq!((b.ue(), b.more(), b.over()), (3, false, false));
        b.u(9);
        assert!(b.over());
        assert_eq!(Bits::new(&[0b0010_1000], 0).se(), -2);
        // Защитный байт 3 после двух нулей не читается.
        assert_eq!(Bits::new(&[0, 0, 3, 1], 0).u(24), 1);
    }
}
