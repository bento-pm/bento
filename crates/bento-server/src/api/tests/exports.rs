//! Exports of a whole workspace: asked for by an admin, made by the job, downloaded as one archive.

use std::io::Read as _;

use bento_domain::ports::ExportStore;
use bento_domain::{Export, ExportId, ExportStatus};

use super::*;

#[async_trait]
impl ExportStore for Memory {
    async fn request_export(&self, workspace: WorkspaceId, by: MemberId) -> Result<Export> {
        let mut data = self.data();
        let busy = [ExportStatus::Queued, ExportStatus::Running];
        if data.exports.iter().any(|e| e.workspace == workspace && busy.contains(&e.status)) {
            return Err(StoreError::Conflict("workspace_exports_one_at_a_time".into()));
        }
        let export = Export {
            id: ExportId::new(),
            workspace,
            requested_by: by,
            status: ExportStatus::Queued,
            size: None,
            error: None,
            created_at: Utc::now(),
            finished_at: None,
            expires_at: None,
        };
        data.exports.push(export.clone());
        Ok(export)
    }
    async fn exports(&self, workspace: WorkspaceId) -> Result<Vec<Export>> {
        Ok(self.data().exports.iter().rev().filter(|e| e.workspace == workspace).cloned().collect())
    }
    async fn export(&self, workspace: WorkspaceId, id: ExportId) -> Result<Export> {
        let data = self.data();
        data.exports.iter().find(|e| e.workspace == workspace && e.id == id).cloned().ok_or(StoreError::NotFound)
    }
    async fn take_export(&self, _: u32) -> Result<Option<Export>> {
        let mut data = self.data();
        let taken = data.exports.iter_mut().find(|e| e.status == ExportStatus::Queued);
        Ok(taken.map(|e| {
            e.status = ExportStatus::Running;
            e.clone()
        }))
    }
    async fn finish_export(
        &self,
        id: ExportId,
        outcome: std::result::Result<i64, String>,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let mut data = self.data();
        let export = data.exports.iter_mut().find(|e| e.id == id).ok_or(StoreError::NotFound)?;
        (export.status, export.size, export.error) = match outcome {
            Ok(size) => (ExportStatus::Done, Some(size), None),
            Err(e) => (ExportStatus::Failed, None, Some(e)),
        };
        (export.finished_at, export.expires_at) = (Some(Utc::now()), Some(expires_at));
        Ok(())
    }
    async fn purge_exports(&self, _: DateTime<Utc>) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// The workspace, its issues and its attachments; the rest is empty.
    async fn dump(&self, workspace: WorkspaceId, file: &str) -> Result<Value> {
        let data = self.data();
        Ok(match file {
            "workspace" => json!({ "id": workspace }),
            "issues" => data
                .issues
                .iter()
                .filter(|(w, _, _)| *w == workspace)
                .map(|(_, i, description)| json!({ "id": i.id, "title": i.title, "description": description }))
                .collect(),
            "attachments" => data
                .attachments
                .iter()
                .filter(|(w, _)| *w == workspace)
                .map(|(_, a)| json!({ "id": a.id, "issue": a.issue, "file_name": a.file_name }))
                .collect(),
            "docs" => json!([{ "id": "d1", "title": "Plan", "markdown": "# Plan" }]),
            _ => json!([]),
        })
    }
}

/// The files of a `.tar.gz`, by their path under its folder.
fn unpack(archive: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut files = HashMap::new();
    for entry in tar.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let (root, path) = path.split_once('/').unwrap();
        assert!(root.starts_with("bento-export-"), "{root}");
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        files.insert(path.to_owned(), bytes);
    }
    files
}

#[actix_web::test]
async fn an_admin_exports_the_workspace_and_downloads_one_archive() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, stores, files) = fixture(dir.path()).await;
    let app = app!(stores, files);
    let [ann, bob] = [sign_in_as(&app, "ann@b.c").await, sign_in_as(&app, "bob@b.c").await];
    let body = json!({ "name": "Core", "url_key": "core", "color": "red" });
    let (_, me) = ann.json(Method::POST, "/api/v1/workspaces", body).await;
    let ws = format!("/api/v1/workspaces/{}", me["current_workspace"].as_str().unwrap());
    let (_, teams) = ann.json(Method::GET, &format!("{ws}/teams"), Value::Null).await;
    let team = teams[0]["id"].as_str().unwrap().to_owned();
    ann.json(Method::POST, &format!("{ws}/teams/{team}/issues"), json!({ "title": "Ship" })).await;
    let of = format!("{ws}/issues/COR-1/attachments");
    let (_, added) = ann.bytes(Method::POST, &format!("{of}?name=plan.txt"), b"the plan").await;
    let bob_id = memory.credentials("bob@b.c").await.unwrap().unwrap().user;
    memory.data().workspaces[0].1.push((bob_id, Role::Member));

    let exports = format!("{ws}/exports");
    assert_eq!(bob.json(Method::POST, &exports, json!({})).await.0, 403, "admins only");
    assert_eq!(bob.send(TestRequest::with_uri(&exports)).await.0, 403);
    let (status, asked) = ann.json(Method::POST, &exports, json!({})).await;
    assert_eq!((status, &asked["status"]), (200, &json!("queued")));
    let (status, problem) = ann.json(Method::POST, &exports, json!({})).await;
    assert_eq!((status, &problem["message"]), (409, &json!("An export of this workspace is already being made.")));
    let archive = format!("{exports}/{}/archive", asked["id"].as_str().unwrap());
    assert_eq!(ann.send(TestRequest::with_uri(&archive)).await.0, 404, "not made yet");

    let taken = stores.exports.take_export(60).await.unwrap().unwrap();
    crate::export::make_one(&stores, &files, &taken).await;
    let (_, list) = ann.send(TestRequest::with_uri(&exports)).await;
    assert_eq!((&list[0]["status"], &list[0]["error"]), (&json!("done"), &Value::Null), "{list}");
    assert!(list[0]["expires_at"].is_string());

    assert_eq!(bob.send(TestRequest::with_uri(&archive)).await.0, 403);
    let response =
        app.call(TestRequest::with_uri(&archive).cookie_0_18(ann.cookie.clone()).to_request()).await.unwrap();
    assert_eq!(response.status(), 200);
    let disposition = response.headers().get("content-disposition").unwrap().to_str().unwrap().to_owned();
    assert!(disposition.starts_with("attachment; filename=\"bento-core-"), "{disposition}");
    let body = read_body(response).await;
    assert_eq!(Some(i64::try_from(body.len()).unwrap()), list[0]["size"].as_i64());
    let files = unpack(&body);

    let manifest: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
    assert_eq!((&manifest["format"], &manifest["version"]), (&json!("bento-export"), &json!(1)));
    let issues: Value = serde_json::from_slice(&files["issues.json"]).unwrap();
    assert_eq!(issues[0]["title"], "Ship");
    let attachments: Value = serde_json::from_slice(&files["attachments.json"]).unwrap();
    let path = format!("attachments/{}/plan.txt", added["id"].as_str().unwrap());
    assert_eq!(attachments[0]["file"], json!(path));
    assert_eq!(files[&path], b"the plan");
    let docs: Value = serde_json::from_slice(&files["docs.json"]).unwrap();
    assert_eq!((docs[0].get("markdown"), &docs[0]["file"]), (None, &json!("docs/d1.md")), "its text is a file");
    assert_eq!(files["docs/d1.md"], b"# Plan");
    for file in bento_domain::EXPORT_FILES.iter().filter(|f| **f != "workspace") {
        assert!(files.contains_key(&format!("{file}.json")), "{file}");
    }
}
