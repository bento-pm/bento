use std::fmt;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidName {
    #[error("a workspace slug is 1 to 48 lowercase letters, digits and inner dashes")]
    Slug,
    #[error("a team key is 1 to 7 capital letters and digits, starting with a letter")]
    TeamKey,
}

/// The `acme` of `/acme/issue/ENG-123`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slug(String);

impl TryFrom<String> for Slug {
    type Error = InvalidName;

    fn try_from(s: String) -> Result<Self, InvalidName> {
        let ok = (1..=48).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !s.starts_with('-')
            && !s.ends_with('-');
        if ok { Ok(Self(s)) } else { Err(InvalidName::Slug) }
    }
}

/// The `ENG` of `ENG-123`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamKey(String);

impl TryFrom<String> for TeamKey {
    type Error = InvalidName;

    fn try_from(s: String) -> Result<Self, InvalidName> {
        let ok = s.len() <= 7
            && s.starts_with(|c: char| c.is_ascii_uppercase())
            && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if ok { Ok(Self(s)) } else { Err(InvalidName::TeamKey) }
    }
}

impl Slug {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TeamKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for TeamKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        for ok in ["a", "acme", "acme-2", &"a".repeat(48)] {
            assert!(Slug::try_from(ok.to_string()).is_ok(), "{ok}");
        }
        for bad in ["", "-a", "a-", "Acme", "a b", "é", &"a".repeat(49)] {
            assert_eq!(Slug::try_from(bad.to_string()), Err(InvalidName::Slug), "{bad}");
        }
    }

    #[test]
    fn team_keys() {
        for ok in ["E", "ENG", "A1", "ABCDEFG"] {
            assert!(TeamKey::try_from(ok.to_string()).is_ok(), "{ok}");
        }
        for bad in ["", "eng", "1A", "ENG-1", "ABCDEFGH"] {
            assert_eq!(TeamKey::try_from(bad.to_string()), Err(InvalidName::TeamKey), "{bad}");
        }
    }
}
