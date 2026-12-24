//! Язык надписей. Каждый язык лежит в своём файле lang/<код>.txt: строки «имя = текст».
//! Чтобы добавить язык, нужен такой файл и строка в ALL.

use std::fmt::Display;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows::Win32::Globalization::*;
use windows::core::{HSTRING, PWSTR};

pub struct Lang {
    /// Код языка, как его называет Windows.
    pub tag: &'static str,
    /// Как язык называет себя сам.
    pub name: &'static str,
    /// Старая кодировка Windows: в ней бывают субтитры и плейлисты.
    page: u32,
    text: &'static str,
}

macro_rules! all {
    ($($tag:literal $name:literal $page:literal,)*) => {
        [$(Lang { tag: $tag, name: $name, page: $page, text: include_str!(concat!("../lang/", $tag, ".txt")) }),*]
    };
}

/// Первый язык запасной: он включается, когда языка Windows здесь нет.
pub static ALL: [Lang; N] = all![
    "en" "English" 1252,
    "ru" "Русский" 1251,
    "de" "Deutsch" 1252,
    "es" "Español" 1252,
    "fr" "Français" 1252,
    "it" "Italiano" 1252,
    "pt" "Português" 1252,
    "nl" "Nederlands" 1252,
    "pl" "Polski" 1250,
    "cs" "Čeština" 1250,
    "ro" "Română" 1250,
    "uk" "Українська" 1251,
    "tr" "Türkçe" 1254,
    "id" "Bahasa Indonesia" 1252,
    "vi" "Tiếng Việt" 1258,
    "hi" "हिन्दी" 1252,
    "zh-Hans" "简体中文" 936,
    "zh-Hant" "繁體中文" 950,
    "ja" "日本語" 932,
    "ko" "한국어" 949,
];
pub const N: usize = 20;

/// Названия языков дорожек: в этом же порядке они записаны в строке langs.
const TRACKS: [&str; 24] = [
    "ru rus russian",
    "en eng english",
    "ja jpn japanese",
    "uk ukr ukrainian",
    "be bel belarusian",
    "kk kaz kazakh",
    "ko kor korean",
    "zh chi zho chinese",
    "de ger deu german",
    "fr fre fra french",
    "es spa spanish",
    "it ita italian",
    "pt por portuguese",
    "pl pol polish",
    "tr tur turkish",
    "nl dut nld dutch",
    "cs cze ces czech",
    "ro rum ron romanian",
    "id ind indonesian",
    "vi vie vietnamese",
    "hi hin hindi",
    "ar ara arabic",
    "sv swe swedish",
    "hu hun hungarian",
];

type Table = Vec<(&'static str, &'static str)>;
static NOW: AtomicUsize = AtomicUsize::new(0);
static TABLE: RwLock<Table> = RwLock::new(Vec::new());

fn table(n: usize) -> Table {
    let mut v: Table = ALL[n].text.lines().filter_map(|l| l.split_once(" = ")).collect();
    v.sort_unstable();
    v
}

/// Включает язык по коду; пустой или незнакомый код: как в Windows.
pub fn set(tag: &str) {
    let n = ALL.iter().position(|l| l.tag == tag).unwrap_or_else(system);
    let t = table(n);
    if let Ok(mut w) = TABLE.write() {
        (*w, _) = (t, NOW.swap(n, Relaxed));
    }
}

pub fn now() -> &'static Lang {
    &ALL[NOW.load(Relaxed)]
}

/// Первый из языков Windows, который есть у нас.
pub fn system() -> usize {
    let mut buf = [0u16; 512];
    let (mut n, mut len) = (0, buf.len() as u32);
    let ok = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, Some(PWSTR(buf.as_mut_ptr())), &mut len) };
    if ok.is_err() {
        return 0;
    }
    String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]).split('\0').find_map(fits).unwrap_or(0)
}

/// Наш язык для кода Windows: «de-AT» подходит к «de», «zh-TW» к традиционному китайскому.
fn fits(tag: &str) -> Option<usize> {
    let low = tag.to_ascii_lowercase();
    let main = low.split('-').next().filter(|s| !s.is_empty())?;
    let main = match main {
        "zh" if ["hant", "-tw", "-hk", "-mo"].iter().any(|x| low.contains(x)) => "zh-Hant",
        "zh" => "zh-Hans",
        "in" => "id",
        m => m,
    };
    ALL.iter().position(|l| l.tag == main)
}

fn find(id: &str) -> Option<&'static str> {
    let t = TABLE.read().ok()?;
    if t.is_empty() {
        // Язык ещё не выбран.
        return ALL[0].text.lines().filter_map(|l| l.split_once(" = ")).find(|l| l.0 == id).map(|l| l.1);
    }
    t.binary_search_by(|x| x.0.cmp(id)).ok().map(|n| t[n].1)
}

/// Надпись по имени.
pub fn tr(id: &'static str) -> &'static str {
    find(id).unwrap_or(id)
}

/// Надпись с подстановкой вместо {0}, {1}.
pub fn trf(id: &'static str, args: &[&dyn Display]) -> String {
    let mut s = tr(id).to_string();
    for (n, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{n}}}"), &a.to_string());
    }
    s
}

/// Название языка дорожки по коду или английскому имени.
pub fn track(code: &str) -> Option<&'static str> {
    track_name(track_no(code)?)
}

fn track_name(n: usize) -> Option<&'static str> {
    tr("langs").split('|').nth(n)
}

/// Код языка дорожки по номеру.
pub fn track_code(n: usize) -> &'static str {
    TRACKS[n].split(' ').next().unwrap_or("")
}

/// Номер языка дорожки в TRACKS: от языка плеера он не зависит.
pub fn track_no(code: &str) -> Option<usize> {
    let code = code.to_ascii_lowercase();
    // Уточнения вроде «pt-BR» и «zh-Hans» здесь не важны.
    let main = code.split(['-', '_']).next().unwrap_or("");
    TRACKS.iter().position(|t| t.split(' ').any(|c| c == main))
}

/// Подпись дорожки. Язык хранится номером, а словом становится только при показе:
/// после смены языка плеера и подписи, и выбор дорожки остаются верными.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Label {
    /// Файл с тем же именем рядом с видео.
    pub near: bool,
    pub lang: Option<usize>,
    /// Название из файла или имя файла.
    pub text: String,
    /// Порядковый номер, если о дорожке ничего не известно.
    pub n: usize,
}

/// Label::rank форсированных субтитров.
pub const FORCED: u8 = 3;

impl Label {
    pub fn named(text: String) -> Label {
        Label { text, ..Label::default() }
    }

    /// Дорожка на этом языке. Название важно, только если сам язык не указан.
    pub fn speaks(&self, l: usize) -> bool {
        self.lang == Some(l) || (self.lang.is_none() && self.mentions(l))
    }

    /// Что включать раньше, когда подходит несколько: помеченные основными, обычные, для глухих;
    /// форсированные переводят только вывески, поэтому они последние.
    pub fn rank(&self) -> u8 {
        let s = self.text.to_lowercase();
        let has = |w| has_word(&s, w);
        match () {
            _ if s.contains("forced") || s.contains("форс") || s.contains("надпис") => FORCED,
            _ if has("sdh") || has("cc") => 2,
            _ if has("default") => 0,
            _ => 1,
        }
    }

    /// Насколько дорожка похожа на выбранную раньше в другом файле: по языку, виду и команде озвучки.
    /// Порядок дорожек значения не имеет. None: не похожа.
    pub fn like(&self, want: &Label) -> Option<u32> {
        if self == want {
            return Some(1000);
        }
        let words = |l: &Label| -> Vec<String> {
            let s = l.text.to_lowercase();
            s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(str::to_string).collect()
        };
        let (a, b) = (words(self), words(want));
        // Вид: полный перевод, надписи, для глухих, комментарии.
        let sort = |v: &[String], l: &Label| (l.rank(), v.iter().any(|w| w.starts_with("comment") || w.starts_with("коммент")));
        if sort(&a, self) != sort(&b, want) {
            return None;
        }
        let known = |w: &&String| b.contains(w);
        let common = a.iter().filter(known).count();
        let same = match (self.lang, want.lang) {
            (Some(x), Some(y)) if x != y => return None,
            (Some(_), Some(_)) => 100,
            _ => 0,
        };
        // Команда важнее языка из файла: его часто забывают указать.
        let team = if common > 0 { 50 + 100 * common as u32 / a.len().max(b.len()) as u32 } else { 0 };
        // Обе без названия: сойдёт порядковый номер.
        let blank = if a.is_empty() && b.is_empty() && self.n == want.n { 20 } else { 0 };
        let near = if self.near == want.near { 10 } else { 0 };
        (same + team + blank > 0).then_some(same + team + blank + near)
    }

    /// Язык назван словом в названии дорожки, на любом из языков плеера.
    pub fn mentions(&self, l: usize) -> bool {
        let text = self.text.to_lowercase();
        !text.is_empty()
            && ALL.iter().any(|a| {
                let line = a.text.lines().find_map(|s| s.strip_prefix("langs = "));
                line.and_then(|s| s.split('|').nth(l)).is_some_and(|w| has_word(&text, &w.trim().to_lowercase()))
            })
    }
}

impl Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let parts = [self.near.then(|| tr("near")), self.lang.and_then(track_name), Some(&*self.text).filter(|t| !t.is_empty())];
        let s = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        f.write_str(&if s.is_empty() { trf("track", &[&self.n]) } else { s })
    }
}

/// Есть ли в тексте это слово целиком. В китайском, японском и корейском слова не разделяют.
fn has_word(text: &str, w: &str) -> bool {
    let whole = w.chars().next().is_some_and(|c| c < '\u{2e80}');
    let letter = |c: Option<char>| whole && c.is_some_and(char::is_alphanumeric);
    text.match_indices(w).any(|(i, _)| !letter(text[..i].chars().next_back()) && !letter(text[i + w.len()..].chars().next()))
}

/// Дробная часть отделяется так, как принято в языке.
pub fn dec(s: &str) -> String {
    let sep = tr("dec");
    let c: Vec<char> = s.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let mut out = String::with_capacity(s.len());
    for (i, x) in c.iter().enumerate() {
        if *x == '.' && i > 0 && digit(i - 1) && digit(i + 1) { out.push_str(sep) } else { out.push(*x) }
    }
    out
}

/// Текст не в Юникоде: старая кодировка Windows, какая вероятнее.
pub fn old_text(b: &[u8]) -> String {
    let page = now().page;
    // Русские буквы занимают верхнюю половину таблицы, поэтому таких байтов большинство;
    // в западных языках это редкие буквы со значками.
    let (high, low) = b.iter().fold((0, 0), |(h, l), c| (h + (*c >= 0xC0) as usize, l + c.is_ascii_alphabetic() as usize));
    let page = if (1250..1300).contains(&page) && page != 1251 && high > low { 1251 } else { page };
    unsafe {
        let n = MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
        let mut v = vec![0u16; n.max(0) as usize];
        MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut v));
        String::from_utf16_lossy(&v)
    }
}

/// Код языка для DirectWrite: от него зависит вид иероглифов.
pub fn locale() -> HSTRING {
    now().tag.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Имена надписей, которые просит программа.
    fn used() -> Vec<String> {
        let mut v = vec![];
        for f in std::fs::read_dir("src").unwrap() {
            let Ok(s) = std::fs::read_to_string(f.unwrap().path()) else { continue };
            for call in ["tr(\"", "trf(\""] {
                // Не часть более длинного имени вроде «attr(».
                let own = |at: usize| !s[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                v.extend(s.match_indices(call).filter(|m| own(m.0)).filter_map(|m| s[m.0 + call.len()..].split('"').next()).filter(|x| !x.contains(['\\', '{', ')'])).map(str::to_string));
            }
        }
        for o in crate::settings::OPTS.iter().take(crate::settings::MY) {
            v.push(o.name.into());
            v.extend((!o.hint.is_empty()).then(|| o.hint.to_string()));
            v.extend(o.vals.iter().filter(|s| s.chars().all(|c| c.is_ascii_lowercase() || c == '_')).map(|s| s.to_string()));
        }
        v.extend(crate::settings::TABS.iter().map(|t| t.name.to_string()));
        v.extend(crate::keys::BINDS.iter().map(|b| b.name.to_string()));
        v
    }
    fn holes(s: &str) -> Vec<&str> {
        let mut v: Vec<&str> = s.split('{').skip(1).map(|x| x.split('}').next().unwrap()).collect();
        v.sort();
        v
    }
    #[test]
    fn every_language_is_whole() {
        let base = table(0);
        for id in used() {
            assert!(base.iter().any(|x| x.0 == id), "нет надписи {id}");
        }
        for (n, l) in ALL.iter().enumerate() {
            let t = table(n);
            assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), base.iter().map(|x| x.0).collect::<Vec<_>>(), "{}", l.tag);
            for (a, b) in base.iter().zip(&t) {
                assert_eq!(holes(a.1), holes(b.1), "{}: {}", l.tag, a.0);
                assert!(!b.1.trim().is_empty(), "{}: {}", l.tag, a.0);
            }
            let langs = t.iter().find(|x| x.0 == "langs").unwrap().1;
            assert_eq!(langs.split('|').count(), TRACKS.len(), "{}", l.tag);
        }
    }
    #[test]
    fn tracks_are_found_in_any_language() {
        let named = |s: &str| Label::named(s.into());
        let (ru, en, it) = (track_no("rus").unwrap(), track_no("en").unwrap(), track_no("it").unwrap());
        for s in ["Русский", "Film.Russian.srt", "русский (дубляж)", "俄语字幕"] {
            assert!(named(s).speaks(ru), "{s}");
            assert!(!named(s).speaks(en), "{s}");
        }
        // Часть чужого слова языком не считается.
        assert!(!named("Russianov").speaks(ru) && !named("").speaks(it));
        // Язык указан в файле: название его не перебивает, но запомнено.
        let l = Label { lang: Some(en), text: "Русский".into(), ..Label::default() };
        assert!(l.speaks(en) && !l.speaks(ru) && l.mentions(ru));
        assert_eq!(l.to_string(), "English · Русский");
    }

    #[test]
    fn windows_language_is_found() {
        let tag = |s: &str| fits(s).map(|n| ALL[n].tag);
        assert_eq!((tag("ru-RU"), tag("en-GB"), tag("xx"), tag("")), (Some("ru"), Some("en"), None, None));
        assert_eq!((tag("pt-BR"), tag("de-AT"), tag("zh-CN"), tag("zh-TW"), tag("zh-Hant-HK")), (Some("pt"), Some("de"), Some("zh-Hans"), Some("zh-Hant"), Some("zh-Hant")));
        assert_eq!((track("rus"), track("PT-br"), track("english"), track("qqq")), (Some("Russian"), Some("Portuguese"), Some("English"), None));
        assert_eq!(dec("29.97 fps, a.b 1.5×"), "29.97 fps, a.b 1.5×");
    }
    #[test]
    fn matches_tracks() {
        let l = |lang: Option<usize>, text: &str, n: usize| Label { near: false, lang, text: text.into(), n };
        let pick = |want: &Label, all: &[Label]| all.iter().enumerate().filter_map(|(i, l)| Some((l.like(want)?, i))).max_by_key(|x| (x.0, usize::MAX - x.1)).map(|x| x.1);
        let all = [l(Some(2), "Original", 1), l(Some(0), "MVO AniLibria", 2), l(Some(0), "Dub SHIZA Project", 3), l(Some(0), "Forced", 4), l(None, "AniDUB", 5)];
        assert_eq!(pick(&l(Some(0), "SHIZA", 1), &all), Some(2));
        assert_eq!(pick(&l(Some(0), "AniLibria.TV", 7), &all), Some(1));
        assert_eq!(pick(&l(Some(0), "LostFilm", 1), &all), Some(1));
        assert_eq!(pick(&l(Some(0), "AniDUB", 1), &all), Some(4));
        assert_eq!(pick(&l(Some(0), "надписи", 1), &all), Some(3));
        assert_eq!(pick(&l(Some(1), "English", 2), &all), None);
        assert_eq!(pick(&l(None, "", 2), &[l(None, "", 1), l(None, "", 2)]), Some(1));
    }
}
