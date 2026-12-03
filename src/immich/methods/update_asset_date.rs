use super::get_asset::GetAssetResponse;
use crate::immich::Immich;
use anyhow::Result;
use chrono::{DateTime, FixedOffset, SecondsFormat};
use reqwest::Method;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateAssetDateRequest {
    date_time_original: String,
}

impl Immich {
    pub async fn update_asset_date(&self, id: &str, date: DateTime<FixedOffset>) -> Result<()> {
        let request =
            self.build_request(Method::PUT, &["assets", id])
                .json(&UpdateAssetDateRequest {
                    date_time_original: date.to_rfc3339_opts(SecondsFormat::Millis, false),
                });
        let _: GetAssetResponse = Self::send(request).await?;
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
    async fn when_correcting_a_timestamp_then_update_asset_date_should_send_only_the_new_capture_time()
    -> Result<()> {
        let server = MockServer::start().await;
        let date = "2026-12-02T07:36:03.001-06:00";
        Mock::given(method("PUT")).and(path("/assets/raw"))
            .and(body_json(json!({"dateTimeOriginal":date})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"raw","checksum":"checksum","isTrashed":false,"isOffline":false,"fileCreatedAt":date})))
            .expect(1).mount(&server).await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;

        client.update_asset_date("raw", date.parse()?).await?;

        server.verify().await;
        Ok(())
    }
}
