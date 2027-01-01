//! The codes of an authenticator app: TOTP (RFC 6238) as every app reads it, with SHA-1, 6 digits and 30 seconds.

use aws_lc_rs::hmac;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use chrono::Utc;
use qrcodegen::{QrCode, QrCodeEcc};
use url::Url;

use crate::auth::{random_token, sha256};

const STEP_SECONDS: i64 = 30;
const SECRET_LEN: usize = 20;
const RECOVERY_CODES: usize = 10;

pub fn new_secret() -> Option<[u8; SECRET_LEN]> {
    let mut secret = [0; SECRET_LEN];
    SystemRandom::new().fill(&mut secret).ok()?;
    Some(secret)
}

/// RFC 4648, without padding: a secret is 20 bytes, which need none.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bits: String = bytes.iter().map(|byte| format!("{byte:08b}")).collect();
    let five = |chunk: &[u8]| {
        let at = chunk.iter().fold(0usize, |at, bit| (at << 1) | usize::from(*bit == b'1'))
            << 5usize.saturating_sub(chunk.len());
        ALPHABET.get(at).copied().map_or('A', char::from)
    };
    bits.as_bytes().chunks(5).map(five).collect()
}

fn code(secret: &[u8], step: i64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let at = tag.last().map_or(0, |last| usize::from(last & 0xf));
    let four = tag.iter().skip(at).take(4).fold(0u32, |four, byte| (four << 8) | u32::from(*byte));
    format!("{:06}", (four & 0x7fff_ffff) % 1_000_000)
}

/// The step `typed` is the code of, now or one step away: clocks differ, and people type slowly.
pub fn step_of(secret: &[u8], typed: &str) -> Option<i64> {
    step_at(secret, typed, Utc::now().timestamp())
}

fn step_at(secret: &[u8], typed: &str, seconds: i64) -> Option<i64> {
    let now = seconds.div_euclid(STEP_SECONDS);
    [now.saturating_sub(1), now, now.saturating_add(1)].into_iter().find(|step| code(secret, *step) == typed)
}

/// As compared: people type spaces and dashes, or not.
pub fn tidy(typed: &str) -> String {
    typed.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// Whether it has the form of a code of the app. A recovery code is longer.
pub fn is_code(tidy: &str) -> bool {
    tidy.len() == 6 && tidy.bytes().all(|b| b.is_ascii_digit())
}

/// The recovery codes as shown, and the hashes to keep.
pub fn recovery_codes() -> (Vec<String>, Vec<String>) {
    let one = || {
        let code: String = random_token().chars().take(16).collect();
        let hash = sha256(&code);
        let shown: Vec<&str> = [0..4, 4..8, 8..12, 12..16].into_iter().filter_map(|part| code.get(part)).collect();
        (shown.join("-"), hash)
    };
    (0..RECOVERY_CODES).map(|_| one()).unzip()
}

/// What a QR code holds for an authenticator app.
pub fn uri(secret: &str, email: &str) -> Option<String> {
    let mut url = Url::parse("otpauth://totp/").ok()?;
    url.set_path(&format!("Bento:{email}"));
    url.query_pairs_mut().append_pair("secret", secret).append_pair("issuer", "Bento");
    Some(url.into())
}

/// Each string is a line, `1` for a dark square.
pub fn qr(text: &str) -> Option<Vec<String>> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let line = |y| (0..qr.size()).map(|x| if qr.get_module(x, y) { '1' } else { '0' }).collect();
    Some((0..qr.size()).map(line).collect())
}

#[cfg(test)]
pub fn now(secret: &[u8], away: i64) -> String {
    code(secret, Utc::now().timestamp().div_euclid(STEP_SECONDS).saturating_add(away))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_those_of_rfc_6238() {
        let secret = b"12345678901234567890";
        assert_eq!(base32(secret), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        // The last 6 of the 8 digits of its appendix B.
        for (at, expected) in
            [(59, "287082"), (1_111_111_109, "081804"), (1_234_567_890, "005924"), (2_000_000_000, "279037")]
        {
            assert_eq!(step_at(secret, expected, at), Some(at / 30));
            assert_eq!(step_at(secret, expected, at + 30), Some(at / 30), "one step late");
            assert_eq!(step_at(secret, expected, at + 60), None);
        }
    }

    #[test]
    fn recovery_codes_are_told_from_codes_however_typed() {
        let (shown, hashes) = recovery_codes();
        assert_eq!((shown.len(), hashes.len()), (RECOVERY_CODES, RECOVERY_CODES));
        let typed = format!(" {} ", shown[0].to_uppercase());
        assert_eq!(sha256(&tidy(&typed)), hashes[0]);
        assert!(!is_code(&tidy(&typed)) && is_code(&tidy("123 456")));
    }

    #[test]
    fn the_link_names_the_account_and_its_qr_code_is_square() {
        let uri = uri("ABC", "ann+x@b.c").unwrap();
        assert_eq!(uri, "otpauth://totp/Bento:ann+x@b.c?secret=ABC&issuer=Bento");
        let qr = qr(&uri).unwrap();
        assert!(qr.iter().all(|line| line.len() == qr.len()));
    }
}
