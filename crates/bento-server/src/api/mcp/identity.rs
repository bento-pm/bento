//! Who the key acts as, and where.

use bento_domain::Workspace;
use serde_json::json;

use super::work::lines;
use super::{Ctx, Done, Tool};
use crate::api::members::role;

/// The one tool that acts in no workspace: it says which there are.
pub const WHOAMI: &str = "whoami";

pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: WHOAMI,
        description: "Who this connection acts as: the member and their role in each workspace it works in, and whether \
                      it may write.",
        writes: false,
        input: || json!({ "type": "object", "properties": {} }),
        run: |ctx, _| Box::pin(whoami(ctx)),
    }]
}

async fn whoami(ctx: &Ctx) -> Result<Done, crate::api::Refusal> {
    let key = &ctx.key;
    let access = if key.scopes.write { "read-write" } else { "read" };
    let kind = if key.user.is_some() { "person" } else { "agent" };
    let member =
        |w: &Workspace| json!({ "id": w.member.to_string(), "name": key.name, "kind": kind, "role": role(w.role) });
    let place = |w: &Workspace| json!({ "id": w.id.to_string(), "name": w.name, "url_key": w.url_key });
    let each = |w: &Workspace| json!({ "workspace": place(w), "member": member(w) });
    let mut data = json!({ "access": access, "workspaces": ctx.workspaces.iter().map(each).collect::<Vec<_>>() });
    if let ([only], Some(data)) = (ctx.workspaces.as_slice(), data.as_object_mut()) {
        data.insert("member".into(), member(only));
        data.insert("workspace".into(), place(only));
        let text = format!("{} ({kind}) in the workspace {}, {access}.", key.name, only.name);
        return Ok(Done { text, data: json!(data) });
    }
    let head = format!("{} ({kind}), {access}, in {} workspaces:", key.name, ctx.workspaces.len());
    let rows = ctx.workspaces.iter().map(|w| format!("- {} ({}), as {}", w.url_key, w.name, w.role.as_str()));
    Ok(Done { text: lines(head, rows), data })
}
