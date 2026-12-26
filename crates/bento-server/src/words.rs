//! The words of the emails, in the language of who gets them (ADR-0029). `i18n/en.json` is the reference; a key
//! another language lacks is said in English.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;

/// The languages of the app and of the emails, by id. English first: what the others fall back to.
pub const LANGUAGES: [&str; 2] = ["en", "fr"];

const CATALOGS: [&str; 2] = [include_str!("../i18n/en.json"), include_str!("../i18n/fr.json")];

static WORDS: LazyLock<Vec<HashMap<String, String>>> =
    LazyLock::new(|| CATALOGS.iter().map(|text| serde_json::from_str(text).unwrap_or_default()).collect());

/// A language the server knows, or None.
pub fn known(language: Option<&str>) -> Option<&'static str> {
    language.and_then(|id| LANGUAGES.iter().copied().find(|known| *known == id))
}

/// The message `key` in `language`, its `{{name}}` placeholders filled.
pub fn text(language: Option<&str>, key: &str, args: &[(&str, &dyn Display)]) -> String {
    let at = LANGUAGES.iter().position(|id| Some(*id) == language).unwrap_or(0);
    let found = |at: usize| WORDS.get(at).and_then(|words| words.get(key));
    let mut text = found(at).or_else(|| found(0)).cloned().unwrap_or_else(|| key.to_owned());
    for (name, value) in args {
        text = text.replace(&format!("{{{{{name}}}}}"), &value.to_string());
    }
    text
}

/// The form of `key` for `count`, `{{count}}` in it: `key.one` or `key.other`. French says one for 0 too.
pub fn plural(language: Option<&str>, key: &str, count: usize) -> String {
    let one = match known(language) {
        Some("fr") => count < 2,
        _ => count == 1,
    };
    let key = format!("{key}.{}", if one { "one" } else { "other" });
    text(language, &key, &[("count", &count)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_says_every_message() {
        let english = WORDS.first().unwrap();
        assert!(!english.is_empty());
        for (id, words) in LANGUAGES.iter().zip(WORDS.iter()) {
            let mut missing: Vec<&String> = english.keys().filter(|key| !words.contains_key(*key)).collect();
            missing.sort();
            assert!(missing.is_empty(), "{id} lacks {missing:?}");
            let extra: Vec<&String> = words.keys().filter(|key| !english.contains_key(*key)).collect();
            assert!(extra.is_empty(), "{id} has keys English does not: {extra:?}");
        }
    }

    #[test]
    fn a_message_is_in_the_language_asked_and_english_otherwise() {
        assert_eq!(text(Some("fr"), "hi", &[("name", &"Ann")]), "Bonjour Ann,");
        assert_eq!(text(Some("de"), "hi", &[("name", &"Ann")]), "Hi Ann,");
        assert_eq!(text(None, "hi-nobody", &[]), "Hi,");
        assert_eq!(plural(Some("fr"), "digest.subject", 0), "0 nouvelle notification dans Bento");
        assert_eq!(plural(None, "digest.subject", 0), "0 new notifications in Bento");
        assert_eq!(plural(None, "digest.subject", 1), "1 new notification in Bento");
    }
}
