//! Names the browser or app of a request, and its system. Only names of these lists are ever kept (ADR-0059).

use actix_web::HttpRequest;
use actix_web::http::header::USER_AGENT;
use bento_domain::Device;

/// What a `User-Agent` holds, in lower case, and the name it gives. The first found counts: most browsers also name
/// Chrome and Safari.
const APPS: [(&str, &str); 12] = [
    ("bento/", "Bento"),
    ("edg/", "Edge"),
    ("edga/", "Edge"),
    ("edgios/", "Edge"),
    ("opr/", "Opera"),
    ("samsungbrowser/", "Samsung Internet"),
    ("vivaldi/", "Vivaldi"),
    ("firefox/", "Firefox"),
    ("fxios/", "Firefox"),
    ("chrome/", "Chrome"),
    ("crios/", "Chrome"),
    ("safari/", "Safari"),
];
/// An iPhone also says Mac OS X, and Android says Linux.
const SYSTEMS: [(&str, &str); 9] = [
    ("iphone", "iPhone"),
    ("ipad", "iPad"),
    ("(ios)", "iOS"),
    ("android", "Android"),
    ("windows", "Windows"),
    ("cros ", "ChromeOS"),
    ("macos", "macOS"),
    ("mac os x", "macOS"),
    ("linux", "Linux"),
];

pub fn of(req: &HttpRequest) -> Device {
    named(req.headers().get(USER_AGENT).and_then(|agent| agent.to_str().ok()).unwrap_or_default())
}

fn named(agent: &str) -> Device {
    let agent = agent.to_lowercase();
    let first = |names: &[(&str, &str)]| {
        names.iter().find(|(part, _)| agent.contains(part)).map(|(_, name)| (*name).to_owned())
    };
    Device { app: first(&APPS), system: first(&SYSTEMS) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_has_the_name_people_know_it_by() {
        let webkit = "AppleWebKit/537.36 (KHTML, like Gecko)";
        for (agent, app, system) in [
            (format!("Mozilla/5.0 (X11; Linux x86_64) {webkit} Chrome/143.0.0.0 Safari/537.36"), "Chrome", "Linux"),
            (
                format!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) {webkit} Chrome/143.0.0.0 Safari/537.36 Edg/143.0"),
                "Edge",
                "Windows",
            ),
            ("Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0".into(), "Firefox", "Linux"),
            (
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Safari/605.1.15".into(),
                "Safari",
                "macOS",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/143.0 Mobile/15E148 Safari/604.1".into(),
                "Chrome",
                "iPhone",
            ),
            (format!("Mozilla/5.0 (Linux; Android 16) {webkit} Chrome/143.0 Mobile Safari/537.36"), "Chrome", "Android"),
            (format!("Mozilla/5.0 (X11; CrOS x86_64 1.2.3) {webkit} Chrome/143.0 Safari/537.36"), "Chrome", "ChromeOS"),
            ("Bento/0.1.0 (macos)".into(), "Bento", "macOS"),
            ("Bento/0.1.0 (ios)".into(), "Bento", "iOS"),
        ] {
            let device = named(&agent);
            assert_eq!((device.app.as_deref(), device.system.as_deref()), (Some(app), Some(system)), "{agent}");
        }
    }

    #[test]
    fn nothing_a_client_makes_up_is_kept() {
        for agent in ["", "curl/8.5.0", "<script>alert(1)</script>", "my-secret-token"] {
            assert_eq!(named(agent), Device::default(), "{agent}");
        }
    }
}
