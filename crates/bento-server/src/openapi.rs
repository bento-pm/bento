//! The API contract, built from the handlers (ADR-0006). `bento dump-spec` prints it.

use actix_web::{get, web::Json};
use bento_api::Instance;
use utoipa::OpenApi;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, SecurityScheme};
use utoipa_actix_web::AppExt;
use utoipa_actix_web::service_config::ServiceConfig;

#[derive(OpenApi)]
#[openapi(
    info(title = "Bento", description = "Bento API", contact(name = "Bento", url = "https://github.com/bento-pm/bento")),
    tags((name = "auth", description = "Sessions"), (name = "instance", description = "This server")),
    modifiers(&Security),
)]
pub struct ApiDoc;

struct Security;

impl utoipa::Modify for Security {
    fn modify(&self, doc: &mut utoipa::openapi::OpenApi) {
        doc.components
            .get_or_insert_with(Default::default)
            .add_security_scheme("session", SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("bento_session"))));
    }
}

/// The one list of API routes: the server and the document both come from it.
pub fn routes(cfg: &mut ServiceConfig) {
    cfg.service(instance).service(crate::auth::login).service(crate::auth::logout);
}

/// Describe this server
#[utoipa::path(tag = "instance", responses((status = 200, description = "This server", body = Instance)), security(()))]
#[get("/api/v1/instance")]
async fn instance() -> Json<Instance> {
    Json(Instance { version: env!("CARGO_PKG_VERSION").into() })
}

pub fn document() -> utoipa::openapi::OpenApi {
    let (_, doc) =
        actix_web::App::new().into_utoipa_app().openapi(ApiDoc::openapi()).configure(routes).split_for_parts();
    doc
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    fn spec() -> Value {
        serde_json::to_value(super::document()).unwrap()
    }

    #[test]
    fn openapi_json_is_up_to_date() {
        let committed: Value = serde_json::from_str(include_str!("../../../openapi.json")).unwrap();
        assert!(committed == spec(), "openapi.json is older than the code: run `task openapi`");
    }

    #[test]
    fn operations_are_documented() {
        let spec = spec();
        let mut operations = 0;
        for (path, item) in spec["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                operations += 1;
                assert!(op["summary"].is_string(), "{method} {path} has no summary");
                assert!(op["security"].is_array(), "{method} {path} does not say who may call it");
                for status in ["200", "201"] {
                    if let Some(response) = op["responses"].get(status) {
                        assert!(response["content"].is_object(), "{method} {path} -> {status} has no body");
                    }
                }
            }
        }
        assert!(operations >= 3, "only {operations} operations: route collection is broken");
    }
}
