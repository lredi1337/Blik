//! Состояние плеера и управление им. Отрисовка лежит в ui.rs.

use crate::assdraw::{Painter, View as SubView};
use crate::ff::{self, Ff};
use crate::fx;
use crate::shell;
use crate::files::{self, Config, Kind, Tags};
use crate::gfx::{Gfx, R};
use crate::gpu::{Decoders, Decoding, Watch};
use crate::image::{self, Gif, Img};
use crate::keys::{self, Do, Keys};
use crate::lang::{self, Label, tr, trf};
use crate::mf::{Ctx, Mf};
use crate::look::{Show, Tone, Tune};
use crate::settings::{self as set, Job, Line, Opts, TABS};
use crate::sound;
use crate::subs::{self, Lines};
use crate::ui::ROW;
use crate::yuv::Yuv;
use crate::{WM_FF, WM_MF, WM_SOUND, WM_WAKE};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix3x2;
use windows::core::PCWSTR;

pub enum Act {
    Minimize,
    Maximize,
    Close,
    Fullscreen(bool),
    Title(String),
    Top(bool),
    Reveal(PathBuf),
    Register,
    Recycle { path: PathBuf, next: Option<PathBuf> },
    /// add: выбранное добавить в очередь, а не открыть.
    OpenDialog { add: bool },
    SaveList,
    SaveSet,
    LoadSet,
    /// Страница с последней версией в браузере.
    Update,
    /// На следующий монитор.
    Screen,
    /// Усыпить компьютер; off: выключить.
    Power { off: bool },
}

enum Msg {
    Img { path: PathBuf, img: Option<Img> },
    List { of: PathBuf, list: Vec<PathBuf> },
    Probe { id: u32, info: Option<ff::Info> },
    Tags { id: u32, tags: Tags },
    Stamp { id: u32, stamp: Option<files::Stamp> },
    /// Чёрные участки: начало и конец.
    Dark { id: u32, list: Vec<(f64, f64)> },
    /// Сведения о следующем треке, который тоже сыграет FFmpeg.
    Ahead { id: u32, path: PathBuf, info: Option<ff::Info> },
    /// Диск с оборванным файлом вернулся; same: файл на нём прежний.
    Back { id: u32, same: bool },
    /// Сведения только для статистики.
    Info { id: u32, info: Option<ff::Info> },
    Shot { ok: bool },
    /// Фрагмент сохранён: куда и на сколько секунд раньше он начался.
    Exact { done: Option<(PathBuf, bool)> },
    Part { done: Option<(PathBuf, f64)> },
    /// Исправленные субтитры записаны в файл.
    SubSaved { id: u32, to: Option<PathBuf> },
    Bars { id: u32, area: ff::Area },
    /// mute: Media Foundation не нашла в файле звука.
    Tracks { id: u32, mute: bool, info: ff::Info, files: Vec<(PathBuf, Label)>, sounds: Vec<(PathBuf, Label)> },
    /// Номер загрузки отсекает ответы отменённых; done: файл прочитан целиком.
    Subs { load: u32, cues: Lines, done: bool },
    /// Кадр для полосы времени: номер места, размер и точки.
    Look { load: u32, key: i32, size: (u32, u32), px: Option<Vec<u8>> },
    /// Шрифты, вложенные в видео.
    Fonts { id: u32, files: Vec<PathBuf> },
}

pub enum Engine {
    None,
    Mf(Mf),
    Ff(Ff),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Id {
    /// Язык на экране первого запуска: номер в lang::ALL.
    Pick(u8),
    Seek,
    Volume,
    Mute,
    Prev,
    Play,
    Next,
    Speed,
    Loop,
    /// Повтор фрагмента.
    Ab,
    /// Пропустить заставку.
    Skip,
    /// Окошко следующей серии: включить сейчас, отменить.
    NextNow,
    NextNo,
    /// Таймер сна.
    Sleep,
    /// Время: щелчок меняет прошедшее на оставшееся.
    Clock,
    Full,
    Crop,
    /// Следующая глава.
    Chapter,
    Tracks,
    More,
    /// Строка меню.
    Row(u16),
    /// Крестик в строке очереди.
    Drop(u16),
    /// Переименовать закладку.
    Pen(u16),
    /// Кнопки в заголовке очереди.
    ListAdd,
    ListFind,
    ListSort,
    ListMix,
    /// Вернуть прежнюю очередь.
    Queue,
    ListSave,
    /// Показать очередь.
    List,
    /// Недавний файл на стартовом экране.
    Recent(u8),
    /// Кнопки «−» и «+» в строке меню: что меняем (settings::SPEED и другие) и в какую сторону.
    Adj(u8, i8),
    /// Окно настроек: строка, стрелки в ней, раздел, крестик.
    Set(u8),
    SetBy(u8, i8),
    Tab(u8),
    Shut,
    /// Пустое место меню: щелчок сквозь него не проходит.
    Blank,
    Back,
    Forward,
    ZoomLabel,
    Rotate,
    Open,
    Min,
    Max,
    Close,
}

pub enum SubSrc {
    File(PathBuf),
    Inner(usize),
}

pub mod after;
mod dark;
pub mod marks;
mod hold;
mod input;
mod loops;
mod menu;
mod panel;
mod queue;
mod series;
mod stats;
mod tracks;
mod tune;
mod view;

/// Строки меню «озвучка и субтитры».
#[derive(Clone, Copy, PartialEq)]
pub enum Item {
    Head(&'static str),
    Audio(usize),
    NoSubs,
    Sub(usize),
    /// Вторая дорожка субтитров.
    Sub2(Option<usize>),
    FindHead,
    /// Найденная реплика.
    Cue(usize),
    /// Недавний файл.
    Recent(usize),
    Mark(usize),
    ListHead,
    /// Файл в очереди.
    File(usize),
    /// Звуковое устройство.
    Device(usize),
    Do(Cmd),
    /// Строка с «−» и «+».
    Step(u8),
}

/// Что сейчас показывает меню.
#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    /// Поиск по репликам.
    Find,
    Tracks,
    /// Короткое меню по правой кнопке.
    Quick,
    Recent,
    /// Очередь: свой плейлист или файлы папки.
    List,
    /// Поиск в очереди.
    Files,
    /// Звуковые устройства.
    Sound,
    Marks,
    /// То, что нужно изредка.
    Tools,
}

/// Команды меню по правой кнопке.
#[derive(Clone, Copy, PartialEq)]
pub enum Cmd {
    Shot,
    Loop,
    Top,
    Reveal,
    Delete,
    Settings,
    Recent,
    Goto,
    Sound,
    Ab,
    Find,
    /// Отметить место, где субтитры идут вовремя, и сохранить поправку в файл.
    SubMark,
    SubSave,
    /// Закладки, вырезка фрагмента и контактный лист.
    Marks,
    AddMark,
    Tools,
    Cut,
    /// То же, но точно по отметкам.
    Exact,
    Sheet,
    /// Отметить заставку и титры сериала.
    Intro,
    Outro,
    /// Вернуть прежнюю очередь.
    Queue,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cursor {
    Arrow,
    Hidden,
    /// Ладонь: фото можно схватить.
    Grab,
    /// Кулачок: фото тянут.
    Grabbing,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Seek,
    Volume,
    Pan(f32, f32),
    /// То же для приближённого видео.
    Lens(f32, f32),
    /// Строку очереди тянут на другое место.
    Row(usize),
}

pub struct Photo {
    path: PathBuf,
    pub bmp: ID2D1Bitmap1,
    /// Размер в файле до поворота.
    pub size: (f32, f32),
    pub orient: u8,
    pub full: bool,
    gif: Option<Gif>,
}

/// Масштаб и сдвиг; сдвиг считается от центра окна, в пикселях экрана.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    pub k: f32,
    pub x: f32,
    pub y: f32,
}

const T_UI: usize = 1;
const T_GIF: usize = 2;
const T_RECOVER: usize = 3;
const T_SUB: usize = 4;
const T_REST: usize = 5;
const T_SHIFT: usize = 6;
const T_FREE: usize = 7;
const T_SOUND: usize = 8;
const T_LOOK: usize = 9;
const T_AB: usize = 10;
const T_SLEEP: usize = 11;
const T_AWAY: usize = 12;
const T_LEAVE: usize = 40;
const T_KEEP: usize = 41;
const T_SKIP: usize = 13;
const T_NEXT: usize = 14;
const T_HOLD: usize = 15;
const T_SHELL: usize = 16;
/// За сколько секунд до паузы таймер сна начинает убавлять звук.
const FADE: f32 = 10.0;
/// Отличает события звука из отдельного файла от событий видео.
const EXT: u32 = 1 << 31;
/// Самый большой кадр над полосой времени, до масштаба экрана.
pub const LOOK: (f32, f32) = (240.0, 150.0);

/// Файлы, которые человек дал к фильму: открыл вместе с ним или бросил на окно.
#[derive(Default)]
struct Own {
    film: PathBuf,
    sound: Option<PathBuf>,
    subs: Vec<PathBuf>,
    /// Что из этого включить, когда дорожки прочитаны. Гаснет, если в меню выбрали другое.
    play: bool,
    show: Option<PathBuf>,
}

/// Кадры над полосой времени.
#[derive(Default)]
pub struct Look {
    /// Место и кадр; None: достать не удалось.
    pub pics: Vec<(i32, Option<ID2D1Bitmap1>)>,
    pub shown: Option<i32>,
    busy: Option<(Instant, ff::Job)>,
    fails: u32,
    off: bool,
}

impl Look {
    /// Сколько памяти занимают кадры на самом деле: размеры у них бывают разные.
    fn bytes(&self) -> usize {
        let size = |b: &ID2D1Bitmap1| unsafe { b.GetPixelSize() };
        self.pics.iter().filter_map(|p| p.1.as_ref()).map(size).map(|s| s.width as usize * s.height as usize * 4).sum()
    }
}

/// Сколько кадров над полосой держим: по числу и по памяти, при крупном масштабе экрана кадры больше.
const LOOKS: usize = 32;
const LOOK_ROOM: usize = 6 << 20;
/// Сколько фото декодируется одновременно и сколько пикселей в соседнем фото про запас:
/// два соседних занимают не больше 32 МБ.
const JOBS: usize = 2;
const NEAR_PX: f64 = 4_194_304.0;
/// Короче трёх минут место не запоминаем и к следующей серии не переходим.
const LONG: f64 = 180.0;
/// Видео не приближено.
const LENS: View = View { k: 1.0, x: 0.0, y: 0.0 };
pub const TITLE_H: f32 = 40.0;
pub const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

pub struct App {
    hwnd: HWND,
    pub g: Gfx,
    pub acts: Vec<Act>,
    pub dirty: bool,
    pub modal: bool,

    pub path: Option<PathBuf>,
    /// Приметы открытого файла: по ним узнаем его, если диск отключат и подключат.
    stamp: Option<files::Stamp>,
    pub list: Vec<PathBuf>,
    /// list собрал человек; иначе это просто файлы папки.
    pub own_list: bool,
    /// Когда пришёл последний файл от другого запуска.
    pub burst: Instant,
    pub kind: Kind,
    id: u32,

    ctx: Option<Ctx>,
    early: Option<std::thread::JoinHandle<SendCtx>>,
    pub engine: Engine,
    pub ready: bool,
    pub playing: bool,
    ended: bool,
    pub has_video: bool,
    pub frame: Option<ID2D1Bitmap1>,
    /// Анимированная картинка в видеодвижке: без панели времени, по кругу.
    pub anim: bool,
    /// Обрезка видео под окно: 0 нет, 1 наполовину, 2 полностью.
    pub crop: u8,
    /// Кадр без вшитых чёрных полос; None: ещё не искали или ищем.
    area: Option<ff::Area>,
    looking: bool,

    info: Option<ff::Info>,
    tracks_asked: bool,
    pub audios: Vec<ff::Track>,
    pub audio: usize,
    /// Дорожка, которую сейчас декодирует сама Media Foundation.
    inner: usize,
    /// Звук из отдельного файла поверх видео в Media Foundation и часы для него.
    ext: Option<Ff>,
    lead: ff::Lead,
    /// Подключённые звуковые устройства, первым идёт «как в Windows».
    pub devices: Vec<sound::Device>,
    /// Устройство, которое уже отдали Media Foundation; None: системное.
    device_now: Option<String>,
    device_watch: Option<sound::Watch>,
    /// Сколько раз меняли устройство, не закрывая файл.
    device_turns: u32,
    /// Media Foundation действительно играет, а не готовится.
    rolling: bool,
    /// Озвучка и субтитры, которые человек сам дал к фильму.
    own: Own,
    pub subs: Vec<(Label, SubSrc)>,
    pub sub: Option<usize>,
    pub cues: Lines,
    /// Картинка с Blu-ray или DVD, что сейчас на экране: место на холсте и сама картинка.
    pub pic: Option<(usize, Vec<(R, ID2D1Bitmap1)>)>,
    /// Вторая дорожка, всегда простым текстом сверху.
    pub sub2: Option<usize>,
    pub cues2: Lines,
    pub sub2_text: String,
    sub2_load: u32,
    sub2_job: ff::Job,
    want_sub2: Option<Label>,
    /// Поиск: что набрали, все реплики и номера подходящих.
    pub find: String,
    /// Буква от клавиши, которой открыли поиск: в запрос она не идёт.
    skip_char: bool,
    /// Продолжаем после повреждённого места.
    holed: bool,
    /// Что ищут в окне настроек.
    pub hunt: String,
    pub profile: u8,
    pub old_queue: bool,
    hold: Option<hold::Hold>,
    shell: Option<shell::Shell>,
    /// Экран показывает HDR; экран, на котором его включили мы.
    hdr: bool,
    hdr_turned: Option<crate::screen::Screen>,
    /// Последняя мультимедийная клавиша: одно нажатие Windows иногда присылает двумя путями.
    remote_at: Option<(bool, Instant)>,
    pub said: Vec<(f64, String)>,
    pub hits: Vec<u32>,
    /// Рисует субтитры ASS; есть, только пока они включены.
    pub painter: Option<Painter>,
    font_job: ff::Job,
    pub look: Look,
    look_load: u32,
    /// До этого времени сложные субтитры не обновляем: видео важнее.
    pub sub_rest: Instant,
    font_files: Vec<PathBuf>,
    fonts_asked: bool,
    pub sub_text: String,
    sub_job: ff::Job,
    sub_load: u32,
    /// Дорожку включил сам плеер: сообщение не нужно.
    quiet: bool,
    /// Период таймера субтитров; ноль, если он не нужен.
    sub_timer: u32,
    /// Окно свёрнуто.
    away: bool,
    /// Перевод кадров ffmpeg в цвета экрана.
    yuv: Option<Yuv>,
    /// На сколько ступеней снизили вывод ffmpeg, потому что компьютер не успевал.
    step: u8,
    /// Свёрнутое окно уже отдало кэши рисования.
    rested: bool,
    /// Выбор человека по названию дорожки: действует и для следующей серии.
    want_audio: Option<Label>,
    /// Нынешний сериал и что для него запомнено.
    series_key: Option<String>,
    pub series: series::Series,
    /// Что можно пропустить, что идёт сейчас и с какого мига, что уже пропустили сами.
    skips: Vec<series::Skip>,
    pub skip_now: Option<(series::Skip, Instant)>,
    skipped: Vec<f64>,
    skip_timer: bool,
    pub coming: Option<series::Coming>,
    /// Some(None): субтитры выключил человек.
    want_sub: Option<Option<Label>>,
    pub opts: Opts,
    pub keys: Keys,
    /// Первый запуск: выбираем язык; какой сейчас подсвечен.
    pub picking: Option<usize>,
    /// Файлы, которые откроются после выбора языка.
    held: Vec<PathBuf>,
    /// Строка в разделе «Язык»: 0 как в Windows.
    pub lang: usize,
    /// Строка клавиш, которая ждёт нажатия, и что вышло в прошлый раз.
    pub grab: Option<usize>,
    pub note: String,
    /// Открытый раздел окна настроек.
    pub settings: Option<u8>,
    /// Статистика поверх картинки и когда её обновляли.
    pub stats: Option<Vec<(&'static str, String)>>,
    stats_at: Instant,
    decoders: Option<Decoders>,
    watch: Watch,
    /// Куда вернуться после сбоя видеокарты или звука: файл, место, шло ли видео.
    back: Option<(PathBuf, f64, bool)>,
    /// Открыто файлов и скольким понадобился ffmpeg: раньше и с этого запуска.
    opened: [(u32, u32); 2],
    by_ff: u32,
    /// Опасное действие ждёт второго щелчка.
    pub sure: Option<Job>,
    /// Недокрученное колесо при листании фото.
    flip: f32,
    /// Набираемое время для перехода; None: окошко закрыто.
    pub ask: Option<String>,
    pub menu: bool,
    pub page: Page,
    /// Меню открыто в этой точке; None: над кнопками справа внизу.
    pub menu_at: Option<(f32, f32)>,
    /// Недавние файлы и пояснения к ним; читаем, только когда их видно.
    pub recent: Vec<(PathBuf, String)>,
    /// Открытое, но ещё не записанное в недавние.
    visited: Vec<PathBuf>,
    /// Сдвиг звука и субтитров в секундах; больше нуля: позже.
    /// Следующий трек, открытый заранее.
    coming_up: Option<(PathBuf, Mf)>,
    /// Приближение видео: во сколько раз и сдвиг в точках экрана.
    pub lens: View,
    /// Когда усыпить компьютер или (true) выключить.
    leaving: Option<(bool, Instant)>,
    /// Из строки запуска: закрыться в конце, скорость первого файла.
    close_after: bool,
    start_rate: Option<usize>,
    dark: Vec<(f64, f64)>,
    dark_job: Option<dark::DarkJob>,
    /// То же для музыки, которую играет FFmpeg.
    coming_ff: Option<(PathBuf, Ff)>,
    /// Закладки этого файла: время и имя, и окошко, где имя набирают.
    pub marks: Vec<(f64, String)>,
    pub naming: Option<marks::Naming>,
    pub shift: [f64; 2],
    /// Во сколько раз растянуты субтитры и первое отмеченное место: время субтитров и видео.
    pub stretch: Option<f64>,
    pub sub_mark: Option<(f64, f64)>,
    /// Поверх всех окон.
    pub top: bool,
    busy_shot: bool,
    pub scroll: usize,
    seek_to: Option<f64>,
    seek_wait: Option<(f64, bool)>,

    pub photo: Option<Photo>,
    loading_full: bool,
    cache: Vec<(PathBuf, Img)>,
    /// Фото, которые декодируются сейчас, и очередь за ними.
    pending: Vec<PathBuf>,
    queue: Vec<(PathBuf, (u32, u32))>,
    fit: bool,
    pub turns: u8,
    /// Кадр отражён слева направо.
    pub mirrored: bool,
    pub view: View,
    pub target: View,

    pub tags: Tags,
    pub art: Option<(ID2D1Bitmap1, ID2D1Bitmap1)>,

    pub volume: f32,
    pub muted: bool,
    pub rate: usize,
    pub looped: bool,
    /// Повтор фрагмента: начало и конец, если он уже отмечен.
    pub ab: Option<(f64, Option<f64>)>,
    /// Играем до конца фрагмента, а не за ним: туда могли перемотать нарочно.
    ab_in: bool,
    /// Вариант таймера сна (settings::SLEEP_MIN) и когда он сработает.
    pub sleep: usize,
    sleep_at: Option<Instant>,
    /// Насколько таймер сна убавил звук; 1: не трогал.
    fade: f32,
    pub full: bool,
    pub maximized: bool,

    pub mouse: (f32, f32),
    raw: (i32, i32),
    pub inside: bool,
    pub hover: Option<Id>,
    /// Плавный отклик кнопок: (кнопка, наведение 0..1, нажатие 0..1).
    pub fx: Vec<(Id, f32, f32)>,
    pub drag: Option<Drag>,
    pub press: Option<Id>,
    press_at: (f32, f32),
    body: bool,
    moved: Instant,
    pub alpha: f32,
    pub last: Instant,
    ticking: bool,
    awake: bool,
    pub toast: Option<(String, Instant)>,
    pub error: Option<String>,

    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

/// Объекты MF не привязаны к потоку, но windows-rs об этом не знает.
struct SendCtx(windows::core::Result<Ctx>);
unsafe impl Send for SendCtx {}

fn spawn(tx: &Sender<Msg>, hwnd: HWND, f: impl FnOnce() -> Msg + Send + 'static) {
    let (tx, hwnd) = (tx.clone(), hwnd.0 as isize);
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = tx.send(f());
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
        CoUninitialize();
    });
}

fn decode(p: PathBuf, fit: (u32, u32)) -> Msg {
    let img = image::load(&p, fit).ok().or_else(|| image::load_mem(&ff::still(&p)?, fit).ok());
    Msg::Img { path: p, img }
}

/// «0,15» или «1,5».
pub fn seconds(v: f64) -> String {
    let s = format!("{v:.2}");
    lang::dec(s.strip_suffix('0').unwrap_or(&s))
}

/// Форматы, в которых распространяют озвучку к фильмам.
fn is_voice(p: &Path) -> bool {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    matches!(ext.as_str(), "mka" | "aac" | "ac3" | "eac3" | "dts" | "dtshd" | "thd" | "flac")
}

fn is_svg(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

impl App {
    pub fn new(hwnd: HWND, w: u32, h: u32, dpi: f32, cfg: &Config, first: Option<&Path>) -> windows::core::Result<App> {
        let (tx, rx) = channel();
        // Устройство D3D создаётся ~200 мс. За это время успеваем прочитать
        // фото или подготовить Media Foundation.
        let (mut pending, mut early) = (vec![], None);
        match first.and_then(|p| Some((p, files::kind(p)?))) {
            Some((p, Kind::Image)) if !is_svg(p) && !files::animated_still(p) => {
                let q = p.to_path_buf();
                pending.push(q.clone());
                spawn(&tx, hwnd, move || decode(q, (w, h)));
            }
            Some((_, Kind::Video | Kind::Audio)) => {
                early = Some(std::thread::spawn(|| unsafe {
                    // Без CoUninitialize: объекты живут дольше этого потока.
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    SendCtx(Ctx::new())
                }));
            }
            _ => {}
        }
        sound::choose(cfg.device.clone());
        let v = View { k: 1.0, x: 0.0, y: 0.0 };
        Ok(App {
            hwnd,
            g: Gfx::new(hwnd, w, h, dpi)?,
            acts: vec![],
            dirty: true,
            modal: false,
            path: None,
            stamp: None,
            list: vec![],
            own_list: false,
            burst: Instant::now(),
            kind: Kind::Image,
            id: 0,
            ctx: None,
            early,
            engine: Engine::None,
            ready: false,
            playing: false,
            ended: false,
            has_video: false,
            frame: None,
            anim: false,
            crop: cfg.opts[set::CROP],
            area: None,
            looking: false,
            info: None,
            tracks_asked: false,
            audios: vec![],
            audio: 0,
            inner: 0,
            ext: None,
            lead: ff::Clock::lead(),
            devices: vec![],
            device_now: None,
            device_watch: cfg.device.as_ref().and_then(|_| sound::Watch::new(hwnd, WM_SOUND)),
            device_turns: 0,
            rolling: false,
            own: Own::default(),
            subs: vec![],
            sub: None,
            cues: Lines::default(),
            pic: None,
            sub2: None,
            cues2: Lines::default(),
            sub2_text: String::new(),
            sub2_load: 0,
            sub2_job: ff::Job::default(),
            want_sub2: None,
            find: String::new(),
            skip_char: false,
            holed: false,
            hdr: false,
            hdr_turned: None,
            hunt: String::new(),
            profile: cfg.profile,
            old_queue: false,
            hold: None,
            shell: None,
            remote_at: None,
            said: vec![],
            hits: vec![],
            painter: None,
            font_job: ff::Job::default(),
            look: Look::default(),
            look_load: 0,
            sub_rest: Instant::now(),
            font_files: vec![],
            fonts_asked: false,
            sub_text: String::new(),
            sub_job: ff::Job::default(),
            sub_load: 0,
            quiet: false,
            sub_timer: 0,
            away: false,
            yuv: None,
            step: 0,
            rested: false,
            want_audio: None,
            series_key: None,
            series: Default::default(),
            skips: vec![],
            skip_now: None,
            skipped: vec![],
            skip_timer: false,
            coming: None,
            want_sub: None,
            opts: cfg.opts,
            keys: cfg.keys,
            picking: None,
            held: vec![],
            lang: lang::ALL.iter().position(|l| l.tag == cfg.lang).map_or(0, |n| n + 1),
            grab: None,
            note: String::new(),
            settings: None,
            stats: None,
            stats_at: Instant::now(),
            decoders: None,
            watch: Watch::default(),
            back: None,
            opened: [cfg.opened, (0, 0)],
            by_ff: 0,
            sure: None,
            flip: 0.0,
            ask: None,
            menu: false,
            page: Page::Tracks,
            menu_at: None,
            recent: vec![],
            visited: vec![],
            coming_up: None,
            coming_ff: None,
            lens: LENS,
            leaving: None,
            close_after: false,
            start_rate: None,
            dark: vec![],
            dark_job: None,
            marks: vec![],
            naming: None,
            shift: [0.0; 2],
            stretch: None,
            sub_mark: None,
            top: false,
            busy_shot: false,
            scroll: 0,
            seek_to: None,
            seek_wait: None,
            photo: None,
            loading_full: false,
            cache: vec![],
            pending,
            queue: vec![],
            fit: true,
            turns: 0,
            mirrored: false,
            view: v,
            target: v,
            tags: Tags::default(),
            art: None,
            volume: cfg.volume,
            muted: false,
            rate: 2,
            looped: false,
            ab: None,
            ab_in: false,
            sleep: 0,
            sleep_at: None,
            fade: 1.0,
            full: false,
            maximized: cfg.max,
            mouse: (-1.0, -1.0),
            raw: (-1, -1),
            inside: false,
            hover: None,
            fx: vec![],
            drag: None,
            press: None,
            press_at: (0.0, 0.0),
            body: false,
            moved: Instant::now(),
            alpha: 1.0,
            last: Instant::now(),
            ticking: false,
            awake: false,
            toast: None,
            error: None,
            tx,
            rx,
        })
    }

    // ---------- открытие ----------

    fn spawn(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        spawn(&self.tx, self.hwnd, f);
    }

    fn drop_engine(&mut self) {
        if matches!(self.engine, Engine::Mf(_)) {
            let _ = self.g.set_video(None);
        }
        self.engine = Engine::None;
        self.ext = None;
        self.frame = None;
        self.yuv = None;
        self.ready = false;
        self.ended = false;
        self.has_video = false;
        self.seek_to = None;
        self.seek_wait = None;
    }

    fn stop(&mut self) {
        self.remember_place();
        self.sub_job.cancel();
        self.sub_load += 1;
        self.set_sub2(None);
        self.pic = None;
        (self.said, self.hits) = (vec![], vec![]);
        self.menu &= self.page != Page::Find;
        self.cues = Lines::default();
        self.drop_fonts();
        self.drop_look();
        self.leave_hdr();
        (self.ask, self.naming) = (None, None);
        // Очередь остаётся открытой: в ней видно, что заиграло.
        self.menu &= self.page == Page::List;
        self.drop_engine();
        self.playing = false;
        self.anim = false;
        self.drag = None;
    }

    fn drop_look(&mut self) {
        if let Some((_, job)) = self.look.busy.take() {
            job.cancel();
        }
        // Ответ отменённого задания уже не примем.
        self.look_load += 1;
        self.look = Look::default();
    }

    /// Мышь ушла с полосы времени: кадры ещё подождут, вдруг вернётся.
    fn drop_look_later(&self) {
        unsafe { SetTimer(Some(self.hwnd), T_LOOK, 15000, None) };
    }

    /// Номер места на полосе под мышью и секунды: соседние точки показывают один кадр.
    fn look_at(&self) -> (i32, f64) {
        let d = self.duration();
        let step = (d / 300.0).max(0.5);
        let n = (self.seek_at(self.mouse.0) / step).round();
        (n as i32, (n * step).min(d))
    }

    /// Готовит кадр для места под мышью. Работает один ffmpeg за раз, после него
    /// берём уже новое место, а пропущенные не нужны.
    fn update_look(&mut self) {
        if self.hover != Some(Id::Seek) || self.drag.is_some() {
            self.look.shown = None;
            return;
        }
        if self.opts[set::PREVIEW] == 0 || !self.has_video || !self.is_media() || self.look.off || self.duration() <= 0.0 {
            return;
        }
        let (key, at) = self.look_at();
        if let Some(p) = self.look.pics.iter().find(|p| p.0 == key) {
            // Не вышло: пусть лучше кадра не будет, чем чужой.
            self.look.shown = p.1.is_some().then_some(key);
            return;
        }
        let Some((i, p)) = self.info.as_ref().filter(|i| i.video && self.look.busy.is_none()).zip(self.path.clone()) else { return };
        let (w, h) = (i.full.0.max(1) as f32, i.full.1.max(1) as f32);
        let k = (LOOK.0 / w).min(LOOK.1 / h) * self.g.dpi / 96.0;
        let size = ((w * k).round().max(2.0) as u32, (h * k).round().max(2.0) as u32);
        // В коротком ролике ключевых кадров мало, а в 4K точный кадр слишком долгий.
        let (load, hdr, exact, job) = (self.look_load, i.hdr, !i.big && self.duration() <= 180.0, ff::Job::default());
        self.look.busy = Some((Instant::now(), job.clone()));
        self.spawn(move || Msg::Look { load, key, size, px: ff::preview(&p, at, size, exact, hdr, &job) });
    }

    fn got_look(&mut self, key: i32, (w, h): (u32, u32), px: Option<Vec<u8>>) {
        self.look.busy = None;
        let pic = px.and_then(|b| self.g.bitmap(w, h, &b).ok());
        self.look.fails = if pic.is_some() { 0 } else { self.look.fails + 1 };
        // Из этого файла кадры не достать, больше не пробуем.
        self.look.off |= self.look.fails >= 3;
        self.look.pics.push((key, pic));
        while self.look.pics.len() > 1 && (self.look.pics.len() > LOOKS || self.look.bytes() > LOOK_ROOM) {
            self.look.pics.remove(0);
        }
        if self.hover == Some(Id::Seek) {
            // Показываем и чуть запоздавший кадр: при быстром движении он уже близко.
            self.look.shown = self.look.pics.last().and_then(|p| p.1.is_some().then_some(key));
        } else {
            // Кадр опоздал: мышь уже ушла.
            self.drop_look_later();
        }
        self.update_look();
        self.dirty = true;
    }

    /// Убирает готовые субтитры и временные файлы шрифтов.
    pub fn drop_fonts(&mut self) {
        self.painter = None;
        self.fonts_asked = false;
        self.font_job.cancel();
        self.font_job = ff::Job::default();
        if !std::mem::take(&mut self.font_files).is_empty() {
            let _ = std::fs::remove_dir_all(font_dir(self.id));
        }
    }

    /// Записывает открытое в недавние файлы.
    fn note_visited(&mut self) {
        let v = std::mem::take(&mut self.visited);
        if !v.is_empty() && self.opts[set::RECENT] == 1 {
            files::add_recent(&v);
            shell::update_jumps();
        }
    }

    pub fn load_recent(&mut self) {
        self.note_visited();
        self.recent = if self.opts[set::RECENT] == 1 { files::recent() } else { vec![] };
        self.old_queue = self.opts[set::RECENT] == 1 && files::has_queue();
        self.dirty = true;
    }

    fn open_recent(&mut self, n: usize) {
        let Some((p, _)) = self.recent.get(n).cloned() else { return };
        match files::trouble(&p) {
            Some(t) if t.away => return self.say(&t.why),
            _ if files::there(&p) => return self.open(&p),
            _ => {}
        }
        files::drop_recent(&p);
        self.load_recent();
        self.say(&trf("gone", &[&p.file_name().unwrap_or_default().to_string_lossy()]));
    }

    /// Возвращает предыдущий файл; второе нажатие снова меняет их местами.
    fn open_last(&mut self) {
        if self.opts[set::RECENT] == 0 {
            return self.say(tr("recent_off"));
        }
        self.load_recent();
        let last = self.recent.iter().map(|r| &r.0).find(|p| Some(*p) != self.path.as_ref() && files::there(p)).cloned();
        match last {
            Some(p) => self.open(&p),
            None => self.say(tr("recent_none")),
        }
    }

    /// При запуске ждёт первое фото, но недолго: большое появится чуть позже окна.
    pub fn wait_photo(&mut self) {
        let start = Instant::now();
        while self.path.is_some() && self.kind == Kind::Image && !self.anim && self.photo.is_none() && self.error.is_none() && start.elapsed().as_millis() < 250 {
            std::thread::sleep(std::time::Duration::from_millis(3));
            self.wake();
        }
    }

    /// Файл от второго запуска; тот же самый заново не начинаем.
    pub fn receive(&mut self, mut v: Vec<PathBuf>) {
        // Проводник на выделенные файлы запускает плеер много раз подряд: это одна очередь.
        let burst = self.burst.elapsed().as_millis() < 700;
        self.burst = Instant::now();
        if self.picking.is_some() {
            // Язык ещё выбирают: собираем всё, что выделили в Проводнике.
            if !burst {
                self.held.clear();
            }
            self.held.append(&mut v);
            return files::sort(&mut self.held);
        }
        if v.len() != 1 {
            return self.open_many(v);
        }
        let p = v.remove(0);
        if self.path.as_ref() == Some(&p) && self.error.is_none() {
            return;
        }
        if burst && self.path.is_some() && files::kind(&p).is_some() {
            if !self.own_list {
                self.list = self.path.iter().cloned().collect();
            }
            self.append(vec![p]);
            return files::sort(&mut self.list);
        }
        self.open_many(vec![p]);
    }

    /// Открывает файл, а если их несколько или это плейлист, то составляет очередь.
    pub fn open_many(&mut self, mut v: Vec<PathBuf>) {
        if self.picking.is_some() {
            self.held = v;
            return;
        }
        if v.len() == 1 && !files::is_playlist(&v[0]) {
            return self.open(&v[0]);
        }
        // Фильм и отдельная озвучка к нему, брошенные вместе.
        let films: Vec<usize> = (0..v.len()).filter(|i| files::kind(&v[*i]) == Some(Kind::Video)).collect();
        if let [n] = films[..]
            && v.iter().enumerate().all(|(i, p)| i == n || is_voice(p) || subs::is_subs(p))
        {
            let film = v.remove(n);
            let sound = v.iter().find(|p| is_voice(p)).cloned();
            let subs: Vec<_> = v.into_iter().filter(|p| subs::is_subs(p)).collect();
            let deaf = sound.is_some() && !ff::available();
            self.own = Own { film: film.clone(), play: sound.is_some(), sound, show: subs.first().cloned(), subs };
            self.open(&film);
            if deaf {
                self.say(tr("need_ff"));
            }
            return;
        }
        let (v, full) = files::gather(v, &[]);
        let Some(first) = v.first().cloned() else { return self.say(tr("no_media_here")) };
        let n = v.len();
        self.keep_queue();
        (self.list, self.own_list) = (v, true);
        self.open(&first);
        self.say(&trf(if full { "queued_full" } else { "queued" }, &[&n]));
    }

    /// Добавляет в конец очереди.
    pub fn append(&mut self, v: Vec<PathBuf>) {
        if self.path.is_none() {
            return self.open_many(v);
        }
        let (v, full) = files::gather(v, &self.list);
        if v.is_empty() {
            return self.say(&if full { trf("all_full", &[&self.list.len()]) } else { tr("all_there").into() });
        }
        self.own_list = true;
        self.say(&trf(if full { "added_full" } else { "added" }, &[&v.len()]));
        self.list.extend(v);
        self.dirty = true;
    }

    /// Убирает файл из очереди; сам файл на диске остаётся.
    fn drop_row(&mut self, n: usize) {
        if n < self.list.len() && self.list.len() > 1 {
            let gone = self.list.remove(n);
            self.own_list = true;
            if self.path.as_ref() == Some(&gone) {
                let next = self.list[n.min(self.list.len() - 1)].clone();
                self.visit(&next, false);
            }
            if self.page == Page::Files {
                let at = self.scroll;
                self.search_list();
                self.scroll = at;
            }
            let max = self.items().len().saturating_sub(self.rows_fit());
            self.scroll = self.scroll.min(max);
            self.hover = self.hit(self.mouse.0, self.mouse.1);
            self.dirty = true;
        }
    }

    /// Место в очереди, куда встанет строка, если её отпустить сейчас.
    pub fn slot(&self) -> usize {
        let y = self.mouse.1 - self.menu_rect().y - 6.0;
        ((y / ROW).round() as i32 + self.scroll as i32 - 1).clamp(0, self.list.len() as i32) as usize
    }

    fn move_row(&mut self, from: usize) {
        let to = self.slot();
        let to = if to > from { to - 1 } else { to };
        if to != from && from < self.list.len() {
            let p = self.list.remove(from);
            self.list.insert(to, p);
            self.own_list = true;
        }
    }

    pub fn save_list(&mut self, to: &Path) {
        let ok = files::save_playlist(to, &self.list);
        self.say(if ok { tr("list_saved") } else { tr("list_unsaved") });
    }

    /// Файлы бросили на окно.
    pub fn dropped(&mut self, mut v: Vec<PathBuf>) {
        if self.picking.is_some() {
            self.held = v;
            return;
        }
        let film = self.kind == Kind::Video && self.is_media() && !self.anim;
        // Субтитры в очередь не ставят: они всегда к нынешнему фильму.
        if self.menu && self.page == Page::List && !(film && v.iter().all(|p| subs::is_subs(p))) {
            return self.append(v);
        }
        if v.len() > 1 {
            if film && v.iter().all(|p| is_voice(p) || subs::is_subs(p)) {
                return v.iter().for_each(|p| self.dropped_one(p));
            }
            return self.open_many(v);
        }
        if let Some(p) = v.pop() {
            if files::is_playlist(&p) {
                return self.open_many(vec![p]);
            }
            self.dropped_one(&p);
        }
    }

    fn dropped_one(&mut self, p: &Path) {
        if self.kind == Kind::Video && (self.has_video || !self.ready) && !self.anim && self.is_media() && self.is_sound_for(p) {
            return self.add_sound(p.into());
        }
        self.open(p);
    }

    /// Озвучка это или просто музыка: MP3 и похожее берём, только если имя как у видео.
    fn is_sound_for(&self, p: &Path) -> bool {
        let same = || self.path.as_ref().is_some_and(|v| subs::beside(v, |p| files::kind(p) == Some(Kind::Audio)).iter().any(|s| s.0 == p));
        is_voice(p) || (files::kind(p) == Some(Kind::Audio) && same())
    }

    fn add_sound(&mut self, p: PathBuf) {
        if !ff::available() {
            return self.say(tr("need_ff"));
        }
        self.quiet = false;
        let own = self.own_files();
        (own.sound, own.play) = (Some(p), true);
        if self.info.is_some() {
            let n = self.own_track();
            self.set_audio(n.unwrap_or(0));
        } // Иначе дорожки ещё читаются, и включит её got_tracks.
    }

    /// Файлы, данные к нынешнему фильму.
    fn own_files(&mut self) -> &mut Own {
        let film = self.path.clone().unwrap_or_default();
        if self.own.film != film {
            self.own = Own { film, ..Own::default() };
        }
        &mut self.own
    }

    /// Номер субтитров из этого файла; если их ещё нет в списке, добавляет.
    fn own_sub(&mut self, p: PathBuf) -> usize {
        let at = self.subs.iter().position(|s| matches!(&s.1, SubSrc::File(f) if *f == p));
        at.unwrap_or_else(|| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.subs.push((Label::named(name), SubSrc::File(p)));
            self.subs.len() - 1
        })
    }

    /// Номер дорожки из файла, который перетащили к этому видео.
    fn own_track(&mut self) -> Option<usize> {
        let p = self.own_files().sound.clone().filter(|_| ff::available())?;
        if let Some(n) = self.audios.iter().position(|a| a.file.as_ref() == Some(&p)) {
            return Some(n);
        }
        let label = Label::named(p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        self.audios.push(ff::Track { file: Some(p), label, ..ff::Track::default() });
        Some(self.audios.len() - 1)
    }

    pub fn open(&mut self, p: &Path) {
        self.visit(p, true);
    }

    /// chosen: файл выбрал человек, а не листание или переход к следующему.
    fn visit(&mut self, p: &Path, chosen: bool) {
        let mut p = p.to_path_buf();
        // Файл знакомого вида папкой не бывает: диск лишний раз не спрашиваем.
        if files::kind(&p).is_none() && files::is_folder(&p) {
            match files::siblings(&p.join("_")).into_iter().next() {
                Some(f) => p = f,
                None => return self.say(tr("folder_none")),
            }
        }
        if subs::is_subs(&p) && self.kind == Kind::Video && self.is_media() {
            // Файл субтитров бросили на идущее видео.
            let own = self.own_files();
            if !own.subs.contains(&p) {
                own.subs.push(p.clone());
            }
            own.show = Some(p.clone());
            let n = self.own_sub(p);
            self.quiet = false;
            return self.set_sub(Some(n));
        }
        self.stop();
        if self.coming_up.as_ref().is_some_and(|c| c.0 != p) {
            self.coming_up = None;
        }
        if self.coming_ff.as_ref().is_some_and(|c| c.0 != p) {
            self.coming_ff = None;
        }
        self.watch = Watch::default();
        self.id += 1;
        // Когда всё открылось и успокоилось, отдаём лишнее системе.
        unsafe { SetTimer(Some(self.hwnd), T_REST, 3000, None) };
        (self.info, self.tracks_asked, self.audio, self.sub) = (None, false, 0, None);
        self.audios.clear();
        self.subs.clear();
        (self.area, self.looking) = (None, false);
        (self.lens, self.dark, self.dark_job, self.leaving) = (LENS, vec![], None, None);
        (self.turns, self.mirrored) = (0, false);
        (self.error, self.holed) = (None, false);
        if self.path.as_ref() != Some(&p) {
            self.ab = None;
            self.stamp = None;
        }
        // Сдвиг обычно свой у каждого файла, но у серий одного сериала одинаковый.
        if !self.path.as_ref().is_some_and(|old| *old == p || files::is_next_episode(old, &p)) {
            (self.shift, self.stretch) = ([0.0; 2], None);
        }
        self.sub_mark = None;
        self.marks = if files::kind(&p) == Some(Kind::Image) { vec![] } else { files::marks(&p) };
        if let Some(h) = self.hold.take() {
            self.rate = h.rate();
        }
        if !self.list.contains(&p) {
            self.keep_queue();
        }
        self.recall_series(&p);
        if let Some(r) = self.start_rate.take() {
            self.rate = r;
        }
        // Место в фильме и очередь пишем и по ходу дела: сбой не должен их унести.
        unsafe { SetTimer(Some(self.hwnd), T_KEEP, 60000, None) };
        self.path = Some(p.clone());
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.acts.push(Act::Title(format!("{name} — Blik")));
        if !self.list.contains(&p) {
            (self.list, self.own_list) = (vec![p.clone()], false);
            let of = p.clone();
            self.spawn(move || Msg::List { list: files::siblings(&of), of });
        }
        self.kind = files::kind(&p).unwrap_or(Kind::Video);
        let (id, q) = (self.id, p.clone());
        self.spawn(move || Msg::Stamp { id, stamp: files::stamp(&q) });
        // Листание фото и треки альбома список не забивают, а серии нужны.
        if chosen || self.kind == Kind::Video {
            self.visited.retain(|v| *v != p);
            self.visited.push(p.clone());
        }
        self.moved = Instant::now();
        self.dirty = true;
        if self.kind == Kind::Image {
            if files::animated_still(&p) && ff::available() {
                self.photo = None;
                self.anim = true;
                self.probe();
            } else {
                self.open_photo(p);
            }
        } else {
            self.photo = None;
            self.cache.clear();
            self.open_media(p);
        }
        self.keep_awake();
        self.tick();
    }

    fn open_media(&mut self, p: PathBuf) {
        self.opened[1].0 += 1;
        self.playing = true;
        self.fade = 1.0;
        self.arm_ab();
        self.tags = Tags::default();
        self.art = None;
        fx::fresh();
        self.refx();
        let id = self.id;
        let audio = self.kind == Kind::Audio;
        if audio {
            let q = p.clone();
            self.spawn(move || Msg::Tags { id, tags: files::tags(&q) });
        }
        // Сырой DTS Windows принимает за MP3 и играет шум.
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "dts" | "dtshd" | "thd") {
            return self.fallback();
        }
        (self.device_now, self.device_turns) = (sound::mine_id(), 0);
        if let Some((q, m)) = self.coming_up.take()
            && q == p
            && m.id == id
            && m.going()
        {
            // Трек уже звучит: только показываем его.
            m.set_volume(self.gain());
            m.play();
            self.engine = Engine::Mf(m);
            return self.mf_event(id, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0);
        }
        if let Some((q, mut f)) = self.coming_ff.take()
            && q == p
            && f.id == id
            && f.going()
        {
            let i = f.info.clone();
            f.set_volume(self.gain());
            self.by_ff = id;
            self.opened[1].1 += 1;
            self.has_video = false;
            return self.ff_open(f, i);
        }
        self.open_mf(p, true);
    }

    /// own: своим движком; если он не справится, повторим готовым.
    fn open_mf(&mut self, p: PathBuf, own: bool) {
        let (id, audio, show) = (self.id, self.kind == Kind::Audio, self.show_now());
        let r = (|| {
            if self.ctx.is_none() {
                let early = self.early.take().and_then(|j| j.join().ok());
                self.ctx = Some(early.map_or_else(Ctx::new, |c| c.0)?);
            }
            Mf::open(self.ctx.as_mut().unwrap(), &self.g.d3d, self.hwnd, WM_MF, id, &p, own, audio, self.shift[0], self.device_now.as_deref(), self.opts[set::QUALITY] == set::ECO, show)
        })();
        match r {
            Ok(m) => {
                m.set_volume(self.gain());
                m.set_rate(SPEEDS[self.rate]);
                m.play();
                self.engine = Engine::Mf(m);
            }
            Err(_) if own => self.open_mf(p, false),
            Err(_) => self.fallback(),
        }
    }

    /// Windows файл не открыла: пробуем ffmpeg.
    fn fallback(&mut self) {
        self.keep_place();
        self.drop_engine();
        if let Some(t) = self.path.as_ref().and_then(|p| files::trouble(p)) {
            return self.fail_with(t);
        }
        if !ff::available() {
            return self.fail(tr("e_format"));
        }
        self.probe();
    }

    fn probe(&mut self) {
        let (id, p) = (self.id, self.path.clone().unwrap());
        self.spawn(move || Msg::Probe { id, info: ff::probe(&p) });
    }

    /// Файл не открылся: называем причину точнее, если она видна.
    fn fail_file(&mut self, id: &'static str) {
        let Some(p) = self.path.clone() else { return };
        let odd = id == "e_image" && !files::plain_photo(&p) && !ff::available();
        match files::trouble(&p) {
            Some(t) => self.fail_with(t),
            None => self.fail(tr(if odd { "e_image_ff" } else { id })),
        }
    }

    fn fail_with(&mut self, t: files::Trouble) {
        if t.away && self.back.as_ref().is_none_or(|b| Some(&b.0) != self.path.as_ref()) {
            // Диск отключили, пока файл открывался: ждём его, как и оборванный.
            self.back = self.path.clone().map(|p| (p, 0.0, true));
        }
        self.fail(&t.why);
    }

    /// Файл кончился раньше времени, потому что его больше не прочесть: отключили диск или сеть.
    /// Говорим причину и запоминаем место, а не переходим к следующему.
    fn torn(&mut self) -> bool {
        let (t, d) = (self.pos(), self.duration());
        if d > 0.0 && d - t < (d * 0.01).max(2.0) {
            return false;
        }
        let Some(t) = self.path.as_ref().and_then(|p| files::trouble(p)) else { return false };
        self.keep_place();
        if self.back.is_none() {
            self.back = self.path.clone().map(|p| (p, 0.0, true));
        }
        self.drop_engine();
        self.fail(&t.why);
        true
    }

    /// Файл оборвался на середине и ждёт, пока его снова можно будет прочесть.
    fn cut_off(&self) -> bool {
        self.error.is_some() && self.back.as_ref().is_some_and(|b| Some(&b.0) == self.path.as_ref())
    }

    /// Продолжает оборванный файл с того же места.
    fn retry(&mut self) {
        let Some(p) = self.path.clone() else { return };
        let q = p.clone();
        let now = files::quick(files::WAIT, move || files::stamp(&q)).flatten();
        if let Some(b) = self.back.as_mut().filter(|_| now.is_some() && now != self.stamp && self.stamp.is_some()) {
            // На этом пути уже другой файл: прежнее место к нему не относится.
            b.1 = -1.0;
        }
        self.visit(&p, false);
    }

    /// Подключили диск: если ждали его, играем дальше. Но только тот же файл: у другого диска
    /// может оказаться та же буква, а на нём чужое видео с тем же именем.
    pub fn drive_came(&mut self) {
        let (true, Some(p), id, old) = (self.cut_off(), self.path.clone(), self.id, self.stamp) else { return };
        self.spawn(move || {
            // Сообщение приходит чуть раньше, чем с диска можно читать.
            let now = (0..10).find_map(|i| {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(300));
                }
                files::stamp(&p)
            });
            // Приметы не успели узнать: файл не начинали, решит человек.
            Msg::Back { id: if now.is_some() && old.is_some() { id } else { 0 }, same: now == old }
        });
    }

    /// Windows бросила файл на повреждённом месте; FFmpeg такие места обычно проходит.
    /// true: он продолжит.
    fn pass_hole(&mut self) -> bool {
        let Engine::Mf(m) = &self.engine else { return false };
        let (t, d) = (self.pos(), self.duration());
        if !m.has_video() || self.by_ff == self.id || self.ab.is_some() || d - t < (d * 0.01).max(2.0) || !ff::available() {
            return false;
        }
        self.drop_engine();
        self.back = self.path.clone().map(|p| (p, t + 0.2, true));
        self.holed = true;
        self.probe();
        true
    }

    /// Компьютер засыпает.
    pub fn doze(&mut self) {
        if self.playing && self.is_media() && !self.anim {
            self.toggle();
        }
        self.remember_place();
    }

    fn fail(&mut self, s: &str) {
        self.playing = false;
        self.photo = None;
        self.error = Some(s.into());
        self.dirty = true;
        self.keep_awake();
    }

    fn request(&mut self, p: PathBuf, fit: (u32, u32)) {
        if self.pending.contains(&p) {
            return;
        }
        self.queue.retain(|q| q.0 != p);
        self.queue.push((p, fit));
        self.pump();
    }

    fn near(&self) -> Vec<PathBuf> {
        [1, -1].iter().filter_map(|d| self.neighbor(*d)).collect()
    }

    /// Нужны ли соседние фото: за время загрузки их могли отключить в настройках.
    fn wants_near(&self) -> bool {
        self.kind == Kind::Image && self.opts[set::PRELOAD] == 1
    }

    /// Запускает ожидающие фото: открытое первым, пролистанные выбрасываем.
    fn pump(&mut self) {
        let near = if self.wants_near() { self.near() } else { vec![] };
        let now = self.path.clone().filter(|_| self.kind == Kind::Image);
        self.queue.retain(|q| Some(&q.0) == now.as_ref() || near.contains(&q.0));
        self.queue.sort_by_key(|q| Some(&q.0) != now.as_ref());
        while self.pending.len() < JOBS && !self.queue.is_empty() {
            let (p, fit) = self.queue.remove(0);
            self.pending.push(p.clone());
            self.spawn(move || decode(p, fit));
        }
    }

    fn open_photo(&mut self, p: PathBuf) {
        self.loading_full = false;
        if is_svg(&p) {
            let side = unsafe { GetSystemMetrics(SM_CXSCREEN).max(GetSystemMetrics(SM_CYSCREEN)).max(1280) } as f32;
            let r = std::fs::read(&p).ok().and_then(|b| self.g.svg(&b, side).ok());
            match r {
                Some((bmp, w, h)) => self.set_photo(Photo { path: p, bmp, size: (w as f32, h as f32), orient: 1, full: true, gif: None }),
                None => self.fail_file("e_svg"),
            }
        } else if let Some(i) = self.cache.iter().position(|c| c.0 == p) {
            let (_, img) = self.cache.remove(i);
            self.show_img(p, img);
        } else {
            // Старое фото остаётся на экране, пока не готово новое.
            self.request(p, (self.g.w, self.g.h));
        }
    }

    fn show_img(&mut self, p: PathBuf, img: Img) {
        let Ok(bmp) = self.g.bitmap(img.w, img.h, &img.data) else { return self.fail(tr("e_vram")) };
        if self.loading_full
            && let Some(ph) = self.photo.as_mut().filter(|x| x.path == p)
        {
            (ph.bmp, ph.full) = (bmp, img.is_full());
            self.loading_full = false;
            self.dirty = true;
            // Прежнюю текстуру драйвер придерживает: попросим отдать, когда всё успокоится.
            unsafe { SetTimer(Some(self.hwnd), T_REST, 1000, None) };
            // Пока фото читалось, могли приблизить ещё.
            return self.need_full();
        }
        let size = (img.ow as f32, img.oh as f32);
        let mut ph = Photo { path: p, bmp, size, orient: img.orient, full: img.is_full(), gif: None };
        if img.animated
            && let Ok(mut g) = Gif::open(&ph.path)
            && let Ok(ms) = g.step()
            && let Ok(b) = self.g.bitmap(g.w, g.h, &g.canvas)
        {
            ph.bmp = b;
            ph.size = (g.w as f32, g.h as f32);
            ph.full = true;
            ph.gif = Some(g);
            unsafe { SetTimer(Some(self.hwnd), T_GIF, ms, None) };
        }
        self.set_photo(ph);
    }

    fn set_photo(&mut self, p: Photo) {
        self.photo = Some(p);
        (self.turns, self.mirrored) = (0, false);
        self.fit = true;
        self.view = self.fit_view();
        self.target = self.view;
        self.need_full();
        self.dirty = true;
        self.preload();
    }

    /// Соседние фото декодируются заранее, поэтому листание мгновенное.
    fn preload(&mut self) {
        let near = self.near();
        let (w, h) = (self.g.w, self.g.h);
        let k = (NEAR_PX / (w as f64 * h as f64)).sqrt().min(1.0);
        let fit = ((w as f64 * k) as u32, (h as f64 * k) as u32);
        if self.opts[set::PRELOAD] == 0 {
            return self.cache.clear();
        }
        self.cache.retain(|c| near.contains(&c.0));
        for p in near {
            if files::kind(&p) == Some(Kind::Image) && !is_svg(&p) && !files::animated_still(&p) && !self.cache.iter().any(|c| c.0 == p) {
                self.request(p, fit);
            }
        }
    }

    fn neighbor(&self, d: i32) -> Option<PathBuf> {
        let i = self.list.iter().position(|p| Some(p) == self.path.as_ref())? as i32;
        let n = self.list.len() as i32;
        (n > 1).then(|| self.list[(i + d).rem_euclid(n) as usize].clone())
    }

    fn go(&mut self, d: i32) {
        if let Some(p) = self.neighbor(d) {
            self.visit(&p, false);
        }
    }

    pub fn wake(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Img { path, img } => {
                    self.pending.retain(|p| *p != path);
                    let current = self.kind == Kind::Image && self.path.as_ref() == Some(&path);
                    match img {
                        Some(i) if current => self.show_img(path, i),
                        Some(i) => {
                            if self.wants_near() && self.near().contains(&path) {
                                if i.data.len() as f64 <= NEAR_PX * 4.04 {
                                    self.cache.push((path, i));
                                } else {
                                    // Дочитался оригинал уже пролистанного фото: берём копию поменьше.
                                    self.preload();
                                }
                            }
                        }
                        None if current && self.loading_full => self.loading_full = false,
                        None if current => self.fail_file("e_image"),
                        None => {}
                    }
                    self.pump();
                }
                Msg::List { of, list } => {
                    if self.path.as_ref() == Some(&of) && !list.is_empty() && !self.own_list {
                        self.list = list;
                        if self.photo.is_some() {
                            self.preload();
                        }
                        self.dirty = true;
                    }
                }
                Msg::Probe { id, info } if id == self.id => match info {
                    Some(i) => {
                        if i.video && self.path.as_ref().and_then(|p| files::kind(p)) == Some(Kind::Video) {
                            // Windows увидела только звук, но это всё-таки видео.
                            self.kind = Kind::Video;
                        }
                        let at = self.place();
                        self.start_ff(i, at.unwrap_or(0.0));
                        if std::mem::take(&mut self.holed) {
                            self.say(tr("hole"));
                        } else {
                            self.say_place(at);
                        }
                    }
                    None => self.fail_file("e_open"),
                },
                Msg::Ahead { id, path, info: Some(i) } if id == self.id && !i.video && i.audio && !self.looped => {
                    if let Engine::Ff(f) = &self.engine
                        && !f.ended
                    {
                        self.coming_ff = f.follow(id + 1, &path, i).map(|f| (path, f));
                    }
                }
                Msg::Dark { id, list } if id == self.id => {
                    self.dark = list;
                    self.arm_skip();
                }
                Msg::Bars { id, area } if id == self.id => {
                    self.area = Some(area);
                    self.layout_video();
                    if self.crop > 0 && !self.can_crop() {
                        self.say(tr("no_bars"));
                    }
                    self.dirty = true;
                }
                Msg::Shot { ok } => {
                    self.busy_shot = false;
                    self.say(if ok { tr("shot_ok") } else { tr("shot_bad") });
                }
                Msg::Part { done } => self.part_saved(done),
                Msg::Exact { done } => self.exact_saved(done),
                Msg::SubSaved { id, to } => self.sub_saved(id, to),
                Msg::Stamp { id, stamp } if id == self.id && stamp.is_some() => {
                    self.stamp = stamp;
                    self.update_stats();
                }
                Msg::Back { id, same } if id == self.id && self.cut_off() => {
                    if same {
                        self.retry();
                    } else {
                        self.error = Some(tr("e_other").into());
                        self.dirty = true;
                    }
                }
                Msg::Info { id, info } if id == self.id => {
                    self.info = self.info.take().or(info);
                    self.update_stats();
                }
                Msg::Tracks { id, mute, info, files, sounds } if id == self.id => {
                    if mute && info.audio && matches!(self.engine, Engine::Mf(_)) {
                        // Звук есть, но Windows не знает его кодек (DTS, AC3...).
                        let at = self.place();
                        self.start_ff(info.clone(), at.unwrap_or(0.0));
                        self.say_place(at);
                    }
                    self.got_tracks(info, files, sounds);
                }
                Msg::Fonts { id, files } if id == self.id && !files.is_empty() => {
                    if let Some(p) = &mut self.painter {
                        p.add_fonts(&files);
                    }
                    self.font_files = files;
                    self.dirty = true;
                }
                Msg::Look { load, key, size, px } if load == self.look_load => self.got_look(key, size, px),
                // Файл уже сменили.
                Msg::Fonts { files, .. } => {
                    if let Some(d) = files.first().and_then(|f| f.parent()) {
                        let _ = std::fs::remove_dir_all(d);
                    }
                }
                Msg::Subs { load, cues, done } if load == self.sub_load => {
                    let empty = cues.is_empty();
                    if !empty {
                        self.cues = cues;
                        // Панель могла уже скрыться, и таймер субтитров ещё не запущен.
                        self.dirty = true;
                        self.tick();
                    }
                    if done && empty {
                        self.sub = None;
                        self.say(tr("e_sub"));
                    } else if done && !self.quiet {
                        let s = self.sub.and_then(|n| self.subs.get(n)).map(|s| trf("sub_is", &[&s.0]));
                        self.say(&s.unwrap_or_default());
                    }
                }
                Msg::Subs { load, cues, done } if load == self.sub2_load | SECOND => {
                    if !cues.is_empty() {
                        self.cues2 = cues;
                        self.dirty = true;
                        self.tick();
                    } else if done {
                        self.sub2 = None;
                        self.say(tr("e_sub"));
                    }
                }
                Msg::Tags { id, tags } if id == self.id => {
                    if let Some((w, h, px)) = &tags.art {
                        let small = files::tiny(*w, *h, px);
                        self.art = self.g.bitmap(*w, *h, px).ok().zip(self.g.bitmap(12, 12, &small).ok());
                    }
                    self.tags = Tags { art: None, ..tags };
                    self.refx();
                    self.arm_shell();
                    self.dirty = true;
                }
                _ => {}
            }
        }
    }

    /// Подбирает размер и частоту вывода ffmpeg.
    fn fit_ff(&mut self, i: &mut ff::Info) {
        let mut m = MONITORINFOEXW::default();
        m.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut d = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m as *mut _ as _);
            let _ = EnumDisplaySettingsW(PCWSTR(m.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut d);
        }
        let (w, h) = (d.dmPelsWidth, d.dmPelsHeight);
        i.set_fields(self.opts[set::FIELDS]);
        match (self.opts[set::QUALITY], self.step) {
            (set::ORIGINAL, _) => i.limit(ff::ALL, 240.0),
            // Больше, чем показывает экран, готовить незачем.
            (1, 0) => i.limit((w.max(h).max(1920), w.min(h).max(1080)), d.dmDisplayFrequency.clamp(60, 240) as f64),
            (1, 1) => i.limit((1920, 1080), 60.0),
            _ => i.limit((1280, 720), 30.0),
        }
        self.yuv = None;
        let look = Tune::new(&self.opts);
        if i.yuv || !look.plain() && !self.anim {
            self.yuv = Yuv::new(&self.g, i.w, i.h, i.yuv, i.hd, i.tone, look).ok();
            i.yuv &= self.yuv.is_some();
        }
    }

    /// Передаёт движкам настройки звука.
    fn refx(&self) {
        let o = &self.opts;
        sound::set_alone(o[set::ALONE] == 1);
        fx::put(fx::Set {
            eq: set::curve(o).map(set::eq_db),
            even: o[set::EVEN] == 1,
            gain: self.tags.gain,
            night: o[set::NIGHT] == 1,
            voice: o[set::VOICE],
            ways: [fx::Ways::Stereo, fx::Ways::Left, fx::Ways::Right, fx::Ways::Mono, fx::Ways::Swap][o[set::WAYS] as usize],
        });
    }

    fn show_now(&self) -> Show {
        Show { tune: Tune::new(&self.opts), scale: self.opts[set::SCALE], fields: self.opts[set::FIELDS], hdr: self.hdr }
    }

    /// Показывает ли экран HDR: спрашиваем, только когда идёт такое видео.
    pub fn check_hdr(&mut self) {
        let want = self.opts[set::HDR];
        let film = want > 0 && self.has_video && matches!(&self.engine, Engine::Mf(m) if m.is_hdr());
        let mut on = false;
        if film && let Some(s) = crate::screen::of(self.hwnd) {
            on = s.on;
            if want == 2 && s.able && !s.on && self.hdr_turned.is_none() && s.turn(true) {
                // Windows переключает экран не сразу и сообщит об этом сама.
                self.hdr_turned = Some(s);
            }
        }
        if on != self.hdr {
            self.hdr = on;
            self.relook();
        }
    }

    /// Возвращает экрану прежний режим, если меняли его сами.
    pub fn leave_hdr(&mut self) {
        if let Some(s) = self.hdr_turned.take() {
            s.turn(false);
        }
        self.hdr = false;
    }

    /// Новая яркость, цвет или резкость.
    fn relook(&mut self) {
        let show = self.show_now();
        let look = show.tune;
        match &mut self.engine {
            Engine::Mf(m) => m.set_look(Show { tune: look, ..show }),
            Engine::Ff(f) if f.info.video && !self.anim => {
                if let Some(y) = self.yuv.as_ref().filter(|y| y.is_fine()) {
                    y.look.set(look);
                    y.again();
                } else if !look.plain() && let Ok(y) = Yuv::new(&self.g, f.info.w, f.info.h, f.info.yuv, f.info.hd, f.info.tone, look) {
                    self.yuv = Some(y);
                    if f.paused() {
                        f.seek(f.pos());
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    /// Те же место и файл, но с другими размером и частотой. false: они не изменились.
    fn refit_ff(&mut self) -> bool {
        let Engine::Ff(f) = &self.engine else { return false };
        if !f.info.video {
            return false;
        }
        let (old, mut i) = (f.info.clone(), f.info.clone());
        self.fit_ff(&mut i);
        let new = (old.w, old.h, old.fps) != (i.w, i.h, i.fps);
        if new && let Engine::Ff(f) = &mut self.engine {
            f.change(i);
            // Прежний кадр остаётся на экране, пока готовится новый.
            self.update_stats();
        }
        new
    }

    fn start_ff(&mut self, mut i: ff::Info, at: f64) {
        // Сюда можно попасть и поверх «немого» видео Media Foundation.
        self.drop_engine();
        if !self.anim && self.by_ff != self.id {
            self.by_ff = self.id;
            self.opened[1].1 += 1;
        }
        self.has_video = i.video;
        if !i.video && self.kind == Kind::Video {
            self.kind = Kind::Audio;
        }
        let p = self.path.clone().unwrap();
        self.playing |= self.anim;
        let info = i.clone();
        self.step = 0;
        if i.video {
            self.fit_ff(&mut i);
        }
        let mut f = Ff::open(self.hwnd, WM_FF, self.id, &p, i, self.gain(), SPEEDS[self.rate], self.audio, self.sound_file(), self.shift[0], at);
        if !self.playing {
            f.pause();
        }
        self.ff_open(f, info);
    }

    fn ff_open(&mut self, f: Ff, info: ff::Info) {
        self.engine = Engine::Ff(f);
        self.ready = true;
        self.look_for_bars();
        self.look_for_tracks(Some(info), false);
        self.dirty = true;
        self.keep_awake();
        self.tick();
    }

    // ---------- события движков ----------

    pub fn mf_event(&mut self, id: u32, ev: i32) {
        let Engine::Mf(m) = &mut self.engine else { return };
        if m.id != id {
            if let Some((_, n)) = self.coming_up.as_mut().filter(|n| n.1.id == id) {
                let ok = match MF_MEDIA_ENGINE_EVENT(ev) {
                    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => n.follow(m),
                    MF_MEDIA_ENGINE_EVENT_ERROR => false,
                    _ => true,
                };
                if !ok {
                    self.coming_up = None;
                }
            }
            return;
        }
        let ev = MF_MEDIA_ENGINE_EVENT(ev);
        // После перемотки PLAYING не приходит, если играть можно сразу.
        if ev == MF_MEDIA_ENGINE_EVENT_PLAYING || ev == MF_MEDIA_ENGINE_EVENT_SEEKED {
            self.rolling = true;
        } else if [MF_MEDIA_ENGINE_EVENT_PAUSE, MF_MEDIA_ENGINE_EVENT_SEEKING, MF_MEDIA_ENGINE_EVENT_WAITING, MF_MEDIA_ENGINE_EVENT_ENDED].contains(&ev) {
            self.rolling = false;
        }
        if ev == MF_MEDIA_ENGINE_EVENT_ERROR {
            if m.is_own() {
                self.keep_place();
                self.drop_engine();
                let Some(p) = self.path.clone() else { return };
                return match files::trouble(&p) {
                    Some(t) => self.fail_with(t),
                    None => self.open_mf(p, false),
                };
            }
            return self.fallback();
        } else if ev.0 == crate::own::EV_SOUND {
            m.resume_sound();
            if sound::news() {
                self.say(tr("dev_bad"));
            }
        } else if ev.0 == crate::own::EV_SOON {
            return self.ready_next();
        } else if ev.0 == crate::own::EV_BUSY {
            self.say(tr("dev_busy"));
        } else if ev == MF_MEDIA_ENGINE_EVENT_RESOURCELOST {
            // Видеокарта перезапустилась, например после сна.
            return self.recover();
        } else if ev == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA {
            m.on_metadata();
            let (video, audio) = (m.has_video(), m.has_audio());
            let dumb = video && m.is_dumb() && !ff::available();
            self.ready = true;
            self.has_video = video;
            self.look_for_bars();
            if video {
                // Нет звука: вместе с дорожками проверим, вдруг он есть, но незнаком Windows.
                self.look_for_tracks(None, !audio);
            }
            let at = self.place();
            if let Some(t) = at {
                self.seek(t, false);
                self.say_place(at);
            }
            if dumb {
                self.say(tr("no_sound_ff"));
            }
            if !self.playing && let Engine::Mf(m) = &mut self.engine {
                m.pause();
            }
            if self.kind == Kind::Video && !video && ff::available() {
                // Нет картинки: возможно, Windows не знает кодек.
                let (id, p) = (self.id, self.path.clone().unwrap());
                self.spawn(move || {
                    let info = ff::probe(&p).filter(|i| i.video || (i.audio && !audio));
                    Msg::Probe { id: if info.is_some() { id } else { 0 }, info }
                });
            }
            if self.kind == Kind::Video && !video {
                self.kind = Kind::Audio;
            }
            self.attach();
            self.check_hdr();
            self.ask_info();
            self.keep_awake();
        } else if ev == MF_MEDIA_ENGINE_EVENT_FORMATCHANGE || ev == MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY {
            m.on_metadata();
            self.attach();
        } else if ev == MF_MEDIA_ENGINE_EVENT_SEEKED {
            self.seek_to = None;
            if let Some((t, fast)) = self.seek_wait.take() {
                self.seek(t, fast);
            } else if self.ext.is_some() && self.drag != Some(Drag::Seek) {
                self.cue_sound();
            }
        } else if ev == MF_MEDIA_ENGINE_EVENT_ENDED {
            // Успели перемотать, пока шло это сообщение: конец уже не настоящий.
            if !m.over() {
                self.rolling = true;
                return;
            }
            if self.torn() || self.pass_hole() {
                return;
            }
            self.on_end();
        }
        self.sync_sound();
        self.dirty = true;
        self.tick();
    }

    pub fn ff_event(&mut self, id: u32, ev: usize) {
        if ev == ff::EV_BUSY {
            return self.say(tr("dev_busy"));
        }
        if ev == ff::EV_SOUND && sound::news() {
            self.say(tr("dev_bad"));
        }
        if id & EXT != 0 {
            if ev == ff::EV_SOUND && self.ext.as_ref().is_some_and(|e| e.id == id) {
                self.cue_sound();
            }
            return;
        }
        let Engine::Ff(f) = &mut self.engine else { return };
        if f.id != id {
            return;
        }
        if ev == ff::EV_FRAME {
            let (w, h) = (f.info.w, f.info.h);
            let (g, yuv, frame) = (&self.g, &self.yuv, &mut self.frame);
            f.with_frame(|px| match frame {
                _ if let Some(y) = yuv => {
                    if y.put(px) {
                        *frame = Some(y.bmp.clone());
                    }
                }
                Some(b) if unsafe { b.GetPixelSize() } == (D2D_SIZE_U { width: w, height: h }) => unsafe {
                    let _ = b.CopyFromMemory(None, px.as_ptr() as _, w * 4);
                },
                _ => *frame = g.bitmap(w, h, px).ok(),
            });
            if !self.playing && f.missed() {
                self.step(-1.0);
            }
        } else if ev == ff::EV_SOUND {
            if !f.ended {
                f.seek(f.pos());
            }
        } else if ev == ff::EV_SOON {
            return self.ready_next();
        } else if ev == ff::EV_SLOW {
            // Сначала пробуем видеокарту, потом уменьшаем вывод. «Оригинал» уменьшать нельзя.
            if f.speed_up() {
                f.seek(f.pos());
            } else if self.opts[set::QUALITY] == 1 {
                while self.step < 2 {
                    self.step += 1;
                    if self.refit_ff() {
                        break;
                    }
                }
            }
        } else {
            if self.torn() {
                return;
            }
            if let Engine::Ff(f) = &mut self.engine {
                f.ended = true;
            }
            self.on_end();
        }
        self.dirty = true;
    }

    fn on_end(&mut self) {
        self.ended = true;
        if self.looped || self.sleep == set::SLEEP_END || self.ab_in {
            // Передумали в последние секунды: заготовленный трек уже не нужен.
            (self.coming_up, self.coming_ff) = (None, None);
        }
        if self.sleep == set::SLEEP_END && !self.anim {
            self.sleep = 0;
            self.rest();
            self.say(tr("sl_ended"));
        } else if let Some((a, Some(_))) = self.ab.filter(|_| self.ab_in) {
            self.jump(a);
            self.play();
        } else if self.looped || self.anim {
            self.play();
        } else if let Some(n) = self.following() {
            self.visit(&n, false);
        } else if self.kind == Kind::Video
            && self.opts[set::NEXT] > 0
            && self.duration() >= LONG
            && let Some(n) = self.next_episode()
        {
            self.await_next(n);
        } else if !self.all_over() {
            self.rest();
        }
    }

    /// Что заиграет само, когда этот файл кончится.
    fn following(&self) -> Option<PathBuf> {
        let i = self.list.iter().position(|p| Some(p) == self.path.as_ref())?;
        let mut rest = self.list[i + 1..].iter();
        if self.own_list {
            let v: Vec<PathBuf> = rest.filter(|p| files::kind(p) != Some(Kind::Image)).cloned().collect();
            files::quick(files::WAIT * 2, move || v.into_iter().find(|p| p.is_file())).flatten()
        } else if self.kind == Kind::Audio {
            rest.find(|p| files::kind(p) == Some(Kind::Audio)).cloned()
        } else {
            None
        }
    }

    /// Музыка скоро кончится: открывает следующий трек, чтобы между ними не было паузы.
    fn ready_next(&mut self) {
        (self.coming_up, self.coming_ff) = (None, None);
        if self.kind != Kind::Audio || self.has_video || self.looped || self.ab.is_some() || self.sleep == set::SLEEP_END {
            return;
        }
        let Some(n) = self.following().filter(|p| files::kind(p) == Some(Kind::Audio)) else { return };
        if matches!(self.engine, Engine::Ff(_)) {
            // Другой вид музыки может играть и сам, без FFmpeg.
            if self.path.as_ref().is_some_and(|p| p.extension() == n.extension()) {
                let id = self.id;
                self.spawn(move || Msg::Ahead { id, info: ff::probe(&n), path: n });
            }
            return;
        }
        let ext = n.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "dts" | "dtshd" | "thd") {
            return;
        }
        let show = self.show_now();
        let Some(ctx) = self.ctx.as_mut() else { return };
        let m = Mf::open(ctx, &self.g.d3d, self.hwnd, WM_MF, self.id + 1, &n, true, true, 0.0, None, false, show);
        self.coming_up = m.ok().map(|m| (n, m));
    }

    /// Файл доиграл, дальше ничего нет.
    fn rest(&mut self) {
        self.playing = false;
        self.moved = Instant::now();
        self.keep_awake();
    }

    // ---------- место в фильме ----------

    fn remember_place(&self) {
        let (Some(p), d) = (&self.path, self.duration()) else { return };
        if self.kind != Kind::Video || !self.ready || d < LONG || self.opts[set::RESUME] == 0 {
            return;
        }
        // Начало и титры не считаются.
        let t = self.pos();
        files::set_resume(p, (!self.ended && t > 30.0 && t < d - (d * 0.05).clamp(20.0, 300.0)).then_some(t));
    }

    fn place(&mut self) -> Option<f64> {
        if let Some((p, t, on)) = self.back.take()
            && self.path.as_ref() == Some(&p)
        {
            self.playing &= on;
            if t != 0.0 {
                return Some(t).filter(|t| *t > 0.0);
            }
        }
        if self.kind == Kind::Video && self.opts[set::RESUME] == 1 { files::resume_at(self.path.as_ref()?) } else { None }
    }

    /// Запоминает место перед пересозданием движка.
    fn keep_place(&mut self) {
        let t = self.pos();
        if self.ready && self.is_media() && !self.ended && t > 0.5 {
            self.back = self.path.clone().map(|p| (p, t, self.playing));
        }
    }

    fn say_place(&mut self, t: Option<f64>) {
        if let Some(t) = t {
            self.say(&self.with_keys(&trf("resumed", &[&files::time(t)])));
        }
    }

    // ---------- управление ----------

    fn gain(&self) -> f32 {
        // Квадрат ближе к восприятию громкости, чем линейная шкала.
        if self.muted { 0.0 } else { self.volume * self.volume * self.fade }
    }

    fn play(&mut self) {
        self.coming = None;
        if self.ended {
            // Начнётся сначала, а это всегда раньше конца фрагмента.
            self.ab_in = matches!(self.ab, Some((_, Some(_))));
        }
        match &mut self.engine {
            Engine::Mf(m) => {
                if self.ended {
                    m.seek(0.0, false);
                }
                m.play();
            }
            Engine::Ff(f) => f.play(),
            Engine::None => return,
        }
        self.ended = false;
        self.playing = true;
        if self.sleep_at.is_none() {
            self.fade_to(1.0);
        }
        self.arm_ab();
        self.check_skip();
        self.keep_awake();
    }

    fn toggle(&mut self) {
        if self.playing {
            match &mut self.engine {
                Engine::Mf(m) => m.pause(),
                Engine::Ff(f) => f.pause(),
                Engine::None => return,
            }
            self.playing = false;
            self.keep_awake();
        } else {
            self.play();
        }
        self.poke();
    }

    pub fn duration(&self) -> f64 {
        match &self.engine {
            Engine::Mf(m) if self.ready => m.duration(),
            Engine::Ff(f) => f.info.duration,
            _ => 0.0,
        }
    }

    pub fn pos(&self) -> f64 {
        if let Some(t) = self.seek_to {
            return t;
        }
        match &self.engine {
            Engine::Mf(m) => m.pos(),
            Engine::Ff(f) => f.pos(),
            _ => 0.0,
        }
    }

    fn seek(&mut self, t: f64, fast: bool) {
        let d = self.duration();
        if !self.ready || d <= 0.0 {
            return;
        }
        let t = t.clamp(0.0, (d - 0.05).max(0.0));
        self.ended = false;
        self.coming = None;
        self.seek_to = Some(t);
        // Перемотали за конец фрагмента: значит, хотят смотреть дальше.
        self.ab_in = self.ab.and_then(|x| x.1).is_some_and(|b| t < b);
        self.sync_sound();
        match &mut self.engine {
            Engine::Mf(m) => {
                // Не копим очередь: пока идёт перемотка, помним только последнюю цель.
                if m.seeking() {
                    self.seek_wait = Some((t, fast));
                } else {
                    m.seek(t, fast);
                }
            }
            Engine::Ff(f) => {
                if !fast {
                    f.seek(t);
                    self.seek_to = None;
                }
            }
            _ => {}
        }
        self.arm_ab();
        self.poke();
    }

    fn skip(&mut self, d: f64) {
        self.seek(self.pos() + d, false);
    }

    fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, if self.opts[set::BOOST] == 1 { 2.0 } else { 1.0 });
        self.muted = false;
        self.apply_volume();
    }

    fn push_volume(&mut self) {
        let g = self.gain();
        match &mut self.engine {
            // Свой звук видео молчит, пока играет внешняя дорожка.
            Engine::Mf(m) => m.set_volume(if self.ext.is_some() { 0.0 } else { g }),
            Engine::Ff(f) => f.set_volume(g),
            _ => {}
        }
        if let Some(e) = &mut self.ext {
            e.set_volume(g);
        }
    }

    fn apply_volume(&mut self) {
        self.push_volume();
        if self.drag != Some(Drag::Volume) {
            let s = if self.muted { tr("muted").into() } else { trf("volume", &[&(self.volume * 100.0).round()]) };
            self.say(&s);
        }
        self.dirty = true;
    }

    fn set_rate(&mut self, i: usize) {
        self.hold = None;
        let n = i.min(SPEEDS.len() - 1);
        self.note_series(|s| s.rate = (n != 2).then_some(n));
        self.turn_rate(n);
    }

    fn turn_rate(&mut self, i: usize) {
        self.rate = i;
        let r = SPEEDS[self.rate];
        match &mut self.engine {
            Engine::Mf(m) => m.set_rate(r),
            Engine::Ff(f) => f.set_rate(r),
            _ => {}
        }
        if self.ext.is_some() {
            self.cue_sound();
        }
        self.arm_ab();
        self.say(&trf("speed_is", &[&self.adjust_text(set::SPEED)]));
    }

    fn set_full(&mut self, on: bool) {
        if on != self.full {
            self.full = on;
            self.acts.push(Act::Fullscreen(on));
            self.poke();
        }
    }

    fn say(&mut self, s: &str) {
        // В окне настроек результат и так виден.
        if self.settings.is_some() {
            self.dirty = true;
            return;
        }
        self.toast = Some((s.into(), Instant::now()));
        self.dirty = true;
        self.tick();
    }

    pub fn is_media(&self) -> bool {
        self.path.is_some() && self.kind != Kind::Image && self.error.is_none()
    }

    /// Не даём экрану гаснуть только во время видео.
    fn keep_awake(&mut self) {
        let on = self.playing && self.kind == Kind::Video;
        if on != self.awake {
            self.awake = on;
            unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
        }
        self.arm_shell();
    }

    /// Панель задач и системная панель подождут: сначала сам файл.
    fn arm_shell(&self) {
        unsafe { SetTimer(Some(self.hwnd), T_SHELL, 700, None) };
    }

    /// Проводник перезапустился: кнопки надо поставить заново.
    pub fn reshell(&mut self) {
        self.shell = None;
        self.arm_shell();
    }

    fn update_shell(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_SHELL);
        }
        if !self.is_media() || self.anim || !self.ready && self.shell.is_none() {
            // Для фото кнопки не нужны.
            self.shell = None;
            return;
        }
        let on = self.opts[set::PANEL] == 1;
        let hwnd = self.hwnd;
        let s = self.shell.get_or_insert_with(|| shell::Shell::new(hwnd, on));
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).unwrap_or_default().to_string_lossy();
        let title = if self.tags.title.is_empty() { &*stem } else { &self.tags.title };
        s.show(self.playing, title, &self.tags.artist, self.kind == Kind::Video);
    }

    /// Кнопка на панели задач (toggle) или в системной панели.
    pub fn remote(&mut self, id: usize, toggle: bool) {
        if !toggle && !self.first_way(true) {
            return;
        }
        match id {
            shell::PREV => self.go(-1),
            shell::NEXT => self.go(1),
            shell::PLAY if toggle || !self.playing => self.toggle(),
            shell::PAUSE | shell::STOP if self.playing => self.toggle(),
            _ => {}
        }
    }

    pub fn one_screen(&mut self) {
        self.say(tr("one_screen"));
    }

    /// false: это же нажатие только что пришло другим путём.
    fn first_way(&mut self, panel: bool) -> bool {
        if self.remote_at.is_some_and(|(p, t)| p != panel && t.elapsed().as_millis() < 300) {
            return false;
        }
        self.remote_at = Some((panel, Instant::now()));
        true
    }

    pub fn save_config(&mut self) {
        if self.picking.is_some() {
            // Язык не выбран: в следующий раз спросим снова.
            return;
        }
        let mut c = Config::load();
        // Усиление не запоминаем: следующий файл не должен оглушить.
        c.volume = self.volume.min(1.0);
        // Другое окно могло записать своё: прибавляем к тому, что в файле.
        let n = std::mem::take(&mut self.opened[1]);
        c.opened = (c.opened.0 + n.0, c.opened.1 + n.1);
        self.opened[0] = c.opened;
        // Во весь экран размер окна не настоящий: оставляем сохранённый.
        if !self.full {
            let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            unsafe {
                let _ = GetWindowPlacement(self.hwnd, &mut wp);
            }
            let (r, k) = (wp.rcNormalPosition, 96.0 / self.g.dpi);
            c.w = ((r.right - r.left) as f32 * k).round() as i32;
            c.h = ((r.bottom - r.top) as f32 * k).round() as i32;
            c.max = self.maximized;
        }
        c.save();
        self.keep_queue();
        self.note_visited();
        self.shell = None;
        self.stop();
    }

    // ---------- окно и таймеры ----------

    fn show_engine(&mut self, on: bool) {
        match &mut self.engine {
            Engine::Ff(f) => f.show(on),
            Engine::Mf(m) => m.show(on),
            Engine::None => {}
        }
    }

    /// Окно свернули или вернули.
    pub fn set_away(&mut self, on: bool) {
        if on == self.away {
            return;
        }
        (self.away, self.rested) = (on, false);
        unsafe {
            if on {
                // Не сразу: окно могли свернуть на миг.
                SetTimer(Some(self.hwnd), T_AWAY, 1500, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), T_AWAY);
                if self.photo.as_ref().is_some_and(|p| p.gif.is_some()) {
                    SetTimer(Some(self.hwnd), T_GIF, 10, None);
                }
            }
        }
        if !on {
            self.show_engine(true);
            self.dirty = true;
        }
        self.tick();
    }

    pub fn resized(&mut self, w: u32, h: u32, max: bool) {
        self.maximized = max;
        let dpi = self.g.dpi;
        let _ = self.g.resize(w, h, dpi);
        self.layout_video();
        self.target = if self.fit { self.fit_view() } else { self.clamp_view(self.target) };
        self.view = self.target;
        self.need_full();
        self.render();
    }

    pub fn dpi(&mut self, dpi: f32) {
        let (w, h) = (self.g.w, self.g.h);
        let _ = self.g.resize(w, h, dpi);
        // Кадры готовились под прежний масштаб экрана.
        self.drop_look();
        self.dirty = true;
    }

    /// Какой курсор показывать над содержимым окна.
    pub fn cursor(&self) -> Cursor {
        if self.cursor_hidden() {
            Cursor::Hidden
        } else if self.settings.is_some() {
            Cursor::Arrow
        } else if self.can_pan() && matches!(self.drag, Some(Drag::Pan(..))) {
            Cursor::Grabbing
        } else if self.can_pan() && self.drag.is_none() && self.hover.is_none() {
            Cursor::Grab
        } else {
            Cursor::Arrow
        }
    }

    /// Фото больше окна, есть что двигать.
    fn can_pan(&self) -> bool {
        let (w, h) = self.shown_size();
        let k = self.target.k;
        self.photo.is_some() && (w * k > self.g.w as f32 + 0.5 || h * k > self.g.h as f32 + 0.5)
    }

    pub fn cursor_hidden(&self) -> bool {
        self.full && !self.ui_wanted() && self.inside
    }

    /// Кнопки не прячем: стартовый экран, ошибка, музыка. На паузе прячем,
    /// чтобы кадр можно было рассмотреть.
    fn ui_pinned(&self) -> bool {
        self.path.is_none() || self.error.is_some() || self.kind == Kind::Audio || self.drag.is_some() || self.menu || self.ask.is_some() || self.naming.is_some() || self.settings.is_some()
    }

    pub fn ui_wanted(&self) -> bool {
        let (x, y) = self.mouse;
        self.ui_pinned()
            || self.moved.elapsed() < Duration::from_millis(set::HIDE_MS[self.opts[set::HIDE] as usize])
            || (self.inside && (self.hover.is_some() || self.panel().is_some_and(|p| p.has(x, y))))
    }

    pub fn toast_alpha(&self) -> f32 {
        // Длинное сообщение держим дольше, чтобы его успели прочитать; иероглиф читается за две буквы.
        let long = |s: &str| s.chars().map(|c| if c >= '\u{1100}' { 2.0 } else { 1.0f32 }).sum::<f32>();
        self.toast.as_ref().map_or(0.0, |t| ((1.3 + ((long(&t.0) - 16.0) * 0.06).clamp(0.0, 3.2) - t.1.elapsed().as_secs_f32()) / 0.2).clamp(0.0, 1.0))
    }

    /// Таймер живёт, только пока на экране есть что обновлять.
    pub fn tick(&mut self) {
        // Надписи в ASS бывают привязаны к отдельным кадрам.
        let subs = if (self.cues.is_empty() && self.cues2.is_empty()) || !self.playing || self.away { 0 } else if self.painter.is_some() || matches!(self.cues, Lines::Pics(_)) { 30 } else { 80 };
        if subs != self.sub_timer {
            self.sub_timer = subs;
            unsafe {
                if subs > 0 {
                    SetTimer(Some(self.hwnd), T_SUB, subs, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_SUB);
                }
            }
        }
        let shown = self.alpha > 0.0 || self.ui_wanted();
        let hiding = shown && !self.ui_pinned();
        let clock = shown && self.playing && self.is_media();
        let want = !self.away && (hiding || clock || self.toast.is_some() || self.stats.is_some());
        if want != self.ticking {
            self.ticking = want;
            unsafe {
                if want {
                    SetTimer(Some(self.hwnd), T_UI, 200, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_UI);
                }
            }
        }
    }

    pub fn timer(&mut self, id: usize) {
        match id {
            T_UI => {
                let want = self.ui_wanted();
                if (want && self.playing && self.is_media()) || (!want && self.alpha > 0.0) || (self.toast.is_some() && self.toast_alpha() < 1.0) {
                    self.dirty = true;
                }
                if self.stats.is_some() && self.stats_at.elapsed() >= Duration::from_millis(900) {
                    self.update_stats();
                }
                // Файл без оглавления или медленный диск: не мучаем его.
                if let Some((t, job)) = &self.look.busy
                    && t.elapsed().as_secs() >= 4
                {
                    job.cancel();
                    self.look.off = true;
                }
                if self.cursor_hidden() {
                    unsafe { SetCursor(None) };
                }
                self.tick();
            }
            T_REST => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_REST);
                }
                self.note_visited();
                if self.oversized() {
                    let (p, fit) = (self.photo.as_ref().unwrap().path.clone(), self.photo_box());
                    self.loading_full = true;
                    self.request(p, fit);
                } else if self.photo.is_some() {
                    self.g.trim();
                }
                crate::gfx::compact();
            }
            T_SOUND => {
                if self.ext.is_none() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), T_SOUND);
                    }
                }
                self.sync_sound();
            }
            T_AWAY => {
                // Повторяем, пока окно свёрнуто: следующий файл тоже начнётся без зрителя.
                self.show_engine(false);
                if !self.rested {
                    self.rested = true;
                    self.g.trim();
                    crate::gfx::compact();
                }
            }
            T_FREE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_FREE);
                }
                self.g.free_ui();
            }
            T_LOOK => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_LOOK);
                }
                if self.hover != Some(Id::Seek) {
                    self.look.pics = vec![];
                }
            }
            T_AB => self.check_ab(),
            T_SKIP => self.check_skip(),
            T_LEAVE => self.check_leave(),
            T_KEEP => {
                if self.playing {
                    self.remember_place();
                    self.keep_queue();
                }
            }
            T_NEXT => self.check_next(),
            T_HOLD => self.check_hold(),
            T_SHELL => self.update_shell(),
            T_SLEEP => self.check_sleep(),
            T_SHIFT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_SHIFT);
                }
                self.apply_shift();
            }
            T_SUB => self.dirty |= self.update_sub_text(),
            T_GIF => {
                let _ = unsafe { KillTimer(Some(self.hwnd), T_GIF) };
                if self.away {
                    return;
                }
                if let Some(p) = &mut self.photo
                    && let Some(g) = &mut p.gif
                    && let Ok(ms) = g.step()
                {
                    unsafe {
                        let _ = p.bmp.CopyFromMemory(None, g.canvas.as_ptr() as _, g.w * 4);
                        SetTimer(Some(self.hwnd), T_GIF, ms, None);
                    }
                    self.dirty = true;
                }
            }
            T_RECOVER => {
                let _ = unsafe { KillTimer(Some(self.hwnd), T_RECOVER) };
                self.recover();
            }
            _ => {}
        }
    }

    /// Драйвер перезапустился или видеокарта сменилась: пересоздаём устройство.
    pub fn recover(&mut self) {
        let (w, h, dpi) = (self.g.w, self.g.h, self.g.dpi);
        self.keep_place();
        self.stop();
        self.photo = None;
        self.art = None;
        self.pic = None;
        self.ctx = None;
        self.g.release_target();
        match Gfx::new(self.hwnd, w, h, dpi) {
            Ok(g) => {
                self.g = g;
                if let Some(p) = self.path.clone() {
                    self.visit(&p, false);
                }
                self.dirty = true;
            }
            Err(_) => {
                // Устройство ещё не вернулось: повторим через секунду.
                self.dirty = false;
                unsafe { SetTimer(Some(self.hwnd), T_RECOVER, 1000, None) };
            }
        }
    }
}

/// Самая похожая дорожка; из одинаковых первая.
fn alike<'a>(all: impl Iterator<Item = &'a Label>, want: &Label) -> Option<usize> {
    let mut best = None;
    for (i, l) in all.enumerate() {
        if let Some(k) = l.like(want).filter(|k| best.is_none_or(|b: (u32, usize)| *k > b.0)) {
            best = Some((k, i));
        }
    }
    best.map(|b| b.1)
}

/// Пометка сообщений о второй дорожке субтитров.
const SECOND: u32 = 1 << 31;

/// Временная папка для шрифтов из видео; у каждого файла своя.
fn font_dir(id: u32) -> PathBuf {
    std::env::temp_dir().join("blik-fonts").join(format!("{}-{id}", std::process::id()))
}

/// Убирает шрифты, оставшиеся после сбоя: они старше суток.
fn sweep_fonts() {
    for e in std::fs::read_dir(std::env::temp_dir().join("blik-fonts")).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|a| a.as_secs() > 86400) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}
