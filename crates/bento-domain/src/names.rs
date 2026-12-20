use std::fmt;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("a team key is 1 to 7 capital letters and digits, starting with a letter")]
pub struct InvalidTeamKey;

/// The `ENG` of `ENG-123`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamKey(String);

impl TryFrom<String> for TeamKey {
    type Error = InvalidTeamKey;

    fn try_from(s: String) -> Result<Self, InvalidTeamKey> {
        let ok = s.len() <= 7
            && s.starts_with(|c: char| c.is_ascii_uppercase())
            && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if ok { Ok(Self(s)) } else { Err(InvalidTeamKey) }
    }
}

impl TeamKey {
    pub fn as_str(&self) -> &str {
        &self.0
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
    fn team_keys() {
        for ok in ["E", "ENG", "A1", "ABCDEFG"] {
            assert!(TeamKey::try_from(ok.to_string()).is_ok(), "{ok}");
        }
        for bad in ["", "eng", "1A", "ENG-1", "ABCDEFGH"] {
            assert_eq!(TeamKey::try_from(bad.to_string()), Err(InvalidTeamKey), "{bad}");
        }
    }
}
