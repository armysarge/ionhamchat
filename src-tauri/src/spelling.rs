//! Spell check in the message box, in the window's language, with the
//! dictionaries installed on this computer: nothing is sent anywhere.
//!
//! - **Linux:** WebKitGTK underlines by itself, but has its checker off until
//!   it is told to check, and in which languages (`spell_language`). Its
//!   dictionaries come through Enchant, which is asked here for corrections.
//! - **Windows:** WebView2 checks in the language of Windows and offers no way
//!   to choose another, so the page underlines the words Windows' own spelling
//!   service finds here (`spell_check`), and offers its corrections.
//!
//! The switch in Settings is the page's own.

use serde::Serialize;

/// Corrections offered for one word at most.
const SUGGESTIONS: usize = 5;
/// Longer text is not checked (a message is at most 4096 bytes).
const MAX_TEXT: usize = 16 * 1024;
const MAX_WORD: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Support {
    /// The page underlines what `spell_check` finds; else the web view does it.
    own: bool,
    /// A dictionary for the window's language is installed.
    available: bool,
}

/// A misspelled word: where it starts and how long it is, in UTF-16 units (as JavaScript counts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Misspelled {
    start: u32,
    length: u32,
}

/// The dictionaries to ask for when the window is in `locale`: the computer's
/// own variety of that language (`system`, such as "en_GB.UTF-8" or "en-GB"),
/// then the usual ones.
#[cfg(any(windows, target_os = "linux", test))]
fn dictionaries(locale: &str, system: Option<&str>) -> Vec<String> {
    let usual: &[&str] = match locale {
        "en" => &["en_US", "en_GB"],
        "es" => &["es_ES", "es_MX"],
        "fr" => &["fr_FR"],
        "pt-BR" => &["pt_BR"],
        _ => return Vec::new(),
    };
    // "pt-BR" never matches here: Portugal's spelling differs from Brazil's.
    let own = system
        .and_then(|s| s.split(['.', '@']).next())
        .map(|s| s.replace('-', "_"))
        .filter(|s| s.split_once('_').is_some_and(|(lang, _)| lang == locale));
    let rest = usual.iter().filter(|u| Some(**u) != own.as_deref()).map(|u| u.to_string()).collect::<Vec<_>>();
    own.into_iter().chain(rest).collect()
}

/// Check spelling in the window's language, now and whenever it changes.
#[tauri::command]
pub async fn spell_language(window: tauri::WebviewWindow, locale: String) -> Result<Support, String> {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{WebContextExt, WebViewExt};
        let wanted = dictionaries(&locale, system::locale().as_deref());
        window
            .with_webview(move |w| {
                let Some(context) = w.inner().context() else { return };
                context.set_spell_checking_languages(&wanted.iter().map(String::as_str).collect::<Vec<_>>());
                context.set_spell_checking_enabled(true);
            })
            .map_err(|e| e.to_string())?;
    }
    let _ = window;
    blocking(move || Support { own: cfg!(windows), available: system::available(&locale) }).await
}

/// The misspelled words in `text`, where the page does the underlining (Windows).
#[tauri::command]
pub async fn spell_check(text: String, locale: String) -> Result<Vec<Misspelled>, String> {
    if text.len() > MAX_TEXT {
        return Ok(Vec::new());
    }
    blocking(move || system::check(&text, &locale)).await
}

/// Corrections for `word`, best first; `None` when it is right or cannot be checked.
#[tauri::command]
pub async fn spell_suggest(word: String, locale: String) -> Result<Option<Vec<String>>, String> {
    if word.is_empty() || word.chars().count() > MAX_WORD || word.contains(['\0', '\n']) {
        return Ok(None);
    }
    blocking(move || system::suggest(&word, &locale)).await
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

/// Windows' spelling service (Windows 8 and later).
#[cfg(windows)]
mod system {
    use super::{dictionaries, Misspelled, SUGGESTIONS};
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::{
        GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory, CORRECTIVE_ACTION_DELETE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IEnumString, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };

    /// COM on this thread for as long as it lives; dropped after what uses it.
    struct Com(bool);
    impl Com {
        fn start() -> Com {
            // SAFETY: matched by CoUninitialize in drop when it succeeded.
            Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: this thread's CoInitializeEx succeeded.
                unsafe { CoUninitialize() }
            }
        }
    }

    fn locale() -> Option<String> {
        let mut name = [0u16; 85];
        // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH long, and its length goes with it.
        let n = unsafe { GetUserDefaultLocaleName(&mut name) };
        (n > 1).then(|| String::from_utf16_lossy(&name[..n as usize - 1]))
    }

    /// Take a string the service allocated.
    fn take(s: PWSTR) -> Option<String> {
        if s.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated string from the service, ours to free, once.
        unsafe {
            let text = s.to_string().ok();
            CoTaskMemFree(Some(s.0 as *const _));
            text
        }
    }

    fn strings(list: IEnumString, max: usize) -> Vec<String> {
        let mut out = Vec::new();
        while out.len() < max {
            let mut one = [PWSTR::null()];
            // SAFETY: room for the one string asked for; `take` checks and frees it.
            let ok = unsafe { list.Next(&mut one, None) }.is_ok();
            match take(one[0]) {
                Some(s) if ok => out.push(s),
                _ => break,
            }
        }
        out
    }

    /// The checker for the window's language, if Windows has one.
    fn checker(locale: &str) -> Option<ISpellChecker> {
        // SAFETY: plain COM calls on a thread where COM is started (`Com`).
        unsafe {
            let factory: ISpellCheckerFactory =
                CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let installed = strings(factory.SupportedLanguages().ok()?, 500);
            let tag = super::pick(&dictionaries(locale, self::locale().as_deref()), &installed, locale)?;
            factory.CreateSpellChecker(&HSTRING::from(tag)).ok()
        }
    }

    pub fn available(locale: &str) -> bool {
        let _com = Com::start();
        // Named, so that it is released before COM stops: a temporary would outlive `_com`.
        let checker = checker(locale);
        checker.is_some()
    }

    pub fn check(text: &str, locale: &str) -> Vec<Misspelled> {
        let _com = Com::start();
        let mut out = Vec::new();
        let Some(checker) = checker(locale) else { return out };
        // SAFETY: COM calls on live interfaces; the out pointer is ours.
        unsafe {
            let Ok(errors) = checker.Check(&HSTRING::from(text)) else { return out };
            loop {
                let mut next = None;
                if errors.Next(&mut next).is_err() {
                    break;
                }
                let Some(e) = next else { break };
                // A word written twice is not a misspelling.
                if e.CorrectiveAction().is_ok_and(|a| a == CORRECTIVE_ACTION_DELETE) {
                    continue;
                }
                if let (Ok(start), Ok(length)) = (e.StartIndex(), e.Length()) {
                    out.push(Misspelled { start, length });
                }
            }
        }
        out
    }

    pub fn suggest(word: &str, locale: &str) -> Option<Vec<String>> {
        let _com = Com::start();
        let checker = checker(locale)?;
        let word = HSTRING::from(word);
        // SAFETY: COM calls on live interfaces; the strings are freed by `take`.
        unsafe {
            let mut first = None;
            let _ = checker.Check(&word).ok()?.Next(&mut first);
            // Some words come with one sure correction (REPLACE), not in the list.
            let sure = first?.Replacement().ok().and_then(take).filter(|s| !s.is_empty());
            let mut out: Vec<String> = sure.into_iter().collect();
            for s in checker.Suggest(&word).map(|l| strings(l, SUGGESTIONS)).unwrap_or_default() {
                if out.len() < SUGGESTIONS && !out.contains(&s) {
                    out.push(s);
                }
            }
            Some(out)
        }
    }
}

/// The first of `wanted` that is `installed`, else any variety of the same
/// language (es-AR for Spanish). Tags as Windows writes them ("en-GB").
#[cfg(any(windows, test))]
fn pick(wanted: &[String], installed: &[String], locale: &str) -> Option<String> {
    let has = |tag: &str| installed.iter().find(|i| i.eq_ignore_ascii_case(tag)).cloned();
    wanted.iter().find_map(|w| has(&w.replace('_', "-"))).or_else(|| {
        // Brazilian Portuguese only: Portugal's spelling differs.
        let any = !wanted.is_empty() && !locale.contains('-');
        installed.iter().find(|i| any && i.split('-').next() == Some(locale)).cloned()
    })
}

/// Enchant, the library WebKitGTK itself checks with (its package depends on
/// it). Loaded when needed: without it there are no corrections, nothing else.
#[cfg(target_os = "linux")]
mod system {
    use super::{dictionaries, Misspelled, SUGGESTIONS};
    use libloading::{Library, Symbol};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};

    pub fn locale() -> Option<String> {
        ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    type Ptr = *mut c_void;

    /// A broker and the dictionaries for one language, freed together.
    struct Dictionaries {
        lib: Library,
        broker: Ptr,
        dicts: Vec<Ptr>,
    }

    impl Dictionaries {
        fn open(locale: &str) -> Option<Dictionaries> {
            // SAFETY: enchant-2's documented C interface; the names and types below are its own.
            unsafe {
                let lib = Library::new("libenchant-2.so.2").ok()?;
                let init: Symbol<unsafe extern "C" fn() -> Ptr> = lib.get(b"enchant_broker_init\0").ok()?;
                let broker = init();
                if broker.is_null() {
                    return None;
                }
                let mut d = Dictionaries { lib, broker, dicts: Vec::new() };
                for tag in dictionaries(locale, self::locale().as_deref()) {
                    let request: Symbol<unsafe extern "C" fn(Ptr, *const c_char) -> Ptr> =
                        d.lib.get(b"enchant_broker_request_dict\0").ok()?;
                    let dict = request(broker, CString::new(tag).ok()?.as_ptr());
                    if !dict.is_null() {
                        d.dicts.push(dict);
                    }
                }
                (!d.dicts.is_empty()).then_some(d)
            }
        }

        /// Whether any of the dictionaries knows `word`, as WebKitGTK decides.
        fn knows(&self, word: &str) -> Option<bool> {
            // SAFETY: a live dictionary, and the word with its length in bytes.
            unsafe {
                let check: Symbol<unsafe extern "C" fn(Ptr, *const c_char, isize) -> c_int> =
                    self.lib.get(b"enchant_dict_check\0").ok()?;
                Some(self.dicts.iter().any(|d| check(*d, word.as_ptr().cast(), word.len() as isize) == 0))
            }
        }

        fn suggest(&self, word: &str) -> Option<Vec<String>> {
            // SAFETY: as above; the list holds `n` NUL-terminated strings and is freed by its dictionary, once.
            unsafe {
                let suggest: Symbol<unsafe extern "C" fn(Ptr, *const c_char, isize, *mut usize) -> *mut *mut c_char> =
                    self.lib.get(b"enchant_dict_suggest\0").ok()?;
                let free: Symbol<unsafe extern "C" fn(Ptr, *mut *mut c_char)> =
                    self.lib.get(b"enchant_dict_free_string_list\0").ok()?;
                let mut out: Vec<String> = Vec::new();
                for d in &self.dicts {
                    let mut n = 0usize;
                    let list = suggest(*d, word.as_ptr().cast(), word.len() as isize, &mut n);
                    if list.is_null() {
                        continue;
                    }
                    for i in 0..n {
                        let s = CStr::from_ptr(*list.add(i)).to_string_lossy().into_owned();
                        if out.len() < SUGGESTIONS && !out.contains(&s) {
                            out.push(s);
                        }
                    }
                    free(*d, list);
                }
                Some(out)
            }
        }
    }

    impl Drop for Dictionaries {
        fn drop(&mut self) {
            // SAFETY: each dictionary, then the broker they came from, freed once; `lib` goes last.
            unsafe {
                if let Ok(free) = self.lib.get::<unsafe extern "C" fn(Ptr, Ptr)>(b"enchant_broker_free_dict\0") {
                    for d in &self.dicts {
                        free(self.broker, *d);
                    }
                }
                if let Ok(free) = self.lib.get::<unsafe extern "C" fn(Ptr)>(b"enchant_broker_free\0") {
                    free(self.broker);
                }
            }
        }
    }

    pub fn available(locale: &str) -> bool {
        Dictionaries::open(locale).is_some()
    }

    /// WebKitGTK does the underlining.
    pub fn check(_text: &str, _locale: &str) -> Vec<Misspelled> {
        Vec::new()
    }

    pub fn suggest(word: &str, locale: &str) -> Option<Vec<String>> {
        let d = Dictionaries::open(locale)?;
        if d.knows(word)? {
            return None;
        }
        d.suggest(word)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    pub fn available(_locale: &str) -> bool {
        true
    }
    pub fn check(_text: &str, _locale: &str) -> Vec<super::Misspelled> {
        Vec::new()
    }
    pub fn suggest(_word: &str, _locale: &str) -> Option<Vec<String>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_of_the_window_picks_the_dictionaries() {
        assert_eq!(dictionaries("en", None), ["en_US", "en_GB"]);
        assert_eq!(dictionaries("fr", Some("en_US.UTF-8")), ["fr_FR"], "the window's language, not the computer's");
        assert_eq!(dictionaries("pt-BR", Some("pt_PT.UTF-8")), ["pt_BR"]);
        assert!(dictionaries("xx", Some("xx_XX")).is_empty());
    }

    #[test]
    fn the_computers_own_variety_is_asked_for_too() {
        assert_eq!(dictionaries("en", Some("en_ZA.UTF-8")), ["en_ZA", "en_US", "en_GB"]);
        assert_eq!(dictionaries("en", Some("en-GB")), ["en_GB", "en_US"], "as Windows writes it");
        assert_eq!(dictionaries("es", Some("es_AR.UTF-8@x")), ["es_AR", "es_ES", "es_MX"]);
        assert_eq!(dictionaries("en", Some("C.UTF-8")), ["en_US", "en_GB"]);
    }

    #[test]
    fn windows_uses_what_is_installed_for_the_language() {
        let installed = |tags: &[&str]| tags.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let pick = |locale: &str, system: &str, tags: &[&str]| {
            super::pick(&dictionaries(locale, Some(system)), &installed(tags), locale)
        };
        assert_eq!(pick("en", "en-ZA", &["en-US", "en-ZA"]).as_deref(), Some("en-ZA"));
        assert_eq!(pick("es", "en-ZA", &["en-US", "es-AR"]).as_deref(), Some("es-AR"), "any Spanish");
        assert_eq!(pick("es", "en-ZA", &["en-US"]), None, "never another language");
        assert_eq!(pick("pt-BR", "pt-PT", &["pt-PT"]), None, "Portugal's is not Brazil's");
        assert_eq!(pick("xx", "en-US", &["xx-XX"]), None);
    }

    /// The real service, where English is installed (Windows; Linux with a dictionary).
    #[test]
    fn a_misspelled_word_gets_corrections() {
        if !system::available("en") {
            eprintln!("no English dictionary on this computer: not checked");
            return;
        }
        assert_eq!(system::suggest("received", "en"), None);
        let s = system::suggest("recieved", "en").expect("misspelled");
        assert!(s.len() <= SUGGESTIONS && s.iter().any(|w| w == "received"), "{s:?}");
        #[cfg(windows)]
        {
            // UTF-16 offsets: the emoji before the word counts as two.
            assert_eq!(system::check("😀 the the recieved signal", "en"), [Misspelled { start: 11, length: 8 }]);
            assert!(system::check("the received signal", "en").is_empty());
        }
    }
}
