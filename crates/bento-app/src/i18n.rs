//! The words of the app, in the language of who uses it (ADR-0029). `i18n/app/en.json` is the
//! reference: a key missing there fails the build, one missing in another language fails a test.

use rune_i18n::I18n;

include!(concat!(env!("OUT_DIR"), "/i18n.rs"));

pub static I18N: I18n = I18n::new(&CATALOG);

/// A message, with its `{{name}}` placeholders filled: `t!("key")`, `t!("key", name = value)`.
macro_rules! t {
    ($key:literal) => {{
        const KEY: rune_i18n::Key = rune_i18n::Key::named($crate::i18n::KEYS, $key);
        $crate::i18n::I18N.text(KEY)
    }};
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        const KEY: rune_i18n::Key = rune_i18n::Key::named($crate::i18n::KEYS, $key);
        $crate::i18n::I18N.format(KEY, &[$((stringify!($name), &$value as &dyn std::fmt::Display)),+])
    }};
}

/// A message that depends on a count, `{{count}}` in it: `tn!("key", n)`, `tn!("key", n, name = value)`.
macro_rules! tn {
    ($key:literal, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        const KEY: rune_i18n::PluralKey = rune_i18n::PluralKey::named($crate::i18n::PLURALS, $key);
        let count: usize = $count;
        let n = u64::try_from(count).unwrap_or(u64::MAX);
        $crate::i18n::I18N.plural_format(KEY, n, &[("count", &count as &dyn std::fmt::Display) $(, (stringify!($name), &$value as &dyn std::fmt::Display))*])
    }};
}

/// The languages one can choose, by id and name, each in its own language.
pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    I18N.locales().iter().map(|locale| (locale.id(), locale.label()))
}

/// Speaks the language chosen, or else the system's.
pub fn follow(chosen: Option<&str>) {
    let index = chosen
        .and_then(|id| I18N.find_locale(id))
        .unwrap_or_else(|| I18N.negotiate(system().iter().map(String::as_str)));
    // The language is the whole process's, and tests run side by side: theirs stays English.
    if cfg!(not(test)) {
        I18N.set_locale(index);
    }
}

/// The language spoken now, by id.
pub fn current() -> &'static str {
    I18N.locales().get(I18N.locale_untracked()).map_or("en", |locale| locale.id())
}

// Tests read English whatever the machine speaks.
#[cfg(not(test))]
fn system() -> Vec<String> {
    rune_i18n::system_languages()
}

#[cfg(test)]
fn system() -> Vec<String> {
    Vec::new()
}
