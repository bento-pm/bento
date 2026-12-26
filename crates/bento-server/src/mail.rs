//! Email, for the links that reset a password (#124) and the notifications (#244). As for the file storage, each setting comes from its
//! environment variable when set, else from Settings → Email (instance_settings).

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use bento_domain::ports::{InstanceStore, Mailer, Result, StoreError};
use lettre::message::Mailbox;
use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::storage::{Config, explain};

/// The one setting that never goes back to a client.
pub const PASSWORD: &str = "smtp_password";

/// (setting key, environment variable, default).
pub const FIELDS: [(&str, &str, &str); 6] = [
    ("smtp_host", "SMTP_HOST", ""),
    ("smtp_port", "SMTP_PORT", "587"),
    ("smtp_security", "SMTP_SECURITY", "starttls"),
    ("smtp_username", "SMTP_USERNAME", ""),
    (PASSWORD, "SMTP_PASSWORD", ""),
    ("smtp_from", "SMTP_FROM", ""),
];

pub fn resolve(saved: &HashMap<String, String>) -> Config {
    Config::resolve_with(&FIELDS, saved, |name| std::env::var(name).ok())
}

/// `None`: email is off, as nothing is set. `Err` says what to fix.
pub fn build(config: &Config) -> std::result::Result<Option<Arc<dyn Mailer>>, String> {
    let (host, from) = (config.get("smtp_host"), config.get("smtp_from"));
    if host.is_empty() && from.is_empty() {
        return Ok(None);
    }
    if host.is_empty() {
        return Err("Enter the host of the SMTP server.".into());
    }
    let from: Mailbox = from.parse().map_err(|_| "Enter the address to send from, such as Bento <bento@example.com>.")?;
    let port = config.get("smtp_port").parse().ok().filter(|port| *port > 0).ok_or("The port is a number, such as 587.")?;
    let builder = match config.get("smtp_security") {
        "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
        "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
        "none" => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)),
        _ => return Err("Security is starttls, tls or none.".into()),
    };
    let mut builder = builder.map_err(|e| format!("Cannot use {host}: {e}"))?.port(port).timeout(Some(TIMEOUT));
    match (config.get("smtp_username"), config.get(PASSWORD)) {
        ("", _) => {}
        (_, "") => return Err("Enter the password of the SMTP account.".into()),
        (user, password) => builder = builder.credentials(Credentials::new(user.into(), password.into())),
    }
    Ok(Some(Arc::new(Smtp { transport: builder.build(), from })))
}

const TIMEOUT: Duration = Duration::from_secs(8);
const LIST_UNSUBSCRIBE: HeaderName = HeaderName::new_from_ascii_str("List-Unsubscribe");
const LIST_UNSUBSCRIBE_POST: HeaderName = HeaderName::new_from_ascii_str("List-Unsubscribe-Post");

/// An SMTP server, over TLS unless told otherwise.
struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

#[async_trait]
impl Mailer for Smtp {
    async fn check(&self) -> Result<()> {
        match self.transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => Err(StoreError::Invalid("The server did not answer.".into())),
            Err(e) => Err(StoreError::Invalid(e.to_string())),
        }
    }

    async fn send(&self, to: &str, subject: &str, text: &str, unsubscribe: Option<&str>) -> Result<()> {
        let to: Mailbox = to.parse().map_err(StoreError::backend)?;
        let mut message =
            Message::builder().from(self.from.clone()).to(to).subject(subject).header(ContentType::TEXT_PLAIN);
        if let Some(link) = unsubscribe {
            message = message
                .raw_header(HeaderValue::new(LIST_UNSUBSCRIBE, format!("<{link}>")))
                .raw_header(HeaderValue::new(LIST_UNSUBSCRIBE_POST, "List-Unsubscribe=One-Click".into()));
        }
        let message = message.body(text.to_owned()).map_err(StoreError::backend)?;
        self.transport.send(message).await.map_err(StoreError::backend)?;
        Ok(())
    }
}

/// What an admin is told when the server does not work.
pub fn why(e: &StoreError) -> String {
    match e {
        StoreError::Invalid(why) => why.chars().take(200).collect(),
        e => explain(e),
    }
}

/// The live email settings. Swapped in place when an admin saves new ones.
pub struct Mail {
    active: RwLock<(Config, Option<Arc<dyn Mailer>>)>,
}

impl Mail {
    /// Boot: settings that cannot be used are a configuration error, so stop here. The server is not asked yet.
    pub async fn start(instance: &dyn InstanceStore) -> std::result::Result<Mail, String> {
        let saved = instance.settings().await.map_err(|e| format!("email settings: {}", explain(&e)))?;
        let config = resolve(&saved);
        let mailer = build(&config).map_err(|e| format!("email: {e}"))?;
        match &mailer {
            Some(_) => tracing::info!("email: through {}", config.get("smtp_host")),
            None => tracing::info!("email: off, so no password resets"),
        }
        Ok(Mail { active: RwLock::new((config, mailer)) })
    }

    #[cfg(test)]
    pub fn with(mailer: Option<Arc<dyn Mailer>>) -> Mail {
        Mail { active: RwLock::new((resolve(&HashMap::new()), mailer)) }
    }

    pub fn config(&self) -> Config {
        self.active.read().unwrap_or_else(PoisonError::into_inner).0.clone()
    }

    pub fn mailer(&self) -> Option<Arc<dyn Mailer>> {
        self.active.read().unwrap_or_else(PoisonError::into_inner).1.clone()
    }

    /// Builds the new settings, checks that the server takes them, and only then saves them and switches.
    pub async fn change(
        &self,
        instance: &dyn InstanceStore,
        change: &HashMap<String, String>,
    ) -> std::result::Result<(), String> {
        let mut saved = instance.settings().await
            .map_err(|e| format!("Could not read the current settings, nothing was changed: {}", explain(&e)))?;
        for (key, _, _) in FIELDS {
            match change.get(key).map(|v| v.trim()) {
                // An empty password keeps the saved one, unless the account changes.
                Some("") if key == PASSWORD && change.get("smtp_username").map(|u| u.trim()) == saved.get("smtp_username").map(String::as_str) => {}
                Some(v) => { saved.insert(key.into(), v.into()); }
                None => {}
            }
        }
        let next = resolve(&saved);
        let mailer = build(&next)?;
        if let Some(mailer) = &mailer {
            mailer.check().await.map_err(|e| format!("Bento could not sign in to this server, nothing was changed: {}", why(&e)))?;
        }
        // Environment-set fields stay out of the database: they win anyway.
        saved.retain(|key, _| FIELDS.iter().any(|(k, _, _)| k == key) && next.env_var(key).is_none());
        instance.save_settings(&saved).await.map_err(|e| format!("Could not save: {}", explain(&e)))?;
        tracing::info!("email settings changed");
        *self.active.write().unwrap_or_else(PoisonError::into_inner) = (next, mailer);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Config {
        let saved = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::resolve_with(&FIELDS, &saved, |_| None)
    }

    #[test]
    fn email_is_off_until_a_host_and_an_address_are_set() {
        assert!(build(&config(&[])).unwrap().is_none());
        let from = ("smtp_from", "Bento <bento@b.c>");
        assert!(build(&config(&[from])).err().unwrap().contains("host"));
        assert!(build(&config(&[("smtp_host", "smtp.b.c")])).err().unwrap().contains("send from"));
        assert!(build(&config(&[("smtp_host", "smtp.b.c"), from])).unwrap().is_some());
        let bad = [("smtp_host", "smtp.b.c"), from, ("smtp_security", "ssl")];
        assert!(build(&config(&bad)).err().unwrap().contains("starttls"));
        let bad = [("smtp_host", "smtp.b.c"), from, ("smtp_port", "0")];
        assert!(build(&config(&bad)).err().unwrap().contains("port"));
        let bad = [("smtp_host", "smtp.b.c"), from, ("smtp_username", "ann")];
        assert!(build(&config(&bad)).err().unwrap().contains("password"));
    }
}
