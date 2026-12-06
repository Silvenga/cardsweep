use super::get_stack::GetStackResponse;
use crate::immich::Immich;
use anyhow::Result;
use reqwest::Method;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateStackPrimaryRequest<'a> {
    primary_asset_id: &'a str,
}

type UpdateStackPrimaryResponse = GetStackResponse;

impl Immich {
    pub async fn update_stack_primary(&self, id: &str, primary: &str) -> Result<()> {
        let request =
            self.build_request(Method::PUT, &["stacks", id])
                .json(&UpdateStackPrimaryRequest {
                    primary_asset_id: primary,
                });
        let _: UpdateStackPrimaryResponse = Self::send(request).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn when_changing_the_cover_then_update_stack_primary_should_send_only_the_primary_id()
    -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/api/stacks/burst"))
            .and(body_json(json!({"primaryAssetId":"raw"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id":"burst","primaryAssetId":"raw","assets":[{"id":"raw"},{"id":"jpeg"}]}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;

        client.update_stack_primary("burst", "raw").await?;

        server.verify().await;
        Ok(())
    }
}
