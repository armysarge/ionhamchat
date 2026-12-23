//! Spell check in the message box. WebView2 on Windows checks by itself.
//! WebKitGTK on Linux has its checker off until it is told to check, and in
//! which languages: here. The words are looked up in the dictionaries
//! installed on this computer (hunspell or aspell, through Enchant); nothing
//! is sent anywhere. The switch in Settings is the page's own `spellcheck`
//! attribute.

/// The dictionaries to ask for when the window is in `locale`: the computer's
/// own variety of that language (`system`, such as "en_GB.UTF-8"), then the
/// usual ones. A word any of them knows is right. WebKitGTK leaves out those
/// that are not installed.
#[cfg(any(target_os = "linux", test))]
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
        .filter(|s| s.split_once('_').is_some_and(|(lang, _)| lang == locale));
    own.into_iter().chain(usual.iter().copied().filter(|u| Some(*u) != own)).map(String::from).collect()
}

/// Check spelling in the window's language, now and whenever it changes.
#[cfg(target_os = "linux")]
#[tauri::command]
pub fn spell_language(window: tauri::WebviewWindow, locale: String) -> Result<(), String> {
    use webkit2gtk::{WebContextExt, WebViewExt};
    let system = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    let wanted = dictionaries(&locale, system.as_deref());
    window
        .with_webview(move |w| {
            let Some(context) = w.inner().context() else { return };
            context.set_spell_checking_languages(&wanted.iter().map(String::as_str).collect::<Vec<_>>());
            context.set_spell_checking_enabled(true);
            if context.spell_checking_languages().is_empty() {
                tracing::info!("no spelling dictionary is installed for {locale}");
            }
        })
        .map_err(|e| e.to_string())
}

/// Elsewhere the web view checks by itself: nothing to set.
#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub fn spell_language(locale: String) {
    let _ = locale;
}

#[cfg(test)]
mod tests {
    use super::dictionaries;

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
        assert_eq!(dictionaries("en", Some("en_GB.UTF-8")), ["en_GB", "en_US"]);
        assert_eq!(dictionaries("es", Some("es_AR.UTF-8@x")), ["es_AR", "es_ES", "es_MX"]);
        assert_eq!(dictionaries("en", Some("C.UTF-8")), ["en_US", "en_GB"]);
    }
}
