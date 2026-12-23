//! Рисует субтитры ASS: раскладывает текст, превращает буквы в контуры и держит готовое,
//! пока реплика на экране.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::ass::{Color, Doc, Line, Look, Point, Step, drawing};
use crate::gfx::R;

/// Куда рисовать, в единицах окна.
#[derive(Clone, PartialEq)]
pub struct View {
    /// Весь кадр видео: к нему привязаны надписи с координатами.
    pub video: R,
    /// Видимая часть кадра: в ней держатся обычные реплики.
    pub area: R,
    /// Размер обычных реплик из настроек.
    pub zoom: f32,
    /// Тёмная подложка под обычными репликами.
    pub back: bool,
    /// Во сколько раз кадр на экране больше, чем в файле.
    pub pixel: f32,
}

/// Подобранный шрифт.
#[derive(Clone)]
struct Font {
    set: Option<IDWriteFontCollection>,
    family: HSTRING,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
    stretch: DWRITE_FONT_STRETCH,
    /// Размер в ASS это высота строки: отсюда кегль и доля над базовой линией.
    em: f32,
    up: f32,
}

struct Part {
    shape: ID2D1Geometry,
    /// Границы вместе с обводкой.
    area: D2D_RECT_F,
    fill: Color,
    edge: Color,
    shade: Color,
    border: f32,
    shadow: f32,
}

struct Block {
    w: f32,
    h: f32,
    /// Обводка и тень выходят за высоту строк сверху и снизу.
    pad: (f32, f32),
    parts: Vec<Part>,
}

impl Block {
    fn new(w: f32, h: f32, parts: Vec<Part>) -> Block {
        let max = |f: fn(&Part) -> f32| parts.iter().map(f).fold(0.0, f32::max);
        Block { w, h, pad: (max(|p| p.border), max(|p| p.border + p.shadow)), parts }
    }
}

struct Item {
    event: usize,
    line: Line,
    block: Block,
    /// Верх обычной реплики; назначается один раз, чтобы текст не прыгал.
    top: Option<f32>,
    pos: Option<Point>,
    alpha: f32,
}

pub struct Painter {
    dw: IDWriteFactory5,
    d2: ID2D1Factory,
    round: ID2D1StrokeStyle,
    /// Шрифты из файла, затем системные.
    sets: Vec<(IDWriteFontSet, Option<IDWriteFontCollection>)>,
    faces: HashMap<(Arc<str>, bool, bool), Font>,
    items: Vec<Item>,
    view: Option<View>,
}

const SEMI: f32 = 0.995;
/// Больше реплик одновременно не рисуем.
const MOST: usize = 400;

impl Painter {
    pub fn new(dw: &IDWriteFactory, dc: &ID2D1DeviceContext) -> Result<Painter> {
        unsafe {
            let dw: IDWriteFactory5 = dw.cast()?;
            let d2 = dc.GetFactory()?;
            let round = d2.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() }, None)?;
            let sets = vec![(dw.GetSystemFontSet()?, None)];
            Ok(Painter { dw, d2, round, sets, faces: HashMap::new(), items: vec![], view: None })
        }
    }

    /// Добавляет шрифты, вложенные в видео.
    pub fn add_fonts(&mut self, files: &[PathBuf]) {
        let r: Result<()> = (|| unsafe {
            let b = self.dw.CreateFontSetBuilder()?;
            for f in files {
                // Испорченный шрифт просто пропускаем.
                if let Ok(f) = self.dw.CreateFontFileReference(&HSTRING::from(f.as_path()), None) {
                    let _ = b.AddFontFile(&f);
                }
            }
            let set = b.CreateFontSet()?;
            let all = self.dw.CreateFontCollectionFromFontSet(&set)?;
            self.sets.insert(0, (set, Some(all.cast()?)));
            Ok(())
        })();
        if r.is_ok() {
            self.faces.clear();
            self.items.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Готовит реплики к моменту t; true, если картинка изменилась.
    pub fn update(&mut self, doc: &Doc, t: f64, view: View) -> bool {
        let mut new = false;
        if self.view.as_ref() != Some(&view) {
            new = !self.items.is_empty();
            self.items.clear();
        }
        let mut on = doc.active(t);
        // Верхние слои важнее, остальное в таком количестве всё равно не прочесть.
        on.drain(..on.len().saturating_sub(MOST));
        let mut old = std::mem::take(&mut self.items);
        new |= old.len() != on.len();
        for event in on {
            let e = &doc.events[event];
            let (ms, len) = (((t - e.start) * 1000.0) as f32, ((e.end - e.start) * 1000.0) as f32);
            let it = match old.iter().position(|o| o.event == event) {
                Some(i) => {
                    let mut it = old.swap_remove(i);
                    if it.line.live {
                        let line = doc.line(event, t);
                        if line != it.line {
                            it.block = self.build(doc, &line, e.margin, &view);
                            it.line = line;
                            new = true;
                        }
                    }
                    it
                }
                None => {
                    new = true;
                    let line = doc.line(event, t);
                    let block = self.build(doc, &line, e.margin, &view);
                    Item { event, line, block, top: None, pos: None, alpha: 1.0 }
                }
            };
            self.items.push(it);
            let it = self.items.last_mut().unwrap();
            let (pos, alpha) = it.line.at(ms, len);
            new |= pos != it.pos || alpha != it.alpha;
            (it.pos, it.alpha) = (pos, alpha);
        }
        self.place(doc, &view);
        self.view = Some(view);
        new
    }

    /// Раскладывает обычные реплики, чтобы они не накрывали друг друга.
    fn place(&mut self, doc: &Doc, v: &View) {
        for i in 0..self.items.len() {
            let it = &self.items[i];
            if it.top.is_some() || it.pos.is_some() {
                continue;
            }
            let (e, row, h, (up, down)) = (&doc.events[it.event], (it.line.align - 1) / 3, it.block.h, it.block.pad);
            let m = e.margin[2] * v.video.h / doc.size[1];
            let mut y = match row {
                0 => v.area.y + v.area.h - m - h,
                1 => v.area.y + (v.area.h - h) / 2.0,
                _ => v.area.y + m,
            };
            // Снизу отступаем вверх, сверху и посередине вниз.
            loop {
                let hit = self.items.iter().filter(|o| doc.events[o.event].layer == e.layer).find_map(|o| {
                    let top = o.top? - o.block.pad.0;
                    let end = top + o.block.pad.0 + o.block.h + o.block.pad.1;
                    (h > 0.0 && o.block.h > 0.0 && y - up < end - 0.5 && top < y + h + down - 0.5).then_some((top, end))
                });
                match hit {
                    Some((top, _)) if row == 0 => y = top - h - down,
                    Some((_, end)) => y = end + up,
                    None => break,
                }
            }
            self.items[i].top = Some(y);
        }
    }

    /// Нижний край обычных реплик внизу кадра: чтобы поднять их над панелью.
    pub fn bottom(&self) -> f32 {
        let low = self.items.iter().filter(|i| i.line.align <= 3 && i.block.h > 0.0);
        low.filter_map(|i| Some(i.top? + i.block.h)).fold(0.0, f32::max)
    }

    pub fn draw(&self, doc: &Doc, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, lift: f32) {
        let Some(v) = &self.view else { return };
        let (kx, ky) = (v.video.w / doc.size[0], v.video.h / doc.size[1]);
        for it in &self.items {
            let Some(look) = it.line.segs.first().map(|s| &s.look) else { continue };
            if it.alpha <= 0.0 || it.block.parts.is_empty() {
                continue;
            }
            let (b, a) = (&it.block, it.line.align - 1);
            let (ax, ay) = ((a % 3) as f32 / 2.0, 1.0 - (a / 3) as f32 / 2.0);
            // Точка привязки на экране.
            let (px, py) = match (it.pos, it.top) {
                (Some([x, y]), _) => (v.video.x + x * kx, v.video.y + y * ky),
                (None, top) => {
                    let [l, r, _] = doc.events[it.event].margin;
                    let (x, w) = (v.area.x + l * kx, v.area.w - (l + r) * kx);
                    (x + w * ax, top.unwrap_or(0.0) + b.h * ay - if a < 3 { lift } else { 0.0 })
                }
            };
            let (ox, oy) = it.line.origin.map_or((px, py), |[x, y]| (v.video.x + x * kx, v.video.y + y * ky));
            let turn = look.turn.map(f32::to_radians);
            let (s, c) = (-turn[2]).sin_cos();
            let flat = Matrix3x2 { m11: turn[1].cos(), m12: 0.0, m21: 0.0, m22: turn[0].cos(), m31: 0.0, m32: 0.0 };
            let spin = Matrix3x2 { m11: c, m12: s, m21: -s, m22: c, m31: 0.0, m32: 0.0 };
            let (dx, dy) = (px - b.w * ax, py - b.h * ay);
            unsafe {
                if let Some([x1, y1, x2, y2]) = it.line.clip {
                    dc.SetTransform(&Matrix3x2::identity());
                    let r = D2D_RECT_F { left: v.video.x + x1.min(x2) * kx, top: v.video.y + y1.min(y2) * ky, right: v.video.x + x1.max(x2) * kx, bottom: v.video.y + y1.max(y2) * ky };
                    dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
                let set = |off: f32| dc.SetTransform(&(Matrix3x2::translation(dx - ox, dy - oy) * flat * spin * Matrix3x2::translation(ox + off, oy + off)));
                let paint = |c: Color, a: f32| brush.SetColor(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a });
                let stroke = |p: &Part| dc.DrawGeometry(&p.shape, brush, p.border * 2.0, &self.round);
                let fill = |p: &Part| dc.FillGeometry(&p.shape, brush, None);
                // Слой: внутри рисуем как обычно, а прозрачность применяется к готовому целому.
                let layer = |p: &Part, opacity: f32| {
                    let q = D2D1_LAYER_PARAMETERS1 { contentBounds: p.area, maskTransform: Matrix3x2::identity(), opacity, ..Default::default() };
                    dc.PushLayer(&q, None);
                };
                for p in b.parts.iter().filter(|p| p.shadow > 0.0 && p.shade[3] > 0.0) {
                    set(p.shadow);
                    let a = p.shade[3] * it.alpha;
                    // Полупрозрачные буквы и обводка вместе дали бы тёмный шов.
                    let whole = p.border > 0.0 && a < SEMI;
                    if whole {
                        layer(p, a);
                    }
                    paint(p.shade, if whole { 1.0 } else { a });
                    if p.border > 0.0 {
                        stroke(p);
                    }
                    fill(p);
                    if whole {
                        dc.PopLayer();
                    }
                }
                set(0.0);
                // Сквозь полупрозрачные буквы обводка просвечивать не должна.
                let glass = |p: &Part| p.border > 0.0 && p.edge[3] > 0.0 && p.fill[3] < SEMI;
                for p in b.parts.iter().filter(|p| p.border > 0.0 && p.edge[3] > 0.0) {
                    if glass(p) {
                        layer(p, it.alpha);
                        paint(p.edge, p.edge[3]);
                        stroke(p);
                        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                        paint(p.fill, p.fill[3]);
                        fill(p);
                        dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                        dc.PopLayer();
                    } else {
                        paint(p.edge, p.edge[3] * it.alpha);
                        stroke(p);
                    }
                }
                for p in b.parts.iter().filter(|p| p.fill[3] > 0.0 && !glass(p)) {
                    paint(p.fill, p.fill[3] * it.alpha);
                    fill(p);
                }
                if it.line.clip.is_some() {
                    dc.SetTransform(&Matrix3x2::identity());
                    dc.PopAxisAlignedClip();
                }
            }
        }
        unsafe { dc.SetTransform(&Matrix3x2::identity()) };
    }

    fn build(&mut self, doc: &Doc, l: &Line, margin: [f32; 3], v: &View) -> Block {
        self.try_build(doc, l, margin, v).unwrap_or_else(|_| Block::new(0.0, 0.0, vec![]))
    }

    fn try_build(&mut self, doc: &Doc, l: &Line, margin: [f32; 3], v: &View) -> Result<Block> {
        let (kx, mut ky) = (v.video.w / doc.size[0], v.video.h / doc.size[1]);
        if l.segs.iter().any(|s| s.draw > 0.0) {
            return self.drawn(doc, l, kx, ky, v.pixel);
        }
        let plain = l.at(0.0, 1.0).0.is_none();
        if plain {
            ky *= v.zoom;
        }
        let (mut text, mut ranges) = (vec![], vec![]);
        for s in &l.segs {
            let from = text.len() as u32;
            text.extend(s.text.encode_utf16());
            ranges.push(DWRITE_TEXT_RANGE { startPosition: from, length: text.len() as u32 - from });
        }
        let first = match l.segs.first() {
            Some(s) if !text.is_empty() => &s.look,
            _ => return Ok(Block::new(0.0, 0.0, vec![])),
        };
        // Разный масштаб по осям получаем растяжением готовых контуров.
        let wide = |k: &Look| if k.sy > 0.0 { (k.sx / k.sy).clamp(0.01, 100.0) } else { 1.0 };
        let rx = wide(first);
        let room = ((v.area.w - (margin[0] + margin[1]) * kx) / rx).max(1.0);
        unsafe {
            let f = self.dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 20.0, &crate::lang::locale())?;
            f.SetTextAlignment(match (l.align - 1) % 3 {
                0 => DWRITE_TEXT_ALIGNMENT_LEADING,
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                _ => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let t = self.dw.CreateTextLayout(&text, &f, room, 1e5)?;
            let t1: IDWriteTextLayout1 = t.cast()?;
            let (mut heights, mut marks) = (vec![], vec![]);
            for (s, &r) in l.segs.iter().zip(&ranges) {
                let k = &s.look;
                let font = self.font(k);
                let size = (k.size * k.sy * ky).clamp(0.1, 5000.0);
                heights.push((size * font.up, size * (1.0 - font.up)));
                if let Some(c) = &font.set {
                    t.SetFontCollection(c, r)?;
                }
                t.SetFontFamilyName(&font.family, r)?;
                t.SetFontWeight(font.weight, r)?;
                t.SetFontStyle(font.style, r)?;
                t.SetFontStretch(font.stretch, r)?;
                t.SetFontSize(size * font.em, r)?;
                t.SetUnderline(k.underline, r)?;
                t.SetStrikethrough(k.strike, r)?;
                if k.spacing != 0.0 {
                    t1.SetCharacterSpacing(0.0, k.spacing * k.sy * ky, 0.0, r)?;
                }
                // Метка делит текст на куски и говорит, к какому виду кусок относится.
                let m: IUnknown = self.d2.CreatePathGeometry()?.cast()?;
                t.SetDrawingEffect(&m, r)?;
                marks.push(m);
            }
            let count = || {
                let mut n = 0;
                let _ = t.GetLineMetrics(None, &mut n);
                n as usize
            };
            if l.wrap == 2 {
                t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            } else if l.wrap != 1 {
                // Строки примерно равной длины: самая узкая ширина с тем же числом строк.
                let n = count();
                if n > 1 {
                    let (mut lo, mut hi) = (room / n as f32 / 2.0, room);
                    for _ in 0..9 {
                        let mid = (lo + hi) / 2.0;
                        t.SetMaxWidth(mid)?;
                        if count() > n { lo = mid } else { hi = mid }
                    }
                    t.SetMaxWidth(hi)?;
                }
            }
            let mut lines = vec![DWRITE_LINE_METRICS::default(); count()];
            let mut n = 0;
            t.GetLineMetrics(Some(&mut lines), &mut n)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            t.GetMetrics(&mut m)?;

            // Высоту строк считаем сами: у DirectWrite она другая.
            let (mut rows, mut from, mut their, mut y) = (vec![], 0, 0.0, 0.0);
            for q in &lines {
                let to = from + q.length - q.newlineLength;
                let inside = ranges.iter().zip(&heights).filter(|(r, _)| from < to && r.startPosition < to && from < r.startPosition + r.length);
                let (mut up, mut down) = inside.fold((0.0f32, 0.0f32), |a, (_, h)| (a.0.max(h.0), a.1.max(h.1)));
                if up + down == 0.0 {
                    let at = ranges.iter().rposition(|r| r.startPosition <= from).unwrap_or(0);
                    (up, down) = (heights[at].0 / 2.0, heights[at].1 / 2.0);
                }
                their += q.height;
                rows.push((their, y + up, up));
                y += up + down;
                from += q.length;
            }

            let pen = ComObject::new(Pen { d2: self.d2.clone(), out: Mutex::new(vec![]) });
            t.Draw(None, &pen.to_interface::<IDWriteTextRenderer>(), 0.0, 0.0)?;
            let (mut parts, mut plate) = (vec![], None);
            let pieces = std::mem::take(&mut *pen.out.lock().unwrap());
            let cover = plain && v.back;
            if (first.boxed || cover) && !pieces.is_empty() {
                let pad = if first.boxed { self.thick(doc, first.border, ky, v.pixel) } else { y / rows.len() as f32 * 0.14 };
                let r = D2D_RECT_F { left: -pad, top: -pad, right: m.width * rx + pad, bottom: y + pad };
                let color = if first.boxed { first.edge } else { [0.0, 0.0, 0.0, 0.65] };
                let shape = self.d2.CreateRectangleGeometry(&r)?.cast()?;
                plate = Some(Part { shape, area: r, fill: color, edge: color, shade: first.shade, border: 0.0, shadow: if first.boxed { first.shadow * ky } else { 0.0 } });
            }
            for (mark, x, base, g) in pieces {
                let Some(k) = marks.iter().position(|m| m.as_raw() as usize == mark).map(|i| &l.segs[i].look) else { continue };
                let row = rows.iter().find(|r| base.1 < r.0).or(rows.last()).map_or((0.0, 0.0), |r| (r.1, r.2));
                // Наклон отсчитывается от верха своей строки.
                let (row, up) = row;
                let m = Matrix3x2 { m11: rx, m12: 0.0, m21: k.shear, m22: 1.0, m31: (x - m.left) * rx + k.shear * (up + base.0), m32: row + base.0 };
                let shape: ID2D1Geometry = self.d2.CreateTransformedGeometry(&g, &m)?.cast()?;
                parts.push(self.part(doc, shape, k, ky, v.pixel));
            }
            if plate.is_some() && first.boxed {
                for p in &mut parts {
                    (p.border, p.shadow) = (0.0, 0.0);
                }
            }
            if let Some(p) = plate {
                parts.insert(0, p);
            }
            Ok(Block::new(m.width * rx, y, parts))
        }
    }

    /// Толщина обводки; без ScaledBorderAndShadow она задана в точках видео.
    fn thick(&self, doc: &Doc, v: f32, ky: f32, pixel: f32) -> f32 {
        v * if doc.scaled { ky } else { pixel }
    }

    fn part(&self, doc: &Doc, shape: ID2D1Geometry, k: &Look, ky: f32, pixel: f32) -> Part {
        let (border, shadow) = (self.thick(doc, k.border, ky, pixel), self.thick(doc, k.shadow, ky, pixel));
        Part {
            area: bounds(&shape, border),
            shape,
            fill: k.fill,
            edge: k.edge,
            shade: k.shade,
            border,
            shadow,
        }
    }

    /// Рисунок вместо текста: подложки и маски надписей.
    fn drawn(&self, doc: &Doc, l: &Line, kx: f32, ky: f32, pixel: f32) -> Result<Block> {
        let (mut parts, mut lo, mut hi) = (vec![], [f32::MAX; 2], [f32::MIN; 2]);
        for s in l.segs.iter().filter(|s| s.draw > 0.0) {
            let (x, y) = (s.draw * s.look.sx * kx, s.draw * s.look.sy * ky);
            let p = |[a, b]: Point| Vector2 { x: a * x, y: b * y };
            let steps = drawing(&s.text);
            for q in &steps {
                let all = match q {
                    Step::Move(p) | Step::Line(p) => [*p; 3],
                    Step::Curve(a, b, c) => [*a, *b, *c],
                };
                for [a, b] in all {
                    lo = [lo[0].min(a * x), lo[1].min(b * y)];
                    hi = [hi[0].max(a * x), hi[1].max(b * y)];
                }
            }
            unsafe {
                let g = self.d2.CreatePathGeometry()?;
                let sink = g.Open()?;
                sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                let mut open = false;
                for q in &steps {
                    match q {
                        Step::Move(a) => {
                            if open {
                                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            }
                            sink.BeginFigure(p(*a), D2D1_FIGURE_BEGIN_FILLED);
                            open = true;
                        }
                        Step::Line(a) if open => sink.AddLine(p(*a)),
                        Step::Curve(a, b, c) if open => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(*a), point2: p(*b), point3: p(*c) }),
                        _ => {}
                    }
                }
                if open {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                sink.Close()?;
                parts.push(self.part(doc, g.cast()?, &s.look, ky, pixel));
            }
        }
        // Размер берём по крайним точкам, но сам рисунок к углу не прижимаем: так делает эталон.
        Ok(Block::new((hi[0] - lo[0]).max(0.0), (hi[1] - lo[1]).max(0.0), parts))
    }

    fn font(&mut self, k: &Look) -> Font {
        let key = (k.font.clone(), k.weight >= 600, k.italic);
        if let Some(f) = self.faces.get(&key) {
            return f.clone();
        }
        let f = [k.font.trim_start_matches('@'), "Arial", "Segoe UI"].iter().find_map(|n| self.find(n, k)).unwrap_or(Font {
            set: None,
            family: "Segoe UI".into(),
            weight: DWRITE_FONT_WEIGHT(k.weight as i32),
            style: DWRITE_FONT_STYLE_NORMAL,
            stretch: DWRITE_FONT_STRETCH_NORMAL,
            em: 0.75,
            up: 0.8,
        });
        // Шрифтов в файле бывает много, но столько сразу не нужно никогда.
        if self.faces.len() >= 64 {
            self.faces.clear();
        }
        self.faces.insert(key, f.clone());
        f
    }

    /// Ищет по имени семейства, полному имени и имени PostScript.
    fn find(&self, name: &str, k: &Look) -> Option<Font> {
        let name = HSTRING::from(name);
        for (set, all) in &self.sets {
            for id in [DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME, DWRITE_FONT_PROPERTY_ID_FULL_NAME, DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME] {
                let p = DWRITE_FONT_PROPERTY { propertyId: id, propertyValue: PCWSTR(name.as_ptr()), localeName: PCWSTR::null() };
                unsafe {
                    let Ok(s) = set.GetMatchingFonts2(&[p]) else { continue };
                    let faces = (0..s.GetFontCount().min(40)).filter_map(|i| s.GetFontFaceReference(i).ok()?.CreateFontFace().ok());
                    let far = |f: &IDWriteFontFace3| (f.GetWeight().0 - k.weight as i32).abs() + if (f.GetStyle() != DWRITE_FONT_STYLE_NORMAL) == k.italic { 0 } else { 2000 };
                    let Some(f) = faces.min_by_key(far) else { continue };
                    let names = f.GetFamilyNames().ok()?;
                    let mut n = vec![0; names.GetStringLength(0).ok()? as usize + 1];
                    names.GetString(0, &mut n).ok()?;
                    let (em, up) = metrics(&f);
                    // Нет жирного начертания: пусть DirectWrite утолщит сам.
                    let bold = k.weight >= 600 && f.GetWeight().0 < 600;
                    return Some(Font {
                        set: all.clone(),
                        family: HSTRING::from_wide(&n[..n.len() - 1]),
                        weight: if bold { DWRITE_FONT_WEIGHT_BOLD } else { f.GetWeight() },
                        style: if k.italic && f.GetStyle() == DWRITE_FONT_STYLE_NORMAL { DWRITE_FONT_STYLE_ITALIC } else { f.GetStyle() },
                        stretch: f.GetStretch(),
                        em,
                        up,
                    });
                }
            }
        }
        None
    }
}

fn bounds(g: &ID2D1Geometry, border: f32) -> D2D_RECT_F {
    let r = unsafe { g.GetBounds(None) }.unwrap_or_default();
    let p = border + 1.0;
    D2D_RECT_F { left: r.left - p, top: r.top - p, right: r.right + p, bottom: r.bottom + p }
}

/// Кегль относительно высоты строки и доля строки над базовой линией, как считает GDI.
fn metrics(f: &IDWriteFontFace3) -> (f32, f32) {
    unsafe {
        let mut m = DWRITE_FONT_METRICS::default();
        IDWriteFontFace::GetMetrics(f, &mut m);
        let (mut up, mut down) = (m.ascent as f32, m.descent as f32);
        let (mut p, mut n, mut ctx, mut ok) = (std::ptr::null_mut(), 0, std::ptr::null_mut(), BOOL(0));
        if f.TryGetFontTable(u32::from_le_bytes(*b"OS/2"), &mut p, &mut n, &mut ctx, &mut ok).is_ok() && ok.as_bool() {
            if n >= 78 && !p.is_null() {
                let b = std::slice::from_raw_parts(p as *const u8, n as usize);
                let (a, d) = (u16::from_be_bytes([b[74], b[75]]) as f32, u16::from_be_bytes([b[76], b[77]]) as f32);
                if a + d > 0.0 {
                    (up, down) = (a, d);
                }
            }
            f.ReleaseFontTable(ctx);
        }
        let h = (up + down).max(1.0);
        (m.designUnitsPerEm as f32 / h, up / h)
    }
}

/// Кусок текста: метка вида, x, (сдвиг от базовой линии, она сама), контур.
type Piece = (usize, f32, (f32, f32), ID2D1Geometry);

/// Собирает контуры букв вместо рисования.
#[implement(IDWriteTextRenderer)]
struct Pen {
    d2: ID2D1Factory,
    out: Mutex<Vec<Piece>>,
}

impl Pen {
    fn bar(&self, mark: Ref<IUnknown>, x: f32, y: f32, w: f32, off: f32, h: f32) -> Result<()> {
        let r = D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h };
        let g = unsafe { self.d2.CreateRectangleGeometry(&r)?.cast()? };
        self.out.lock().unwrap().push((mark.as_ref().map_or(0, |m| m.as_raw() as usize), x, (off, y), g));
        Ok(())
    }
}

impl IDWritePixelSnapping_Impl for Pen_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const std::ffi::c_void) -> Result<BOOL> {
        Ok(true.into())
    }
    fn GetCurrentTransform(&self, _: *const std::ffi::c_void, m: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *m = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const std::ffi::c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Pen_Impl {
    fn DrawGlyphRun(&self, _: *const std::ffi::c_void, x: f32, y: f32, _: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN, _: *const DWRITE_GLYPH_RUN_DESCRIPTION, mark: Ref<IUnknown>) -> Result<()> {
        unsafe {
            let r = &*run;
            let Some(face) = r.fontFace.as_ref() else { return Ok(()) };
            let some = |p: *const f32| (!p.is_null()).then_some(p);
            let g = self.d2.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            let offs = (!r.glyphOffsets.is_null()).then_some(r.glyphOffsets);
            face.GetGlyphRunOutline(r.fontEmSize, r.glyphIndices, some(r.glyphAdvances), offs, r.glyphCount, r.isSideways.as_bool(), r.bidiLevel % 2 == 1, &sink)?;
            sink.Close()?;
            self.out.lock().unwrap().push((mark.as_ref().map_or(0, |m| m.as_raw() as usize), x, (0.0, y), g.cast()?));
        }
        Ok(())
    }
    fn DrawUnderline(&self, _: *const std::ffi::c_void, x: f32, y: f32, u: *const DWRITE_UNDERLINE, mark: Ref<IUnknown>) -> Result<()> {
        let u = unsafe { &*u };
        self.bar(mark, x, y, u.width, u.offset, u.thickness)
    }
    fn DrawStrikethrough(&self, _: *const std::ffi::c_void, x: f32, y: f32, u: *const DWRITE_STRIKETHROUGH, mark: Ref<IUnknown>) -> Result<()> {
        let u = unsafe { &*u };
        self.bar(mark, x, y, u.width, u.offset, u.thickness)
    }
    fn DrawInlineObject(&self, _: *const std::ffi::c_void, _: f32, _: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
}
