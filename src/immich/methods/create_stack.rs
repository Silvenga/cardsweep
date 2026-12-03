use super::get_stack::StackRef;
use crate::immich::Immich;
use anyhow::Result;
use reqwest::Method;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateStackRequest<'a> {
    asset_ids: &'a [&'a str],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateStackResponse {
    pub id: String,
    pub primary_asset_id: String,
    pub assets: Vec<StackRef>,
}

impl Immich {
    pub async fn create_stack(&self, ids: &[&str]) -> Result<CreateStackResponse> {
        let request = self
            .build_request(Method::POST, &["stacks"])
            .json(&CreateStackRequest { asset_ids: ids });
        Self::send(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn when_creating_a_stack_then_create_stack_should_send_ids_in_caller_order() -> Result<()>
    {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/stacks"))
            .and(body_json(json!({"assetIds":["z","a"]})))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                json!({"id":"burst","primaryAssetId":"z","assets":[{"id":"z"},{"id":"a"}]}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;

        let stack = client.create_stack(&["z", "a"]).await?;

        assert_eq!(stack.primary_asset_id, "z");
        Ok(())
    }
}
