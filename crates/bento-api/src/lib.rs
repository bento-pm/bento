//! What travels between the server and its clients. Compiles to wasm.

pub mod rules;

use serde::{Deserialize, Serialize};

/// What a client needs to know before anyone signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Instance {
    /// Version of the server, such as `0.1.0`.
    pub version: String,
    /// Where workspaces live, such as `bento.example.com/`: goes before a workspace's URL key.
    pub host: String,
}

/// Every refusal has this body. The status says what kind of refusal it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Problem {
    /// A sentence to show to the person.
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

/// The signed-in person, and the workspaces they belong to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Account {
    pub id: String,
    pub email: String,
    pub name: String,
    /// Manages instance-wide settings such as file storage.
    pub is_admin: bool,
    /// Path of the profile photo. It changes with each upload, so it can be cached for good.
    pub avatar: Option<String>,
    /// By name.
    pub workspaces: Vec<Workspace>,
    /// Id of the workspace picked last. None when they belong to none.
    pub current_workspace: Option<String>,
}

impl Account {
    pub fn current(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| Some(&w.id) == self.current_workspace.as_ref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Member,
}

/// A workspace as one of its members sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub url_key: String,
    /// One of `rules::COLORS`.
    pub color: String,
    /// Path of the logo. It changes with each edit, so it can be cached for good.
    pub icon: Option<String>,
    pub role: Role,
    pub members: i64,
}

impl Workspace {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Profile {
    /// 1 to 64 characters.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkspaceDetails {
    /// 1 to 64 characters.
    pub name: String,
    /// 2 to 32 lowercase letters, digits and dashes. Empty: made from the name.
    pub url_key: String,
    /// One of `rules::COLORS`; anything else counts as `indigo`.
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeleteWorkspace {
    /// The workspace's name, typed by the person.
    pub confirm: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CurrentWorkspace {
    pub id: String,
}

/// A team as one member of its workspace sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Team {
    pub id: String,
    /// The `ENG` of `ENG-123`.
    pub key: String,
    pub name: String,
    /// Only its members and the admins of the workspace see it.
    pub private: bool,
    pub members: i64,
    /// Whether the signed-in person is in it.
    pub joined: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamDetails {
    /// 1 to 7 letters and digits, starting with a letter. Empty: made from the name.
    pub key: String,
    /// 1 to 64 characters.
    pub name: String,
    pub private: bool,
}

/// Someone of the workspace, and whether they are in the team.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TeamPerson {
    /// Id of their membership in the workspace.
    pub id: String,
    /// Id of their account. None for an agent or an integration.
    pub user: Option<String>,
    pub name: String,
    /// Path of the profile photo. It changes with each upload, so it can be cached for good.
    pub avatar: Option<String>,
    pub joined: bool,
}

/// Where uploaded files are kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Storage {
    /// One line, such as `S3 · bucket bento on http://localhost:9000`.
    pub description: String,
    /// Why the storage does not answer. None when it works.
    pub error: Option<String>,
    pub files: u64,
    pub settings: Vec<StorageSetting>,
}

impl Storage {
    pub fn setting(&self, key: &str) -> Option<&StorageSetting> {
        self.settings.iter().find(|s| s.key == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageSetting {
    /// `backend`, `fs_path`, `s3_endpoint`, `s3_region`, `s3_bucket`, `s3_access_key_id` or `s3_secret_access_key`.
    pub key: String,
    /// Always empty for a secret.
    pub value: String,
    pub is_set: bool,
    /// The environment variable that sets it, and locks it here.
    pub set_by: Option<String>,
}

/// Settings left out keep their value.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct StorageChange {
    /// `fs` or `s3`.
    pub backend: Option<String>,
    pub fs_path: Option<String>,
    pub s3_endpoint: Option<String>,
    pub s3_region: Option<String>,
    pub s3_bucket: Option<String>,
    pub s3_access_key_id: Option<String>,
    /// Empty keeps the current one.
    pub s3_secret_access_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageSaved {
    /// Files copied to the new storage.
    pub copied: u64,
    pub storage: Storage,
}
