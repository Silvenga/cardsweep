use crate::immich::Immich;
use anyhow::Result;
use reqwest::Method;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct StackRef {
    pub id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetStackResponse {
    pub id: String,
    pub primary_asset_id: String,
    pub assets: Vec<StackRef>,
}

impl Immich {
    pub async fn get_stack(&self, id: &str) -> Result<GetStackResponse> {
        Self::send(self.build_request(Method::GET, &["stacks", id])).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_bytes, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn when_reading_a_stack_then_get_stack_should_preserve_the_server_order() -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/stacks/burst"))
            .and(body_bytes(b""))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id":"burst","primaryAssetId":"z","assets":[{"id":"z"},{"id":"a"}]}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;

        let stack = client.get_stack("burst").await?;

        assert_eq!(stack.id, "burst");
        assert_eq!(stack.primary_asset_id, "z");
        let ids: Vec<_> = stack.assets.iter().map(|asset| asset.id.as_str()).collect();
        assert_eq!(ids, ["z", "a"]);
        Ok(())
    }
}
