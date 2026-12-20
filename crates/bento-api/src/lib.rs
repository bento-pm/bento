//! What travels between the server and its clients. Compiles to wasm.

use serde::{Deserialize, Serialize};

/// What a client needs to know before anyone signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Instance {
    /// Version of the server, such as `0.1.0`.
    pub version: String,
}
