//! The icons of the interface, drawn on a 16px grid with a 1.4px stroke.

use rune::Icon;

macro_rules! icons {
    ($($name:ident = $body:literal;)*) => {
        $(pub static $name: Icon = Icon::svg(stringify!($name), concat!(
            r#"<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">"#,
            $body, "</svg>"
        ));)*
    };
}

icons! {
    BACK = r#"<path d="M9.5 4 5.5 8l4 4"/>"#;
    CHEVRON_DOWN = r#"<path d="m5 6.5 3 3 3-3"/>"#;
    CHEVRON_RIGHT = r#"<path d="m6 4 4 4-4 4"/>"#;
    CRUMB = r#"<path d="M10 4 6 8l4 4"/>"#;
    PLUS = r#"<path d="M8 3.5v9M3.5 8h9"/>"#;
    SEARCH = r#"<circle cx="7" cy="7" r="4.5"/><path d="m10.5 10.5 3 3"/>"#;
    COMPOSE = r#"<path d="M10 2.5H4.5a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2V6M12 1.5l2.5 2.5L9 9.5H6.5V7z"/>"#;
    INBOX = r#"<path d="M2.5 9.5h3l1 2h3l1-2h3M2.5 9.5 4 3.5h8l1.5 6v3h-11z"/>"#;
    ISSUES = r#"<circle cx="8" cy="8" r="5.5"/><circle cx="8" cy="8" r="2"/>"#;
    PROJECTS = r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2"/><path d="M2.5 6.5h11"/>"#;
    VIEWS = r#"<path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h7"/>"#;
    SETTINGS = r#"<path d="M2.5 5h6M12.5 5h1M2.5 11h1M7.5 11h6"/><circle cx="10.5" cy="5" r="1.75"/><circle cx="5.5" cy="11" r="1.75"/>"#;
    PROFILE = r#"<circle cx="8" cy="5.5" r="2.5"/><path d="M3 13.5c.6-2.4 2.6-3.5 5-3.5s4.4 1.1 5 3.5"/>"#;
    PREFERENCES = r#"<path d="M2.5 4.5h7M12.5 4.5h1M2.5 11.5h1M6.5 11.5h7"/><circle cx="11" cy="4.5" r="1.5"/><circle cx="5" cy="11.5" r="1.5"/>"#;
    WORKSPACES = r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1.2"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1.2"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1.2"/><rect x="9" y="9" width="4.5" height="4.5" rx="1.2"/>"#;
    WORKSPACE = r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.5"/><path d="M5.5 6h5M5.5 8.5h5M5.5 11h3"/>"#;
    TEAMS = r#"<circle cx="6" cy="5.5" r="2.25"/><path d="M1.75 13c.4-2.3 2.1-3.5 4.25-3.5S9.85 10.700 10.250 13M10.500 3.500a2.100 2.100 0 0 1 0 4M12 9.800c1.200.5 2 1.600 2.250 3.200"/>"#;
    STORAGE = r#"<ellipse cx="8" cy="4" rx="5.5" ry="2"/><path d="M2.5 4v8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2V4M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2"/>"#;
    // "No issues": the same target as `ISSUES`, with the thinner stroke of its 48px drawing.
    EMPTY = r#"<g stroke-width=".5"><circle cx="8" cy="8" r="5.67"/><circle cx="8" cy="8" r="2"/></g>"#;
}
