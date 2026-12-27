//! Who the key acts as.

use serde_json::json;

use super::{Ctx, Done, Tool};
use crate::api::members::role;

pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "whoami",
        description: "Who this connection acts as: the member, the workspace, and whether it may write.",
        writes: false,
        input: || json!({ "type": "object", "properties": {} }),
        run: |ctx, _| Box::pin(whoami(ctx)),
    }]
}

async fn whoami(ctx: &Ctx) -> Result<Done, crate::api::Refusal> {
    let (key, workspace) = (&ctx.key, &ctx.workspace);
    let access = if key.scopes.write { "read-write" } else { "read" };
    let kind = if key.user.is_some() { "person" } else { "agent" };
    Ok(Done {
        text: format!("{} ({kind}) in the workspace {}, {access}.", key.name, workspace.name),
        data: json!({
            "member": { "id": key.member.to_string(), "name": key.name, "kind": kind, "role": role(workspace.role) },
            "workspace": { "id": workspace.id.to_string(), "name": workspace.name, "url_key": workspace.url_key },
            "access": access,
        }),
    })
}
