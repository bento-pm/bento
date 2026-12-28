use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{ExtensionId, Scopes, WorkspaceId};

/// What an extension says of itself, at the URL that is its OAuth client id (#284).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub client_id: String,
    pub name: String,
    pub site: String,
    /// `1.2.0`.
    pub version: String,
    /// What it asks for.
    pub scopes: Scopes,
    /// The list the API gives, checked when the manifest was read.
    pub actions: Value,
}

/// An extension an admin added to a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    pub id: ExtensionId,
    pub workspace: WorkspaceId,
    pub manifest: Manifest,
    /// Of what it asks for, what an admin approved. The rest waits.
    pub approved: Scopes,
    pub read_at: DateTime<Utc>,
    /// Why its manifest could not be taken the last time.
    pub problem: Option<String>,
}

/// `1.2.0` as numbers, to compare. `None`: not a version.
pub fn extension_version(text: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> =
        text.split('.').map(|part| part.parse().ok().filter(|n: &u32| n.to_string() == part)).collect::<Option<_>>()?;
    parts.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_three_numbers_and_compare_as_numbers() {
        assert!(extension_version("1.10.0") > extension_version("1.9.3"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.2.3-beta", "+1.2.3", "01.2.3", "1..3"] {
            assert_eq!(extension_version(bad), None, "{bad}");
        }
    }
}
