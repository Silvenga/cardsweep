use crate::immich::Immich;
use anyhow::Result;
use reqwest::Method;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct CheckRequest<'a> {
    assets: Vec<CheckItem<'a>>,
}

#[derive(Serialize)]
struct CheckItem<'a> {
    id: &'a str,
    checksum: &'a str,
}

#[derive(Deserialize)]
pub struct CheckResponse {
    pub results: Vec<CheckResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub id: String,
    pub action: String,
    pub reason: Option<String>,
    pub asset_id: Option<String>,
    pub is_trashed: Option<bool>,
}

impl Immich {
    pub async fn bulk_upload_check(&self, hashes: &[String]) -> Result<CheckResponse> {
        let assets = hashes
            .iter()
            .map(|hash| CheckItem {
                id: hash,
                checksum: hash,
            })
            .collect();
        let request = self
            .build_request(Method::POST, &["assets", "bulk-upload-check"])
            .json(&CheckRequest { assets });
        Self::send(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn when_checking_originals_then_bulk_upload_check_should_send_and_decode_each_checksum()
    -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/assets/bulk-upload-check"))
            .and(header("content-type", "application/json"))
            .and(body_json(
                json!({"assets":[{"id":"a","checksum":"a"},{"id":"b","checksum":"b"}]}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results":[
                {"id":"b","action":"reject","reason":"duplicate","assetId":"raw","isTrashed":true},
                {"id":"a","action":"accept"}
            ]})))
            .expect(1)
            .mount(&server)
            .await;
        let client = Immich::new(format!("{}/api/", server.uri()).parse()?, "test-key")?;

        let response = client.bulk_upload_check(&["a".into(), "b".into()]).await?;

        let [duplicate, accepted] = response.results.as_slice() else {
            panic!("expected two results")
        };
        assert_eq!(
            (
                &*duplicate.id,
                &*duplicate.action,
                duplicate.reason.as_deref(),
                duplicate.asset_id.as_deref(),
                duplicate.is_trashed
            ),
            ("b", "reject", Some("duplicate"), Some("raw"), Some(true))
        );
        assert_eq!(
            (
                &*accepted.id,
                &*accepted.action,
                accepted.reason.as_deref(),
                accepted.asset_id.as_deref(),
                accepted.is_trashed
            ),
            ("a", "accept", None, None, None)
        );
        Ok(())
    }
}
