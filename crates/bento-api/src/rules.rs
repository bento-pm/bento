//! What the server accepts. Clients check the same rules first, to answer at once.

pub const IMAGE_MAX: usize = 512 * 1024;

/// What the client draws them with is in its theme.
pub const COLORS: [&str; 8] = ["indigo", "blue", "teal", "green", "yellow", "orange", "red", "pink"];

/// What the clients offer for a label. The server takes any `#rrggbb`.
pub const LABEL_COLORS: [&str; 9] =
    ["#95a2b3", "#5e6ad2", "#26b5ce", "#4cb782", "#f2c94c", "#f2994a", "#eb5757", "#f7c8c1", "#bb87fc"];

pub const KEY_DAYS_MAX: u16 = 365;
pub const KEY_DAYS_INVALID: &str = "A key works from 1 to 365 days, or until it is revoked.";
pub const WEBHOOK_URL_MAX: usize = 2048;
pub const WEBHOOK_URL_INVALID: &str = "Enter a full URL, starting with https://, of 2048 characters at most.";
pub const GITHUB_LOGIN_INVALID: &str = "Enter the name of an organization as in its GitHub address, such as bento-pm.";
pub const WEBHOOK_EVENTS_MAX: usize = 50;
pub const WEBHOOK_EVENTS_INVALID: &str = "Name up to 50 events, such as issue.created, or none to send them all.";
pub const AGENT_SETTINGS_MAX: usize = 16 * 1024;
pub const RUNS_ON_MAX: usize = 16;
pub const AGENT_SETTINGS_INVALID: &str =
    "Settings must be a JSON object of 16 KB at most, and runs_on a list of up to 16 labels without spaces.";
pub const RUNS_ON_INVALID: &str = "runs_on is a list of up to 16 labels without spaces.";
pub const NAME_INVALID: &str = "Name must be between 1 and 64 characters.";
pub const TITLE_INVALID: &str = "Title must be between 1 and 255 characters, on one line.";
pub const CRITERIA_MAX: usize = 20;
pub const CRITERION_MAX: usize = 500;
pub const CRITERIA_INVALID: &str = "An issue has up to 20 criteria, each between 1 and 500 characters, on one line.";
pub const URL_KEY_INVALID: &str =
    "URL can use 2 to 32 lowercase letters, digits and dashes, and must start with a letter or digit.";
pub const URL_KEY_RESERVED: &str = "This URL is taken by one of Bento's own pages: pick another.";
/// The first part of the paths of Bento's own pages, and of the services that may share its address (ADR-0032): a
/// workspace's pages start with its URL, so none may be one of these.
pub const RESERVED_URL_KEYS: [&str; 28] = [
    "api",
    "app",
    "assets",
    "auth",
    "discord",
    "docs",
    "forgot-password",
    "git",
    "health",
    "inbox",
    "initiatives",
    "invite",
    "login",
    "mcp",
    "metrics",
    "my-issues",
    "needs-you",
    "oauth",
    "projects",
    "ready",
    "confirm-email",
    "reset-password",
    "settings",
    "shell",
    "sign-up",
    "slack",
    "users",
    "workspaces",
];
pub const TEAM_KEY_INVALID: &str = "Key can use 1 to 7 letters and digits, and must start with a letter.";
pub const COLOR_INVALID: &str = "A color must look like #5e6ad2.";
pub const COMMENT_INVALID: &str = "A comment must be between 1 and 10,000 characters.";
pub const PROJECT_UPDATE_INVALID: &str = "An update must be between 1 and 10,000 characters.";
pub const IMAGE_TOO_BIG: &str = "The image must be 512 KB or smaller.";
pub const IMAGE_UNKNOWN: &str = "The image must be a PNG, JPEG, WebP or GIF file.";
pub const FILE_NAME_INVALID: &str = "A file name must be between 1 and 255 characters, without a slash.";
/// MB an attachment may hold when the instance admin says nothing.
pub const ATTACHMENT_MAX_MB: u32 = 25;
/// The biggest image the server shows as an image: past it, it is only downloaded.
pub const PREVIEW_MAX: u64 = 4 * 1024 * 1024;
pub const ATTACHMENT_LIMIT_INVALID: &str = "The size limit of attachments must be between 1 and 1024 MB.";
pub const EMAIL_INVALID: &str = "Enter an email address, such as ann@example.com.";
pub const PASSWORD_INVALID: &str = "The password must be between 8 and 256 characters.";
pub const DOMAIN_INVALID: &str = "Enter email domains split by commas, such as example.com, example.org.";
/// What a sign-up hears when the domain of its email is not one the instance lets in.
pub const DOMAIN_REFUSED: &str = "This server only lets in some email domains, and not this one.";

pub const LANGUAGE_UNKNOWN: &str = "This server does not speak this language.";

pub const ISSUER_INVALID: &str = "The issuer must start with https://, such as https://accounts.google.com.";
pub const CLIENT_ID_INVALID: &str = "Enter the client ID the provider gave you.";
pub const CLIENT_SECRET_INVALID: &str = "Enter the client secret the provider gave you.";

/// Why a sign-in with a provider failed: what goes in the URL of the login screen, and what it then says.
/// Only the code travels, so a link cannot make the screen say anything else.
pub const SIGN_IN_PROBLEMS: [(&str, &str); 6] = [
    ("cancelled", "The sign-in was cancelled."),
    ("expired", "The sign-in took too long, or was started in another browser. Try again."),
    ("unverified", "The provider did not confirm your email address, so your account could not be found."),
    ("taken", "An account already uses your email address. Log in with your password, or ask an admin."),
    ("no_account", "You have no account here yet. Ask a workspace admin to invite you."),
    ("failed", "The sign-in with the provider failed. Try again, or ask an admin."),
];

/// What the login screen says for a code of `SIGN_IN_PROBLEMS`.
pub fn sign_in_problem(code: &str) -> Option<&'static str> {
    SIGN_IN_PROBLEMS.iter().find(|(problem, _)| *problem == code).map(|(_, words)| *words)
}

/// Where a sign-in may come back to: a path of this site. `//host` and `/\\host` are other sites to a browser.
pub fn safe_next(next: &str) -> bool {
    next.len() <= 2048
        && next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.contains(char::is_control)
}

/// `issuer` is already trimmed. Plain HTTP would show the client secret to the network, so only this machine may
/// use it.
pub fn valid_issuer(issuer: &str) -> bool {
    let host = |rest: &str| rest.split(['/', ':']).next().unwrap_or_default().to_owned();
    let safe = match issuer.split_once("://") {
        Some(("https", rest)) => !host(rest).is_empty(),
        Some(("http", rest)) => matches!(host(rest).as_str(), "localhost" | "127.0.0.1"),
        _ => false,
    };
    safe && issuer.len() <= 255 && !issuer.contains(['?', '#', '@']) && !issuer.contains(char::is_whitespace)
}

/// `subject.what_happened`, such as `issue.created`.
pub fn valid_event_name(name: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    name.len() <= 64 && name.split_once('.').is_some_and(|(subject, what)| part(subject) && part(what))
}

/// A label of a runner, or its name: 1 to 64 characters, no space.
pub fn valid_runner_label(label: &str) -> bool {
    (1..=64).contains(&label.len()) && !label.contains(char::is_whitespace)
}

/// What an agent's runners are handed. `runs_on` names the labels, or the runner, that may take its sessions.
pub fn valid_agent_settings(settings: &serde_json::Map<String, serde_json::Value>) -> bool {
    let label = |l: &serde_json::Value| l.as_str().is_some_and(valid_runner_label);
    let runs_on = match settings.get("runs_on") {
        None => true,
        Some(serde_json::Value::Array(labels)) => labels.len() <= RUNS_ON_MAX && labels.iter().all(label),
        Some(_) => false,
    };
    runs_on && serde_json::to_vec(settings).is_ok_and(|bytes| bytes.len() <= AGENT_SETTINGS_MAX)
}

/// Steps a runner sends at once, and the text of one.
pub const STEPS_MAX: usize = 100;
pub const STEP_TEXT_MAX: usize = 16 * 1024;
pub const SESSION_TEXT_MAX: usize = 4096;
pub const STEPS_INVALID: &str = "Send 1 to 100 steps, each with a kind and at most 16 KiB of text.";
pub const SESSION_REPORT_INVALID: &str = "A field is too long, or not valid.";
pub const EVIDENCE_INVALID: &str = "Send 1 to 20 proofs, each about another criterion, with at most 4 KiB of text that \
                                    says what was done and seen, an http or https URL, and a commit without spaces.";
/// Choices a waiting session offers, and the length of one.
pub const CHOICES_MAX: usize = 16;
pub const CHOICE_MAX: usize = 200;

/// A step: a kind such as `message` or `tool`, and its text.
pub fn valid_step(kind: &str, text: Option<&str>, tool: Option<&str>) -> bool {
    (1..=32).contains(&kind.len())
        && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && text.is_none_or(|t| t.len() <= STEP_TEXT_MAX)
        && tool.is_none_or(|t| (1..=128).contains(&t.len()))
}

/// The name of an account in its GitHub addresses.
pub fn valid_github_login(login: &str) -> bool {
    (1..=39).contains(&login.len())
        && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !login.starts_with('-')
}

/// `url` is already trimmed. The server also refuses addresses of a private network.
pub fn valid_webhook_url(url: &str) -> bool {
    url.len() <= WEBHOOK_URL_MAX
        && (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(char::is_whitespace)
}

pub const LINK_TITLE_MAX: usize = 500;
pub const LINK_INVALID: &str = "Give an http or https URL, and at most 500 characters of title; a page has no state.";

/// `url` is already trimmed. Any address: a link is only shown, the server never opens it.
pub fn valid_link_url(url: &str) -> bool {
    valid_webhook_url(url) && url.split_once("://").is_some_and(|(_, rest)| !rest.is_empty())
}

pub const LINK_COMMITS_MAX: usize = 300;
pub const INSTRUCTIONS_MAX: usize = 16 * 1024;
pub const INSTRUCTIONS_INVALID: &str = "Instructions take 16 KiB at most.";
pub const BRANCH_INVALID: &str = "A branch has 255 characters at most, no space, and does not start with a dash.";

/// A runner gives it to git: a leading dash would read as an option.
pub fn valid_branch(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub const COMMIT_INVALID: &str = "Give commits as they are written, without spaces: 100 characters and 300 at most.";

/// Opaque: how a commit is named is up to the forge.
pub fn valid_commit(sha: &str) -> bool {
    !sha.is_empty() && sha.len() <= 100 && sha.chars().all(|c| c.is_ascii_graphic())
}

/// A million US dollars.
pub const MERGE_RULES_MAX: usize = 50;
/// Of a rule, and of the paths that need a person.
pub const MERGE_PATHS_MAX: usize = 100;
pub const MERGE_LINES_MAX: i32 = 100_000;
pub const MERGE_RULE_INVALID: &str =
    "A rule has a name, one agent, one label and one path at least, and a number of lines from 1 to 100000.";
pub const MERGE_PATH_INVALID: &str =
    "A path is written from the root of the repository, in plain letters, such as docs/** or **/*.md.";

pub const BUDGET_MICROS_MAX: i64 = 1_000_000_000_000;
pub const BUDGET_INVALID: &str = "A limit is more than nothing, and a million dollars at most.";
pub const BUDGET_RUNNING_MAX: i32 = 1000;
pub const BUDGET_RUNNING_INVALID: &str = "Let 1 to 1000 sessions run at once.";

pub const MODEL_MAX: usize = 100;
pub const MODEL_INVALID: &str = "A model is named in 100 characters at most.";
pub const RESULTS_DAYS_MAX: u16 = 366;
pub const RESULTS_DAYS_INVALID: &str = "Ask for the results of 1 to 366 days.";

pub const WHY_COMMITS_MAX: usize = 20;
pub const WHY_COMMITS_INVALID: &str = "Ask about 1 to 20 commits, by their whole ids, with commas between them.";

pub const DECISIONS_MAX: usize = 10;
pub const DECISION_MAX: usize = 1024;
pub const DECISIONS_INVALID: &str =
    "Send 10 decisions at most, each with what was decided and why, and at most 1 KiB of text in all.";

pub const MERGE_REFUSAL_MAX: usize = 1000;
pub const MERGE_REFUSAL_INVALID: &str = "Say why, in 1000 characters at most.";

pub const REVIEW_NOTES_MAX: usize = 100;
pub const REVIEW_NOTES_INVALID: &str = "A review has up to 100 notes, each with a file, a line from 1, and a text.";
pub const REVIEW_EMPTY: &str = "Say what to change, in the text or in a note.";
pub const REVIEW_TOO_LONG: &str = "A review and its notes take 16 KiB at most.";

pub fn valid_review_note(note: &crate::ReviewNote) -> bool {
    let path = &note.path;
    let named = !path.trim().is_empty() && path.len() <= 1024 && !path.chars().any(char::is_control);
    named && note.line > 0 && !note.text.trim().is_empty()
}

pub const REPOSITORY_INVALID: &str = "Give a provider, a repository such as owner/name, and a number from 1.";
pub const FORGES_MAX: usize = 50;
pub const FORGES_INVALID: &str =
    "Give at most 50 hosts, each once, such as git.example.com, and a provider other than other.";

/// `repository` is already trimmed: `owner/name`, or deeper for a group, as a forge names it.
pub fn valid_repository(repository: &str) -> bool {
    (1..=200).contains(&repository.len())
        && !repository.contains(char::is_whitespace)
        && !repository.starts_with('/')
        && !repository.ends_with('/')
}

pub const REPOSITORIES_MAX: usize = 20;
pub const REPOSITORY_ADDRESS_MAX: usize = 500;

/// Why the repositories of a project are refused. It never repeats the address: it may hold a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepositoryRefusal {
    TooLong,
    Spaces,
    Scheme,
    Credentials,
    Host,
    Path,
    Twice,
    TooMany,
}

impl RepositoryRefusal {
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooLong => "The address of a repository takes 500 characters at most.",
            Self::Spaces => "The address of a repository has no spaces or line breaks.",
            Self::Scheme => "The address of a repository starts with https://, git@ or ssh://git@.",
            Self::Credentials => {
                "Take the user, password or token out of the address: everyone in the project sees it."
            }
            Self::Host => "The address of a repository names its host, such as github.com.",
            Self::Path => "The address of a repository ends with its owner and name, such as github.com/owner/name.",
            Self::Twice => "This repository is already on the project. Its HTTPS and SSH addresses are the same one.",
            Self::TooMany => "A project has 20 repositories at most.",
        }
    }
}

/// What the address of a git repository says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// Lowercase, without a port.
    pub host: String,
    /// `owner/name`, or deeper for a group, without `.git`.
    pub path: String,
    /// Where a browser opens it. Always `https`, and built from checked parts.
    pub web: String,
}

impl Repository {
    /// By HTTPS or SSH, on any port. Forges do not tell cases apart.
    fn is(&self, other: &Self) -> bool {
        self.host == other.host && self.path.eq_ignore_ascii_case(&other.path)
    }
}

/// Reads an address, already trimmed: `https://host/owner/name`, `git@host:owner/name` or
/// `ssh://git@host/owner/name`, each with or without `.git`.
pub fn repository(address: &str) -> Result<Repository, RepositoryRefusal> {
    use RepositoryRefusal::{Credentials, Host, Path, Scheme, Spaces, TooLong};
    if address.len() > REPOSITORY_ADDRESS_MAX {
        return Err(TooLong);
    }
    if address.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return Err(Spaces);
    }
    let (https, user, at, path) = if let Some((scheme, rest)) = address.split_once("://") {
        let https = scheme.eq_ignore_ascii_case("https");
        if !https && !scheme.eq_ignore_ascii_case("ssh") {
            return Err(Scheme);
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, at) = authority.rsplit_once('@').map_or((None, authority), |(user, at)| (Some(user), at));
        (https, user, at, path)
    } else {
        let (user, rest) = address.split_once('@').ok_or(Scheme)?;
        let (at, path) = rest.split_once(':').unwrap_or((rest, ""));
        (false, Some(user), at, path)
    };
    match user {
        None if https => {}
        Some("git") if !https => {}
        Some(user) if https || user.contains(':') => return Err(Credentials),
        _ => return Err(Scheme),
    }
    let (host, port) = at.split_once(':').map_or((at, None), |(host, port)| (host, Some(port)));
    let port_valid = |port: &str| port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0);
    let host = host.to_ascii_lowercase();
    if !valid_host(&host) || !port.is_none_or(port_valid) {
        return Err(Host);
    }
    // Where these forges answer SSH on port 443, which has no pages.
    let host = match host.as_str() {
        "ssh.github.com" => "github.com".to_owned(),
        "altssh.gitlab.com" => "gitlab.com".to_owned(),
        "altssh.bitbucket.org" => "bitbucket.org".to_owned(),
        _ => host,
    };
    let given = path.strip_suffix('/').unwrap_or(path);
    let path = given.strip_suffix(".git").unwrap_or(given);
    let part_valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part.starts_with('-')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~+".contains(&b))
    };
    if !path.contains('/') || !path.split('/').all(part_valid) {
        return Err(Path);
    }
    // The port of SSH is not that of the pages. An HTTPS address keeps its `.git`, which some hosts need.
    let web = match port {
        Some(port) if https => format!("https://{host}:{port}/{given}"),
        _ if https => format!("https://{host}/{given}"),
        _ => format!("https://{host}/{path}"),
    };
    Ok(Repository { path: path.to_owned(), web, host })
}

/// The repositories of a project, each once, by their addresses already trimmed.
pub fn repositories(addresses: &[String]) -> Result<Vec<Repository>, RepositoryRefusal> {
    if addresses.len() > REPOSITORIES_MAX {
        return Err(RepositoryRefusal::TooMany);
    }
    let mut read: Vec<Repository> = Vec::with_capacity(addresses.len());
    for address in addresses {
        let one = repository(address)?;
        if read.iter().any(|other| other.is(&one)) {
            return Err(RepositoryRefusal::Twice);
        }
        read.push(one);
    }
    Ok(read)
}

/// `host` is already trimmed and lowercase: a name with no scheme, port or path.
pub fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
}

/// `name` is already trimmed: the last part of a path, as a browser or a file dialog gives it.
pub fn valid_file_name(name: &str) -> bool {
    (1..=255).contains(&name.chars().count())
        && !name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
        && name != "."
        && name != ".."
}

/// What the type of a file is, by its extension, for what the server says of it. Anything else is plain bytes.
pub fn content_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Whether an attachment is an image shown in place, at `…/preview`.
pub fn has_preview(content_type: &str, size: u64) -> bool {
    matches!(content_type, "image/png" | "image/jpeg" | "image/gif" | "image/webp") && size <= PREVIEW_MAX
}

/// `email` is already trimmed and in lower case. Only its shape: whether it reaches someone is theirs to know.
/// The domains of a comma-separated list, lowercase and without a leading `@`. `None` when one is not a domain.
pub fn domains(list: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    for domain in list.split([',', ' ', '\n']).map(|d| d.trim().trim_start_matches('@').to_lowercase()) {
        if domain.is_empty() || found.contains(&domain) {
            continue;
        }
        let label =
            |l: &str| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if domain.len() > 253 || domain.split('.').count() < 2 || !domain.split('.').all(label) {
            return None;
        }
        found.push(domain);
    }
    Some(found)
}

pub fn valid_email(email: &str) -> bool {
    let Some((name, domain)) = email.split_once('@') else { return false };
    let clean = |part: &str| !part.is_empty() && !part.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@');
    email.len() <= 254
        && clean(name)
        && clean(domain)
        && domain.split('.').count() >= 2
        && !domain.split('.').any(str::is_empty)
}

pub fn valid_password(password: &str) -> bool {
    (8..=256).contains(&password.chars().count())
}

/// A day of the calendar written as `2026-12-31`.
pub fn valid_day(day: &str) -> bool {
    let digits = day.len() == 10 && day.bytes().enumerate().all(|(at, b)| (at == 4 || at == 7) == (b == b'-'));
    let mut parts = day.split('-').map(|part| part.parse::<u16>().ok());
    let (Some(Some(year)), Some(Some(month)), Some(Some(day))) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    digits && (1..=last).contains(&day)
}

/// `name` is already trimmed.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 64
}

/// `title` is already trimmed.
pub fn valid_title(title: &str) -> bool {
    !title.is_empty() && title.chars().count() <= 255 && !title.chars().any(char::is_control)
}

/// `text` is already trimmed.
pub fn valid_criterion(text: &str) -> bool {
    !text.is_empty() && text.chars().count() <= CRITERION_MAX && !text.chars().any(char::is_control)
}

/// Or the text of a project update. `body` is already trimmed.
pub fn valid_comment(body: &str) -> bool {
    !body.is_empty() && body.chars().count() <= 10_000
}

pub fn valid_hex_color(color: &str) -> bool {
    let b = color.as_bytes();
    b.len() == 7
        && b.first() == Some(&b'#')
        && b.iter().skip(1).all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

pub fn valid_url_key(key: &str) -> bool {
    let b = key.as_bytes();
    (2..=32).contains(&b.len())
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

pub fn reserved_url_key(key: &str) -> bool {
    RESERVED_URL_KEYS.contains(&key)
}

/// The URL of a workspace named `name`, when none is typed: never a reserved one.
pub fn url_key_of(name: &str) -> String {
    let slug = slugify(name);
    if reserved_url_key(&slug) { format!("{slug}-workspace") } else { slug }
}

/// `key` is already in capitals.
pub fn valid_team_key(key: &str) -> bool {
    key.len() <= 7
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// "Engineering" → "ENG". Falls back to "TEAM" when the name does not start with a letter.
pub fn suggest_team_key(name: &str) -> String {
    let key: String =
        name.to_lowercase().chars().map(without_accent).filter(char::is_ascii_alphanumeric).take(3).collect();
    let key = key.to_ascii_uppercase();
    if valid_team_key(&key) { key } else { "TEAM".into() }
}

fn without_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// "My Team!" → "my-team". Falls back to "workspace" when nothing usable is left.
pub fn slugify(name: &str) -> String {
    let slug = dashed(name, 32);
    if slug.len() < 2 { "workspace".into() } else { slug }
}

/// "Réparer l'accès!" → "reparer-l-acces": lowercase letters, digits and dashes, `max` at most. Maybe empty.
pub fn dashed(text: &str, max: usize) -> String {
    let mut slug = String::new();
    for c in text.to_lowercase().chars().map(without_accent) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.truncate(max);
    slug.trim_end_matches('-').to_owned()
}

/// What stands in for a missing photo or logo.
pub fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect()
}

/// Content type from the file's first bytes, never from what the sender claims. No SVG: it can carry script.
pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// The content type of an image the server would take, or why it would not.
pub fn check_image(data: &[u8]) -> Result<&'static str, &'static str> {
    if data.len() > IMAGE_MAX {
        return Err(IMAGE_TOO_BIG);
    }
    sniff_image(data).ok_or(IMAGE_UNKNOWN)
}

/// The issue keys a text names, such as `ENG-12`: letters and digits that start with a letter, a dash, a number.
pub fn issue_keys(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        for (at, _) in word.match_indices('-') {
            let (team, number) =
                (word.get(..at).unwrap_or_default(), word.get(at.saturating_add(1)..).unwrap_or_default());
            let team = team.rsplit('-').next().unwrap_or_default();
            let number: String = number.chars().take_while(char::is_ascii_digit).collect();
            let starts = team.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
            if starts && team.len() <= 10 && !number.is_empty() {
                let key = format!("{}-{number}", team.to_ascii_uppercase());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_makes_a_harmless_name() {
        for (title, name) in [
            ("\"; rm -rf ~ #", "eng-42-rm-rf"),
            ("Réparer l'accès", "eng-42-reparer-l-acces"),
            ("../../etc/passwd", "eng-42-etc-passwd"),
            ("修正", "eng-42"),
        ] {
            assert_eq!(dashed(&format!("ENG-42 {title}"), 50), name);
        }
        let long = dashed(&"a b ".repeat(40), 50);
        assert!(long.len() <= 50 && !long.ends_with('-'), "{long}");
    }

    #[test]
    fn a_sign_in_comes_back_only_to_a_path_of_this_site() {
        for good in ["/", "/oauth/consent?request=ab12", "/acme/issue/ENG-1"] {
            assert!(safe_next(good), "{good}");
        }
        for bad in ["", "https://evil.example/", "//evil.example", "/\\evil.example", "evil", "/a\nb", "javascript:x"] {
            assert!(!safe_next(bad), "{bad}");
        }
        assert!(!safe_next(&format!("/{}", "a".repeat(2048))));
    }

    #[test]
    fn agent_settings_are_an_object_whose_runs_on_lists_labels() {
        let settings = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
        assert!(valid_agent_settings(&settings(serde_json::json!({}))));
        assert!(valid_agent_settings(&settings(serde_json::json!({ "runs_on": ["linux", "gpu"], "pipeline": "x" }))));
        assert!(!valid_agent_settings(&settings(serde_json::json!({ "runs_on": "linux" }))));
        assert!(!valid_agent_settings(&settings(serde_json::json!({ "runs_on": ["two words"] }))));
        assert!(!valid_agent_settings(&settings(serde_json::json!({ "runs_on": [""] }))));
        assert!(!valid_agent_settings(&settings(serde_json::json!({ "runs_on": vec!["a"; 17] }))));
        assert!(!valid_agent_settings(&settings(serde_json::json!({ "big": "x".repeat(AGENT_SETTINGS_MAX) }))));
    }

    #[test]
    fn a_repository_is_read_by_https_and_ssh() {
        for (address, host, path, web) in [
            ("https://github.com/o/r", "github.com", "o/r", "https://github.com/o/r"),
            ("HTTPS://GitHub.com/O/r.git", "github.com", "O/r", "https://github.com/O/r.git"),
            ("https://github.com/o/r/", "github.com", "o/r", "https://github.com/o/r"),
            ("https://git.example:3000/o/r", "git.example", "o/r", "https://git.example:3000/o/r"),
            ("https://git.sr.ht/~me/my_repo.rs", "git.sr.ht", "~me/my_repo.rs", "https://git.sr.ht/~me/my_repo.rs"),
            ("git@gitlab.com:group/sub/r.git", "gitlab.com", "group/sub/r", "https://gitlab.com/group/sub/r"),
            ("git@Codeberg.org:o/r", "codeberg.org", "o/r", "https://codeberg.org/o/r"),
            ("ssh://git@git.example:2222/o/r.git", "git.example", "o/r", "https://git.example/o/r"),
            ("ssh://git@ssh.github.com:443/o/r.git", "github.com", "o/r", "https://github.com/o/r"),
        ] {
            let read = Repository { host: host.into(), path: path.into(), web: web.into() };
            assert_eq!(repository(address), Ok(read), "{address}");
        }
    }

    #[test]
    fn a_repository_is_refused_with_its_reason() {
        use RepositoryRefusal::{Credentials, Host, Path, Scheme, Spaces, TooLong, TooMany, Twice};
        let long = format!("https://github.com/o/{}", "r".repeat(REPOSITORY_ADDRESS_MAX));
        for (address, why) in [
            ("", Scheme),
            ("github.com/o/r", Scheme),
            ("http://github.com/o/r", Scheme),
            ("git://github.com/o/r", Scheme),
            ("file:///etc/passwd", Scheme),
            ("javascript://github.com/o/r", Scheme),
            ("ext::sh -c id", Spaces),
            ("://github.com/o/r", Scheme),
            ("ssh://github.com/o/r", Scheme),
            ("ssh://root@github.com/o/r", Scheme),
            ("me@github.com:o/r", Scheme),
            ("https://user:token@github.com/o/r", Credentials),
            ("https://token@github.com/o/r", Credentials),
            ("https://git@github.com/o/r", Credentials),
            ("https://@github.com/o/r", Credentials),
            ("https://github.com\\@evil.example/o/r", Credentials),
            ("https://github.com?@evil.example/o/r", Credentials),
            ("ssh://git:secret@github.com/o/r", Credentials),
            ("git:secret@github.com:o/r", Credentials),
            ("https:///o/r", Host),
            ("ssh://git@-oProxyCommand=id/o/r", Host),
            ("git@-oProxyCommand:o/r", Host),
            ("https://[::1]/o/r", Host),
            ("https://github.com:0/o/r", Host),
            ("https://github.com:+80/o/r", Host),
            ("https://github.com:/o/r", Host),
            ("https://github.com:99999/o/r", Host),
            ("https://g\u{456}thub.com/o/r", Host),
            ("https://github.com", Path),
            ("https://github.com/o", Path),
            ("https://github.com//r", Path),
            ("https://github.com/o/.git", Path),
            ("https://github.com/o/../r", Path),
            ("https://github.com/o/r?token=x", Path),
            ("https://github.com/o/r#readme", Path),
            ("https://github.com/o/r%0a", Path),
            ("https://github.com/o/r\u{202e}", Path),
            ("https://gitlab.com/g/r/-/merge_requests/2", Path),
            ("git@github.com", Path),
            ("git@github.com:/etc/passwd", Path),
            ("https://github.com/o/r r", Spaces),
            ("https://github.com/o/r\nx", Spaces),
            ("https://github.com/o/r\0", Spaces),
            (long.as_str(), TooLong),
        ] {
            assert_eq!(repository(address), Err(why), "{address:?}");
        }
        let list = |addresses: &[&str]| repositories(&addresses.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(list(&["https://github.com/o/r", "https://gitlab.com/o/r"]).map(|l| l.len()), Ok(2));
        for same in ["https://github.com/o/r", "git@github.com:O/R.git", "ssh://git@ssh.github.com:443/o/r/"] {
            assert_eq!(list(&["https://github.com/o/r.git", same]), Err(Twice), "{same}");
        }
        let many: Vec<String> = (0..=REPOSITORIES_MAX).map(|n| format!("https://github.com/o/r{n}")).collect();
        assert_eq!(repositories(&many), Err(TooMany));
    }

    #[test]
    fn webhooks_name_events_and_full_urls() {
        assert!(valid_event_name("issue.created") && valid_event_name("api_key.revoked"));
        assert!(valid_repository("o/r") && valid_repository("group/sub/r"));
        assert!(!valid_repository("") && !valid_repository("/o/r") && !valid_repository("o r"));
        assert!(valid_host("git.example.com") && valid_host("localhost"));
        assert!(
            !valid_host("Git.example")
                && !valid_host("git.example:3000")
                && !valid_host("https://g")
                && !valid_host("")
        );
        for bad in ["issue", "issue.", ".created", "Issue.created", "issue.created.now", "issue.*", ""] {
            assert!(!valid_event_name(bad), "{bad}");
        }
        assert!(valid_webhook_url("https://example.com/hook"));
        for bad in ["example.com", "ftp://x", "https://a b", &format!("https://{}", "a".repeat(2048))] {
            assert!(!valid_webhook_url(bad), "{bad}");
        }
    }

    #[test]
    fn an_issuer_is_https_or_this_machine() {
        for good in ["https://accounts.google.com", "https://id.b.c:8443/realms/x", "http://localhost:5556/dex"] {
            assert!(valid_issuer(good), "{good}");
        }
        for bad in [
            "",
            "id.b.c",
            "https://",
            "http://id.b.c",
            "http://localhost.evil.com",
            "http://localhost@evil.com",
            "https://id.b.c?x=1",
            "https://id .b.c",
            "file:///etc",
        ] {
            assert!(!valid_issuer(bad), "{bad}");
        }
    }

    #[test]
    fn small_raster_images_have_a_preview() {
        assert!(has_preview("image/png", PREVIEW_MAX));
        assert!(!has_preview("image/png", PREVIEW_MAX + 1));
        assert!(!has_preview("image/svg+xml", 10), "an SVG can hold a script");
        assert!(!has_preview("text/html", 10));
    }

    #[test]
    fn domains_are_read_from_a_list() {
        assert_eq!(domains(" Example.com, @b.org\nexample.com ,"), Some(vec!["example.com".into(), "b.org".into()]));
        assert_eq!(domains(""), Some(Vec::new()));
        for bad in ["localhost", "a..b", "ex ample.com, b@c.d", "a_b.com"] {
            assert_eq!(domains(bad), None, "{bad}");
        }
    }

    #[test]
    fn emails_and_passwords() {
        for good in ["ann@example.com", "a.b+c@mail.example.org"] {
            assert!(valid_email(good), "{good}");
        }
        for bad in ["", "ann", "ann@", "@example.com", "ann@example", "ann@@example.com", "a n@example.com", "ann@.com"]
        {
            assert!(!valid_email(bad), "{bad}");
        }
        assert!(valid_password("12345678") && !valid_password("1234567") && !valid_password(&"x".repeat(257)));
    }

    #[test]
    fn slugs_and_keys() {
        assert_eq!(slugify("My Team!"), "my-team");
        assert_eq!(slugify("  Équipe  Core  "), "equipe-core");
        assert_eq!(slugify("!"), "workspace");
        assert_eq!(slugify(&"a".repeat(40)).len(), 32);
        assert!(valid_url_key("bento"));
        assert!(valid_url_key("a1-b2"));
        for bad in ["-bento", "Bento", "b", "a/b"] {
            assert!(!valid_url_key(bad), "{bad}");
        }
        assert!(reserved_url_key("settings") && reserved_url_key("discord") && !reserved_url_key("bento"));
        assert_eq!((url_key_of("Docs").as_str(), url_key_of("Acme").as_str()), ("docs-workspace", "acme"));
        assert!(RESERVED_URL_KEYS.iter().all(|key| valid_url_key(key)), "only what a workspace could take");
    }

    #[test]
    fn team_keys_come_from_the_name() {
        for (name, key) in [("Engineering", "ENG"), ("Équipe", "EQU"), ("R&D", "RD"), ("", "TEAM"), ("42", "TEAM")] {
            assert_eq!(suggest_team_key(name), key, "{name}");
            assert!(valid_team_key(key));
        }
    }

    #[test]
    fn images_not_svg() {
        assert_eq!(check_image(b"\x89PNG\r\n\x1a\n"), Ok("image/png"));
        assert_eq!(check_image(b"RIFF\0\0\0\0WEBPVP8 "), Ok("image/webp"));
        assert_eq!(check_image(b"<svg onload=alert(1)>"), Err(IMAGE_UNKNOWN));
        assert_eq!(check_image(b""), Err(IMAGE_UNKNOWN));
        let mut big = b"\x89PNG".to_vec();
        big.resize(IMAGE_MAX, 0);
        assert_eq!(check_image(&big), Ok("image/png"));
        big.push(0);
        assert_eq!(check_image(&big), Err(IMAGE_TOO_BIG));
    }

    #[test]
    fn a_file_name_is_one_part_of_a_path() {
        assert!(valid_file_name("report 2026.pdf") && valid_file_name("é.txt"));
        for bad in ["", "a/b", "a\\b", "..", "a\nb", &"x".repeat(256)] {
            assert!(!valid_file_name(bad), "{bad:?}");
        }
        assert_eq!(
            (content_type("A.PNG"), content_type("x.html"), content_type("noext")),
            ("image/png", "application/octet-stream", "application/octet-stream")
        );
    }

    #[test]
    fn a_day_is_one_of_the_calendar() {
        for day in ["2026-12-31", "2028-02-29", "2000-02-29", "2026-04-30"] {
            assert!(valid_day(day), "{day}");
        }
        for day in [
            "",
            "2026-12-32",
            "2026-02-29",
            "2100-02-29",
            "2026-13-01",
            "2026-1-01",
            "31/12/2026",
            "2026-00-10",
            "2026-12-0é",
        ] {
            assert!(!valid_day(day), "{day}");
        }
    }
}
