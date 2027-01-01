//! The API contract, built from the handlers (ADR-0006). `bento dump-spec` prints it.

use actix_web::http::StatusCode;
use actix_web::web::{JsonConfig, PayloadConfig, QueryConfig};
use bento_api::rules::IMAGE_MAX;
use utoipa::OpenApi;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, Http, HttpAuthScheme, SecurityScheme};
use utoipa_actix_web::AppExt;
use utoipa_actix_web::service_config::ServiceConfig;

use crate::api::{
    self, Refusal, agent_sessions, agents, api_keys, attachments, budgets, comments, cycles, drafts, exports,
    extension_actions, extensions, first_steps, flow, github, identity, inbox, initiatives, insights, issue_templates,
    issues, labels, links, live, mail, members, merge_rules, oauth, open_sessions, project_updates, projects,
    pull_requests, recurring_tasks, reviews, runners, search, security, sign_up, snoozes, states, teams, views,
    webhooks, why,
};

#[derive(OpenApi)]
#[openapi(
    info(title = "Bento", description = "Bento API", contact(name = "Bento", url = "https://github.com/bento-pm/bento")),
    tags(
        (name = "instance", description = "This server"),
        (name = "account", description = "The signed-in person"),
        (name = "workspaces", description = "Workspaces and their settings"),
        (name = "members", description = "Who is in a workspace, their roles, and invitations to join"),
        (name = "api-keys", description = "Keys for programs to call this API with"),
        (name = "oauth", description = "Applications that act as a member over OAuth, and the consent they ask for"),
        (name = "webhooks", description = "Where the events of a workspace are sent"),
        (name = "github", description = "The GitHub App a workspace reads its repositories with"),
        (name = "exports", description = "Archives of a whole workspace"),
        (name = "agents", description = "Members of a workspace that are programs"),
        (name = "agent-sessions", description = "The runs of agents on issues"),
        (name = "extensions", description = "Services beside Bento that an admin added to a workspace"),
        (name = "runners", description = "The machines an admin registered to run agents"),
        (name = "teams", description = "Teams of a workspace, and who is in them"),
        (name = "issues", description = "Issues of a team, and its trash"),
        (name = "comments", description = "What people say about an issue"),
        (name = "attachments", description = "Files added to an issue or a comment"),
        (name = "external-links", description = "What is outside Bento, linked to an issue or a session, and where an issue is on a forge"),
        (name = "reviews", description = "What people decided on the merge requests of an issue"),
        (name = "merge-rules", description = "What may merge without a person"),
        (name = "labels", description = "Labels of issues, and their groups"),
        (name = "views", description = "Named filters over the issues of a team, personal or shared"),
        (name = "projects", description = "Projects across teams, their milestones and their updates"),
        (name = "initiatives", description = "Goals above projects, seen by the whole workspace"),
        (name = "docs", description = "Pages of the workspace, alone or of a project or an initiative"),
        (name = "search", description = "One search over issues, projects, docs and initiatives"),
        (name = "cycles", description = "The weeks a team works in, one after the other"),
        (name = "recurring-tasks", description = "Issues that come back on a schedule, in the projects of a team"),
        (name = "issue-templates", description = "What new issues start as, for a team or the whole workspace"),
        (name = "inbox", description = "What someone is told about, and the issues they follow"),
    ),
    components(schemas(bento_api::LiveRequest)),
    modifiers(&Security),
)]
pub struct ApiDoc;

struct Security;

impl utoipa::Modify for Security {
    fn modify(&self, doc: &mut utoipa::openapi::OpenApi) {
        let components = doc.components.get_or_insert_with(Default::default);
        let session = ApiKey::Cookie(ApiKeyValue::new("bento_session"));
        components.add_security_scheme("session", SecurityScheme::ApiKey(session));
        components.add_security_scheme("api_key", SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)));
    }
}

/// The JSON API: the server and the document both come from this list.
pub fn routes(cfg: &mut ServiceConfig) {
    cfg.app_data(PayloadConfig::new(IMAGE_MAX))
        .app_data(
            JsonConfig::default().error_handler(|e, _| Refusal::new(StatusCode::BAD_REQUEST, e.to_string()).into()),
        )
        .app_data(
            QueryConfig::default().error_handler(|e, _| Refusal::new(StatusCode::BAD_REQUEST, e.to_string()).into()),
        )
        .service(api::instance)
        .service(api::health)
        .service(api::readiness)
        .service(api::read_storage)
        .service(api::change_storage)
        .service(mail::read_email)
        .service(mail::change_email)
        .service(mail::ask_reset)
        .service(mail::read_reset)
        .service(mail::unsubscribe)
        .service(sign_up::read_settings)
        .service(sign_up::change_settings)
        .service(sign_up::ask)
        .service(sign_up::confirm)
        .service(mail::reset)
        .service(identity::read_providers)
        .service(identity::add_provider)
        .service(identity::change_provider)
        .service(identity::remove_provider)
        .service(identity::start)
        .service(identity::come_back)
        .service(identity::sign_in_with_code)
        .service(identity::read_link)
        .service(identity::accept_link)
        .service(identity::refuse_link)
        .service(api::sign_in)
        .service(api::sign_out)
        .service(open_sessions::read_open_sessions)
        .service(open_sessions::close_other_sessions)
        .service(open_sessions::close_open_session)
        .service(security::read_security)
        .service(security::change_password)
        .service(security::start_two_factor)
        .service(security::enable_two_factor)
        .service(security::disable_two_factor)
        .service(security::ask_email_change)
        .service(security::confirm_email_change)
        .service(api::read_account)
        .service(api::change_profile)
        .service(api::change_preferences)
        .service(api::put_avatar)
        .service(api::delete_avatar)
        .service(api::switch_workspace)
        .service(api::create_workspace)
        .service(api::change_workspace)
        .service(api::delete_workspace)
        .service(api::put_icon)
        .service(api::delete_icon)
        .service(members::read_members)
        .service(members::change_role)
        .service(members::change_permissions)
        .service(members::remove_member)
        .service(members::leave_workspace)
        .service(members::read_invitations)
        .service(members::invite)
        .service(members::revoke_invitation)
        .service(members::read_invitation)
        .service(members::accept_invitation)
        .service(members::sign_up)
        .service(api_keys::read_api_keys)
        .service(api_keys::create_api_key)
        .service(api_keys::revoke_api_key)
        .service(api_keys::report_error)
        .service(oauth::read_oauth_request)
        .service(oauth::allow_oauth_request)
        .service(oauth::deny_oauth_request)
        .service(oauth::read_oauth_grants)
        .service(oauth::revoke_oauth_grant)
        .service(exports::read_exports)
        .service(exports::create_export)
        .service(exports::download_export)
        .service(webhooks::read_webhooks)
        .service(webhooks::create_webhook)
        .service(webhooks::delete_webhook)
        .service(webhooks::read_deliveries)
        .service(github::read_github)
        .service(github::set_up_github)
        .service(github::disconnect_github)
        .service(github::new_github_app)
        .service(github::github_app_made)
        .service(github::hear_github)
        .service(github::read_project_github)
        .service(github::start_github_sync)
        .service(github::stop_github_sync)
        .service(agents::read_agents)
        .service(agents::create_agent)
        .service(agents::change_agent)
        .service(agents::deactivate_agent)
        .service(agents::replace_agent_key)
        .service(agents::grant_agent)
        .service(agents::ungrant_agent)
        .service(agent_sessions::read_agent_sessions)
        .service(agent_sessions::read_own_sessions)
        .service(agent_sessions::read_seen_sessions)
        .service(agent_sessions::read_agent_session)
        .service(agent_sessions::launch_agent)
        .service(agent_sessions::cancel_agent_session)
        .service(agent_sessions::answer_agent_session)
        .service(agent_sessions::invite_to_answer)
        .service(agent_sessions::uninvite_to_answer)
        .service(agent_sessions::runner_presence)
        .service(agent_sessions::claim_agent_session)
        .service(agent_sessions::hold_agent_session)
        .service(agent_sessions::add_session_steps)
        .service(agent_sessions::report_agent_session)
        .service(agent_sessions::prove_agent_session)
        .service(agent_sessions::finish_agent_session)
        .service(agent_sessions::read_runners)
        .service(agent_sessions::read_session_log)
        .service(runners::read_registered_runners)
        .service(runners::register_runner)
        .service(runners::change_runner)
        .service(runners::remove_runner)
        .service(runners::read_runner)
        .service(runners::read_session_issue)
        .service(runners::comment_session_issue)
        .service(live::follow)
        .service(teams::read_teams)
        .service(teams::create_team)
        .service(teams::change_team)
        .service(teams::read_people)
        .service(teams::add_to_team)
        .service(teams::remove_from_team)
        .service(teams::read_states)
        .service(states::create_state)
        .service(states::change_state)
        .service(states::delete_state)
        .service(issues::read_issues)
        .service(issues::read_my_issues)
        .service(issues::read_member_issues)
        .service(issues::search_issues)
        .service(search::search_everything)
        .service(issues::create_issue)
        .service(issues::read_issue)
        .service(issues::change_issue)
        .service(issues::trash_issue)
        .service(issues::restore_issue)
        .service(issues::read_activity)
        .service(issues::read_criteria)
        .service(issues::set_criteria)
        .service(issues::read_links)
        .service(issues::relate)
        .service(issues::unrelate)
        .service(flow::read_suggestion)
        .service(flow::ask_suggestion)
        .service(flow::answer_suggestion)
        .service(flow::dismiss_suggestion)
        .service(attachments::read_attachments)
        .service(attachments::create_attachment)
        .service(attachments::download_attachment)
        .service(attachments::preview_attachment)
        .service(attachments::delete_attachment)
        .service(links::read_external_links)
        .service(links::upsert_external_link)
        .service(links::find_commit_links)
        .service(why::read_why)
        .service(links::delete_external_link)
        .service(links::ask_merge)
        .service(links::refuse_merge)
        .service(reviews::read_reviews)
        .service(reviews::submit_review)
        .service(extensions::read_extensions)
        .service(extensions::look_at_extension)
        .service(extensions::add_extension)
        .service(extensions::refresh_extension)
        .service(extensions::approve_extension)
        .service(extensions::remove_extension)
        .service(extension_actions::read_issue_actions)
        .service(extension_actions::read_project_actions)
        .service(merge_rules::read_merge_rules)
        .service(merge_rules::set_merge_ruling)
        .service(merge_rules::create_merge_rule)
        .service(merge_rules::change_merge_rule)
        .service(merge_rules::switch_merge_rule)
        .service(merge_rules::delete_merge_rule)
        .service(merge_rules::read_merge_rules_say)
        .service(links::read_external_ref)
        .service(links::set_external_ref)
        .service(links::delete_external_ref)
        .service(links::find_external_ref)
        .service(links::read_forges)
        .service(links::set_forges)
        .service(comments::read_comments)
        .service(comments::create_comment)
        .service(comments::change_comment)
        .service(comments::delete_comment)
        .service(labels::read_labels)
        .service(labels::create_label)
        .service(labels::change_label)
        .service(labels::delete_label)
        .service(labels::create_label_group)
        .service(labels::rename_label_group)
        .service(labels::delete_label_group)
        .service(views::read_views)
        .service(views::create_view)
        .service(views::read_view)
        .service(views::change_view)
        .service(views::delete_view)
        .service(projects::read_projects)
        .service(projects::create_project)
        .service(projects::read_project)
        .service(projects::change_project)
        .service(projects::delete_project)
        .service(projects::read_project_issues)
        .service(projects::create_milestone)
        .service(projects::change_milestone)
        .service(projects::delete_milestone)
        .service(project_updates::read_project_updates)
        .service(project_updates::create_project_update)
        .service(project_updates::change_project_update)
        .service(project_updates::delete_project_update)
        .service(initiatives::read_initiatives)
        .service(initiatives::create_initiative)
        .service(initiatives::read_initiative)
        .service(initiatives::change_initiative)
        .service(initiatives::delete_initiative)
        .service(initiatives::read_docs)
        .service(initiatives::create_doc)
        .service(initiatives::read_doc)
        .service(initiatives::change_doc)
        .service(initiatives::delete_doc)
        .service(first_steps::read_first_steps)
        .service(first_steps::dismiss_first_steps)
        .service(flow::read_flow)
        .service(flow::set_flow)
        .service(pull_requests::read_pull_request_states)
        .service(pull_requests::set_pull_request_states)
        .service(flow::read_ai)
        .service(flow::set_ai)
        .service(flow::test_ai)
        .service(flow::list_ai_models)
        .service(drafts::write_draft)
        .service(budgets::read_budget)
        .service(budgets::set_budget)
        .service(budgets::read_team_budget)
        .service(budgets::set_team_budget)
        .service(cycles::read_cycles)
        .service(cycles::set_cycles)
        .service(cycles::change_cycle)
        .service(cycles::read_cycle_issues)
        .service(insights::read_burnup)
        .service(insights::read_velocity)
        .service(insights::read_cycle_time)
        .service(insights::read_created_closed)
        .service(insights::read_agent_results)
        .service(recurring_tasks::read_recurring_tasks)
        .service(recurring_tasks::read_next_runs)
        .service(recurring_tasks::create_recurring_task)
        .service(recurring_tasks::read_recurring_task)
        .service(recurring_tasks::change_recurring_task)
        .service(recurring_tasks::delete_recurring_task)
        .service(recurring_tasks::run_recurring_task)
        .service(recurring_tasks::read_recurring_task_runs)
        .service(recurring_tasks::read_task_subscription)
        .service(recurring_tasks::follow_task)
        .service(recurring_tasks::unfollow_task)
        .service(issue_templates::read_issue_templates)
        .service(issue_templates::create_issue_template)
        .service(issue_templates::change_issue_template)
        .service(issue_templates::delete_issue_template)
        .service(issue_templates::set_default_template)
        .service(inbox::read_inbox)
        .service(inbox::read_attention)
        .service(inbox::dismiss_failure)
        .service(inbox::read_all)
        .service(inbox::change_notification)
        .service(inbox::archive_notification)
        .service(snoozes::read_snoozed)
        .service(snoozes::snooze_notification)
        .service(snoozes::unsnooze_notification)
        .service(snoozes::set_reminder)
        .service(inbox::read_subscription)
        .service(inbox::change_subscription);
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
        assert!(operations >= 30, "only {operations} operations: route collection is broken");
    }
}
