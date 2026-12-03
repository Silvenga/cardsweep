use super::get_stack::StackRef;
use crate::immich::Immich;
use anyhow::Result;
use chrono::{DateTime, FixedOffset};
use reqwest::Method;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exif {
    pub date_time_original: Option<DateTime<FixedOffset>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetAssetResponse {
    pub id: String,
    pub checksum: String,
    pub is_trashed: bool,
    pub is_offline: bool,
    pub library_id: Option<String>,
    pub file_created_at: DateTime<FixedOffset>,
    pub exif_info: Option<Exif>,
    pub stack: Option<StackRef>,
}

impl Immich {
    pub async fn get_asset(&self, id: &str) -> Result<GetAssetResponse> {
        Self::send(self.build_request(Method::GET, &["assets", id])).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_bytes, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn when_reading_an_asset_then_get_asset_should_decode_its_reconciliation_fields()
    -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/assets/raw")).and(body_bytes(b""))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id":"raw", "checksum":"checksum", "isTrashed":false, "isOffline":true, "libraryId":"external",
                "fileCreatedAt":"2026-12-02T07:36:03.001-06:00", "exifInfo":{"dateTimeOriginal":"2026-12-02T07:36:03-06:00"}, "stack":{"id":"burst"}
            }))).expect(1).mount(&server).await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;

        let asset = client.get_asset("raw").await?;

        assert_eq!(asset.id, "raw");
        assert_eq!(asset.checksum, "checksum");
        assert!(!asset.is_trashed);
        assert!(asset.is_offline);
        assert_eq!(asset.library_id.as_deref(), Some("external"));
        assert_eq!(
            asset.file_created_at.to_rfc3339(),
            "2026-12-02T07:36:03.001-06:00"
        );
        assert_eq!(
            asset
                .exif_info
                .unwrap()
                .date_time_original
                .unwrap()
                .to_rfc3339(),
            "2026-12-02T07:36:03-06:00"
        );
        assert_eq!(asset.stack.unwrap().id, "burst");
        Ok(())
    }
}
