//! What stays on this device, and the page's URL. A cookie on the web, as the HTML pages had;
//! Rune's preferences file on the desktop.

use crate::route::Route;
use crate::theme::{Accent, Density, Home, TextSize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => t!("preference.theme-system"),
            Self::Light => t!("preference.theme-light"),
            Self::Dark => t!("preference.theme-dark"),
        }
    }

    pub fn parse(id: &str) -> Self {
        Self::ALL.into_iter().find(|theme| theme.id() == id).unwrap_or_default()
    }

    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// The URL bar is a copy of the state: when the browser refuses to change it, the app goes on.
pub fn follow(moved: Result<(), rune::OpenUrlError>) {
    if cfg!(target_arch = "wasm32")
        && let Err(e) = moved
    {
        eprintln!("cannot change the URL: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    use wasm_bindgen::JsCast;
    use web_sys::{HtmlDocument, window};

    use super::Route;

    fn document() -> Option<HtmlDocument> {
        window()?.document()?.dyn_into().ok()
    }

    fn read(name: &str) -> Option<String> {
        let cookies = document().and_then(|d| d.cookie().ok()).unwrap_or_default();
        let prefix = format!("bento_{name}=");
        cookies.split(';').find_map(|c| c.trim().strip_prefix(prefix.as_str()).map(str::to_owned))
    }

    fn write(name: &str, value: &str) {
        let cookie = format!("bento_{name}={value}; path=/; max-age=31536000; samesite=lax");
        // Without cookies nobody is signed in either, so there is nobody to tell.
        document().and_then(|d| d.set_cookie(&cookie).ok());
    }

    pub fn get(name: &str) -> Option<String> {
        read(name)
    }

    /// `value` is one of our own ids: letters, digits, `-` and `.`, which a cookie takes as they are.
    pub fn set(name: &str, value: &str) {
        write(name, value);
    }

    /// Where the app is served from, such as `https://bento.example`.
    pub fn origin() -> String {
        window().and_then(|w| w.location().origin().ok()).unwrap_or_default()
    }

    pub fn query() -> String {
        window().and_then(|w| w.location().search().ok()).unwrap_or_default()
    }

    pub fn current_route() -> Route {
        let url = window().and_then(|w| w.location().href().ok()).unwrap_or_default();
        Route::parse(&url)
    }

    /// Whether the address names no page.
    pub fn at_root() -> bool {
        window().and_then(|w| w.location().pathname().ok()).is_none_or(|path| path == "/")
    }

    /// `location.assign`, as Rune opens only web links and an application may wait at its own scheme.
    pub fn leave(url: &str, _: &mut rune::Tx) -> Result<(), String> {
        let location = window().ok_or("no window")?.location();
        location.assign(url).map_err(|e| format!("{e:?}"))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use rune::prefs::Prefs;

    use super::Route;

    fn prefs() -> Prefs {
        if rune::is_headless() || cfg!(test) { Prefs::memory() } else { Prefs::open("dev.bento.client") }
    }

    pub fn get(name: &str) -> Option<String> {
        prefs().get::<String>(name)
    }

    pub fn set(name: &str, value: &str) {
        if let Err(e) = prefs().set(name, value) {
            eprintln!("cannot keep {name}: {e}");
        }
    }

    pub fn query() -> String {
        String::new()
    }

    pub fn current_route() -> Route {
        Route::Issues
    }

    pub fn at_root() -> bool {
        true
    }

    pub fn leave(url: &str, tx: &mut rune::Tx) -> Result<(), String> {
        tx.open_url(url).map_err(|e| e.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
pub use platform::origin;
/// Why the provider someone chose did not sign them in, from the `problem` its way back left in the URL.
pub fn sign_in_problem() -> Option<String> {
    let query = platform::query();
    let code = query.trim_start_matches('?').split('&').find_map(|part| part.strip_prefix("problem="))?;
    bento_api::rules::sign_in_problem(code).map(str::to_owned)
}

/// The path of this site to open once signed in, as `/oauth/authorize` asks with `/login?next=`.
pub fn next() -> Option<String> {
    crate::route::query_value(&platform::query(), "next").filter(|next| bento_api::rules::safe_next(next))
}

pub use platform::{at_root, current_route, leave};

pub fn theme() -> ThemeChoice {
    platform::get("theme").map(|id| ThemeChoice::parse(&id)).unwrap_or_default()
}

pub fn set_theme(theme: ThemeChoice) {
    platform::set("theme", theme.id());
}

pub fn shortcuts() -> bool {
    on("shortcuts", true)
}

pub fn set_shortcuts(on: bool) {
    set_on("shortcuts", on);
}

/// A choice kept as `on` or `off`; `default` until one is made.
pub fn on(name: &str, default: bool) -> bool {
    platform::get(name).map_or(default, |value| value == "on")
}

pub fn set_on(name: &str, on: bool) {
    platform::set(name, if on { "on" } else { "off" });
}

pub fn get(name: &str) -> Option<String> {
    platform::get(name)
}

pub fn set(name: &str, value: &str) {
    platform::set(name, value);
}

/// The page the app opens on: the one the address names, or the one chosen as home.
pub fn first_route() -> Route {
    let home = match Home::parse(&get("home").unwrap_or_default()) {
        Home::MyIssues => Route::Issues,
        Home::Inbox => Route::Inbox,
        Home::Attention => Route::Attention,
        Home::Projects => Route::Projects,
    };
    // `/` is read as the issues of the person: nothing else is.
    Some(current_route()).filter(|route| *route != Route::Issues || !at_root()).unwrap_or(home)
}

/// The pages kept as favorites on this device, as their addresses.
pub fn favorites() -> Vec<String> {
    get("favorites").unwrap_or_default().split('|').filter(|url| !url.is_empty()).map(str::to_owned).collect()
}

pub fn accent() -> Accent {
    platform::get("accent").map(|id| Accent::parse(&id)).unwrap_or_default()
}

pub fn set_accent(accent: Accent) {
    platform::set("accent", accent.id());
}

pub fn density() -> Density {
    platform::get("density").map(|id| Density::parse(&id)).unwrap_or_default()
}

pub fn set_density(density: Density) {
    platform::set("density", density.id());
}

impl TextSize {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => t!("preference.size-small"),
            Self::Regular => t!("preference.size-regular"),
            Self::Large => t!("preference.size-large"),
            Self::Larger => t!("preference.size-larger"),
        }
    }
}

impl Home {
    pub fn label(self) -> &'static str {
        match self {
            Self::MyIssues => t!("shell.my-issues"),
            Self::Inbox => t!("route.inbox"),
            Self::Attention => t!("route.attention"),
            Self::Projects => t!("route.projects"),
        }
    }
}

impl Accent {
    pub fn label(self) -> &'static str {
        match self {
            Self::Umeboshi => t!("preference.accent-umeboshi"),
            Self::Indigo => t!("preference.accent-indigo"),
            Self::Matcha => t!("preference.accent-matcha"),
            Self::Sky => t!("preference.accent-sky"),
            Self::Kabocha => t!("preference.accent-kabocha"),
            Self::Sakura => t!("preference.accent-sakura"),
            Self::Nasu => t!("preference.accent-nasu"),
            Self::Graphite => t!("preference.accent-graphite"),
        }
    }
}

impl Density {
    pub fn label(self) -> &'static str {
        match self {
            Self::Comfortable => t!("preference.density-comfortable"),
            Self::Compact => t!("preference.density-compact"),
        }
    }
}
