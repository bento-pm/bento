//! The icons of the interface, drawn on a 16px grid with a 1.4px stroke. What is over, given up or urgent is filled, its
//! mark cut out.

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
    CHEVRON_LEFT = r#"<path d="m10 4-4 4 4 4"/>"#;
    CRUMB = r#"<path d="M10 4 6 8l4 4"/>"#;
    STAR = r#"<path d="m8 2.5 1.6 3.4 3.7.5-2.7 2.6.7 3.7L8 10.9l-3.3 1.8.7-3.7-2.7-2.6 3.7-.5z"/>"#;
    STAR_ON = r#"<path d="m8 2.5 1.6 3.4 3.7.5-2.7 2.6.7 3.7L8 10.9l-3.3 1.8.7-3.7-2.7-2.6 3.7-.5z" fill="currentColor"/>"#;
    PLUS = r#"<path d="M8 3.5v9M3.5 8h9"/>"#;
    ATTACH = r#"<path d="m13 7.5-5.2 5.2a3 3 0 0 1-4.3-4.3l5.6-5.6a2 2 0 0 1 2.9 2.9L6.4 11.3a1 1 0 0 1-1.4-1.4L10 4.9"/>"#;
    SEARCH = r#"<circle cx="7" cy="7" r="4.5"/><path d="m10.5 10.5 3 3"/>"#;
    COMPOSE = r#"<path d="M10 2.5H4.5a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2V6M12 1.5l2.5 2.5L9 9.5H6.5V7z"/>"#;
    EDIT = r#"<path d="m10.5 3 2.5 2.5L6 12.5l-3 .5.5-3z"/>"#;
    INBOX = r#"<path d="M2.5 9.5h3l1 2h3l1-2h3M2.5 9.5 4 3.5h8l1.5 6v3h-11z"/>"#;
    ATTENTION = r#"<circle cx="8" cy="8" r="5.5"/><path d="M8 5.250v3.250M8 10.750v.010"/>"#;
    ISSUES = r#"<circle cx="8" cy="8" r="5.5"/><circle cx="8" cy="8" r="2"/>"#;
    CYCLE = r#"<path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M13.5 2.5v2.5H11"/><path d="M8 5.5V8l1.75 1.25"/>"#;
    INSIGHTS = r#"<path d="M2.5 13.5h11"/><path d="M4.5 11V8M8 11V4.5M11.5 11V6.5"/>"#;
    PROJECTS = r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2"/><path d="M2.5 6.5h11"/>"#;
    VIEWS = r#"<path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h7"/>"#;
    SETTINGS = r#"<path d="M2.5 5h6M12.5 5h1M2.5 11h1M7.5 11h6"/><circle cx="10.5" cy="5" r="1.75"/><circle cx="5.5" cy="11" r="1.75"/>"#;
    PROFILE = r#"<circle cx="8" cy="5.5" r="2.5"/><path d="M3 13.5c.6-2.4 2.6-3.5 5-3.5s4.4 1.1 5 3.5"/>"#;
    PREFERENCES = r#"<path d="M2.5 4.5h7M12.5 4.5h1M2.5 11.5h1M6.5 11.5h7"/><circle cx="11" cy="4.5" r="1.5"/><circle cx="5" cy="11.5" r="1.5"/>"#;
    WORKSPACES = r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1.2"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1.2"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1.2"/><rect x="9" y="9" width="4.5" height="4.5" rx="1.2"/>"#;
    WORKSPACE = r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.5"/><path d="M5.5 6h5M5.5 8.5h5M5.5 11h3"/>"#;
    TEAMS = r#"<circle cx="6" cy="5.5" r="2.25"/><path d="M1.75 13c.4-2.3 2.1-3.5 4.25-3.5S9.85 10.700 10.250 13M10.500 3.500a2.100 2.100 0 0 1 0 4M12 9.800c1.200.5 2 1.600 2.250 3.200"/>"#;
    NOBODY = r#"<circle cx="8" cy="8" r="6" stroke-dasharray="2 1.8"/><circle cx="8" cy="6.500" r="1.700"/><path d="M5 11.200c.6-1.300 1.700-1.900 3-1.900s2.400.6 3 1.900"/>"#;
    STATE_BACKLOG = r#"<circle cx="8" cy="8" r="5.500" stroke-dasharray="1.600 1.860"/>"#;
    STATE_UNSTARTED = r#"<circle cx="8" cy="8" r="5.500"/>"#;
    STATE_STARTED = r#"<circle cx="8" cy="8" r="5.500"/><path d="M8 5a3 3 0 0 1 0 6z" fill="currentColor" stroke="none"/>"#;
    STATE_COMPLETED = r#"<path d="M8 1.8a6.2 6.2 0 1 1 0 12.4A6.2 6.2 0 0 1 8 1.8zM4.77 8.73L7.23 11.19L11.36 6.6L10.24 5.6L7.17 9.01L5.83 7.67z" fill="currentColor" fill-rule="evenodd" stroke="none"/>"#;
    PAUSED = r#"<circle cx="8" cy="8" r="5.500"/><path d="M6.600 6v4M9.400 6v4"/>"#;
    MILESTONE = r#"<path d="M8 2.500 13.500 8 8 13.500 2.500 8z"/>"#;
    STATE_CANCELED = r#"<path d="M8 1.8a6.2 6.2 0 1 1 0 12.4A6.2 6.2 0 0 1 8 1.8zM8 8.99L6.37 10.62L5.38 9.63L7.01 8L5.38 6.37L6.37 5.38L8 7.01L9.63 5.38L10.62 6.37L8.99 8L10.62 9.63L9.63 10.62z" fill="currentColor" fill-rule="evenodd" stroke="none"/>"#;
    PRIORITY_NONE = r#"<path d="M3 8h1.500M7.250 8h1.500M11.500 8h1.500"/>"#;
    PRIORITY_URGENT = r#"<path d="M4.6 1.8h6.8a2.8 2.8 0 0 1 2.8 2.8v6.8a2.8 2.8 0 0 1-2.8 2.8H4.6a2.8 2.8 0 0 1-2.8-2.8V4.6a2.8 2.8 0 0 1 2.8-2.8zM7.2 4.4h1.6v4.7H7.2zM7.2 10.2h1.6v1.6H7.2z" fill="currentColor" fill-rule="evenodd" stroke="none"/>"#;
    PRIORITY_HIGH = r#"<path d="M4 10.500v2M8 7v5.500M12 3.500v9" stroke-width="2.200"/>"#;
    PRIORITY_MEDIUM = r#"<path d="M4 10.500v2M8 7v5.500" stroke-width="2.200"/><path d="M12 3.500v9" stroke-width="2.200" opacity=".3"/>"#;
    PRIORITY_LOW = r#"<path d="M4 10.500v2" stroke-width="2.200"/><path d="M8 7v5.500M12 3.500v9" stroke-width="2.200" opacity=".3"/>"#;
    FILTER = r#"<path d="M2.5 4.5h11M4.5 8h7M6.5 11.5h3"/>"#;
    DISPLAY = r#"<path d="M4 2.5v3M4 9.5v4M8 2.5v6M8 12.5v1M12 2.5v1M12 7.5v6"/><circle cx="4" cy="7.5" r="1.5"/><circle cx="8" cy="10.5" r="1.5"/><circle cx="12" cy="5.5" r="1.5"/>"#;
    TRASH = r#"<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5"/>"#;
    GIT = r#"<circle cx="4.5" cy="3.750" r="1.5"/><circle cx="4.5" cy="12.250" r="1.5"/><circle cx="11.5" cy="5.250" r="1.5"/><path d="M4.5 5.250v5.500M11.5 6.750c0 2-1.500 2.500-3.500 2.500-1.750 0-3.500 0-3.500 1.500"/>"#;
    OPEN_OUT = r#"<path d="M9.5 3h3.500v3.500M13 3 7.500 8.500M11.500 9.500V12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5.500a1 1 0 0 1 1-1h2.500"/>"#;
    LINK = r#"<path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2A2.5 2.5 0 0 0 9 3.5l-.7.7M9 7a2.5 2.5 0 0 0-3.5 0l-2 2A2.5 2.5 0 0 0 7 12.5l.7-.7"/>"#;
    MORE = r#"<circle cx="3.5" cy="8" r=".9" fill="currentColor"/><circle cx="8" cy="8" r=".9" fill="currentColor"/><circle cx="12.5" cy="8" r=".9" fill="currentColor"/>"#;
    CHEVRON_UP = r#"<path d="m5 9.5 3-3 3 3"/>"#;
    REPLY = r#"<path d="M6.5 4 3 7.5 6.5 11M3.5 7.5H9a4 4 0 0 1 4 4v1"/>"#;
    SNOOZE = r#"<circle cx="8" cy="8" r="5.5"/><path d="M8 5v3l2 1.500"/>"#;
    CLOSE = r#"<path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/>"#;
    CALENDAR = r#"<rect x="2.5" y="3.5" width="11" height="10" rx="2"/><path d="M2.5 7h11M5.5 2v3M10.5 2v3"/>"#;
    ESTIMATE = r#"<path d="M8 2.5 13.5 12.5h-11z"/>"#;
    LABEL = r#"<path d="M2.5 3.5v4l6 6 5-5-6-6h-4a1 1 0 0 0-1 1z"/><circle cx="5.5" cy="5.5" r=".75"/>"#;
    SIGN_IN = r#"<circle cx="5.5" cy="8" r="3"/><path d="M8.5 8H14v2.5M11.5 8v2"/>"#;
    DEVICES = r#"<rect x="1.75" y="3" width="9.5" height="7" rx="1.5"/><path d="M4.5 13h3.5"/><rect x="10" y="6.5" width="4.25" height="7" rx="1.2"/>"#;
    API = r#"<path d="M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5"/>"#;
    WEBHOOK = r#"<circle cx="8" cy="4.5" r="2"/><circle cx="4" cy="11.5" r="2"/><circle cx="12" cy="11.5" r="2"/><path d="M7 6.2 5 9.8M9 6.2l2 3.6M6 11.5h4"/>"#;
    SPARK = r#"<path d="M7 2.5l1.3 3.7L12 7.5 8.3 8.8 7 12.5 5.7 8.8 2 7.5l3.7-1.3zM12.5 10.5v3M11 12h3"/>"#;
    AGENT = r#"<rect x="3" y="5" width="10" height="8" rx="2"/><path d="M8 2.5V5M6 9h.01M10 9h.01M1.5 8.5v2M14.5 8.5v2"/>"#;
    AI = r#"<path d="M6.75 3.25c.5 2.9 1.35 3.75 4.25 4.25-2.9.5-3.75 1.35-4.25 4.25C6.25 8.85 5.4 8 2.5 7.5c2.9-.5 3.75-1.35 4.25-4.25zM12.25 10.75v3M10.75 12.25h3"/>"#;
    RUNNERS = r#"<rect x="2" y="3" width="12" height="10" rx="2"/><path d="m5 6 2 2-2 2M8.75 10h2.25"/>"#;
    MERGE = r#"<circle cx="4.5" cy="4" r="1.75"/><circle cx="4.5" cy="12" r="1.75"/><circle cx="11.5" cy="9" r="1.75"/><path d="M4.5 5.75v4.5M4.5 5.75C4.8 7.9 6.6 9 9.75 9"/>"#;
    MEMBERS = r#"<rect x="2" y="3" width="12" height="10" rx="2"/><circle cx="6" cy="6.75" r="1.25"/><path d="M4 10.5c.3-1 1.05-1.4 2-1.4s1.7.4 2 1.4M10.25 6.75h1.25M10.25 9.5h1.25"/>"#;
    EXTENSIONS = r#"<path d="M5.5 4.75v-.5a1.5 1.5 0 0 1 3 0v.5h2.25a1 1 0 0 1 1 1V8h.5a1.5 1.5 0 0 1 0 3h-.5v2a1 1 0 0 1-1 1H3.5a1 1 0 0 1-1-1V5.75a1 1 0 0 1 1-1z"/>"#;
    EMAIL = r#"<rect x="2" y="3.5" width="12" height="9" rx="2"/><path d="m2.5 5 5.5 4 5.5-4"/>"#;
    STORAGE = r#"<ellipse cx="8" cy="4" rx="5.5" ry="2"/><path d="M2.5 4v8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2V4M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2"/>"#;
    RECURRING = r#"<path d="M2.5 7A5.5 5.5 0 0 1 12.5 4.5M13.5 9a5.5 5.5 0 0 1-10 2.5"/><path d="M12.5 1.5v3h-3M3.5 14.5v-3h3"/>"#;
    // "No issues": the same target as `ISSUES`, with the thinner stroke of its 48px drawing.
    MENU = r#"<path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11"/>"#;
    INITIATIVE = r#"<circle cx="8" cy="8" r="5.8"/><circle cx="8" cy="8" r="2.6"/><path d="M8 1v2M8 13v2"/>"#;
    DOC = r#"<path d="M4 1.8h5.2L12.5 5v9.2H4z"/><path d="M9 1.8V5h3.5M6 8h4.5M6 10.8h4.5"/>"#;
    EMPTY = r#"<g stroke-width=".5"><circle cx="8" cy="8" r="5.67"/><circle cx="8" cy="8" r="2"/></g>"#;
}
