use crate::immich::Immich;
use anyhow::Result;
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use futures_util::TryStreamExt;
use reqwest::multipart::{Form, Part};
use reqwest::{Body, Method};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Instant;
use tokio::fs::File;
use tokio::sync::oneshot;
use tokio_util::io::ReaderStream;

pub struct UploadAssetRequest {
    pub source_path: PathBuf,
    pub filename: String,
    pub file_created_at: DateTime<FixedOffset>,
    pub file_modified_at: DateTime<Utc>,
    pub override_date: bool,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UploadStatus {
    Created,
    Duplicate,
}

#[derive(Deserialize)]
pub struct UploadAssetResponse {
    pub id: String,
    pub status: UploadStatus,
}

impl Immich {
    pub async fn upload_asset(&self, request: &UploadAssetRequest) -> Result<UploadAssetResponse> {
        self.send_upload(request, None).await
    }

    pub(crate) async fn send_upload(
        &self,
        request: &UploadAssetRequest,
        body_done: Option<oneshot::Sender<Instant>>,
    ) -> Result<UploadAssetResponse> {
        let name = &request.filename;
        let date = request
            .file_created_at
            .to_rfc3339_opts(SecondsFormat::Millis, false);
        let file = File::open(&request.source_path).await?;
        let length = file.metadata().await?.len();
        let stream = ReaderStream::with_capacity(
            file,
            self.upload_request_buffer.get().min(length as usize),
        );
        let body = match body_done {
            None => Body::wrap_stream(stream),
            Some(sender) => {
                let mut sender = Some(sender);
                let mut consumed = 0;
                Body::wrap_stream(stream.inspect_ok(move |chunk| {
                    consumed += chunk.len() as u64;
                    if consumed == length
                        && let Some(sender) = sender.take()
                    {
                        let _ = sender.send(Instant::now());
                    }
                }))
            }
        };
        let original = Part::stream_with_length(body, length)
            .mime_str(
                mime_guess::from_path(&request.source_path)
                    .first_or_octet_stream()
                    .as_ref(),
            )?
            .file_name(name.to_owned());
        let mut form = Form::new()
            .part("assetData", original)
            .text("fileCreatedAt", date.clone())
            .text("fileModifiedAt", request.file_modified_at.to_rfc3339());
        if request.override_date {
            let xmp = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:exif="http://ns.adobe.com/exif/1.0/" exif:DateTimeOriginal="{date}"/></rdf:RDF></x:xmpmeta>"#
            );
            form = form.part(
                "sidecarData",
                Part::text(xmp)
                    .file_name(format!("{name}.xmp"))
                    .mime_str("application/rdf+xml")?,
            );
        }
        Self::send(
            self.build_request(Method::POST, &["assets"])
                .multipart(form),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use futures_util::stream;
    use multer::{Multipart, parse_boundary};
    use roxmltree::Document;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::io::{self, Write};
    use std::num::NonZeroUsize;
    use std::time::Duration;
    use tempfile::{Builder, NamedTempFile};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct RecordedPart {
        filename: Option<String>,
        media_type: Option<String>,
        bytes: Vec<u8>,
    }

    async fn upload_parts(server: &MockServer) -> Result<BTreeMap<String, RecordedPart>> {
        let requests = server.received_requests().await.unwrap();
        let [request] = requests.try_into().expect("expected exactly one upload");
        assert_eq!(
            request.headers["content-length"]
                .to_str()?
                .parse::<usize>()?,
            request.body.len()
        );
        let boundary = parse_boundary(request.headers["content-type"].to_str()?)?;
        let mut multipart =
            Multipart::new(stream::iter([Ok::<_, io::Error>(request.body)]), boundary);
        let mut parts = BTreeMap::new();
        while let Some(field) = multipart.next_field().await? {
            let name = field.name().context("unnamed multipart field")?.to_owned();
            let part = RecordedPart {
                filename: field.file_name().map(str::to_owned),
                media_type: field.content_type().map(ToString::to_string),
                bytes: field.bytes().await?.to_vec(),
            };
            assert!(
                parts.insert(name.clone(), part).is_none(),
                "duplicate field: {name}"
            );
        }
        Ok(parts)
    }

    #[tokio::test]
    async fn when_no_override_is_planned_then_upload_asset_should_send_only_the_original_and_dates()
    -> Result<()> {
        let server = MockServer::start().await;
        let response_delay = Duration::from_millis(25);
        Mock::given(method("POST"))
            .and(path("/assets"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(response_delay)
                    .set_body_json(json!({"id":"jpeg","status":"duplicate"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let mut client = Immich::new(server.uri().parse()?, "test-key")?;
        client.upload_request_buffer = NonZeroUsize::new(3).unwrap();
        let mut input = Builder::new().suffix(".jpg").tempfile()?;
        input.write_all(b"\xff\xd8photo")?;
        let request = UploadAssetRequest {
            filename: "DSC00450.JPG".into(),
            source_path: input.path().into(),
            file_modified_at: "2026-12-02T19:45:06Z".parse()?,
            file_created_at: "2026-12-02T07:36:03-06:00".parse()?,
            override_date: false,
        };

        let (sender, mut receiver) = oneshot::channel();

        let start = Instant::now();
        let upload = client.send_upload(&request, Some(sender)).await?;
        let end = Instant::now();

        let handoff = receiver.try_recv()?;
        assert!(handoff >= start);
        assert!(end - handoff >= response_delay);
        let parts = upload_parts(&server).await?;
        assert_eq!(parts.len(), 3);
        assert_eq!(parts["assetData"].filename.as_deref(), Some("DSC00450.JPG"));
        assert_eq!(parts["assetData"].media_type.as_deref(), Some("image/jpeg"));
        assert_eq!(parts["assetData"].bytes, b"\xff\xd8photo");
        assert_eq!(
            parts["fileCreatedAt"].bytes,
            b"2026-12-02T07:36:03.000-06:00"
        );
        assert_eq!(parts["fileModifiedAt"].bytes, b"2026-12-02T19:45:06+00:00");
        assert_eq!(upload.id, "jpeg");
        assert!(matches!(upload.status, UploadStatus::Duplicate));
        Ok(())
    }

    #[tokio::test]
    async fn when_an_override_is_planned_then_upload_asset_should_attach_a_separate_timestamp_sidecar()
    -> Result<()> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/assets"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"id":"raw","status":"created"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let client = Immich::new(server.uri().parse()?, "test-key")?;
        let mut input = NamedTempFile::new()?;
        input.write_all(b"\x00\xffSony\r\n\x80")?;
        let request = UploadAssetRequest {
            filename: "DSC00450.ARW".into(),
            source_path: input.path().into(),
            file_modified_at: "2026-12-02T19:45:06Z".parse()?,
            file_created_at: "2026-12-02T07:36:03.001-06:00".parse()?,
            override_date: true,
        };

        let upload = client.upload_asset(&request).await?;

        let parts = upload_parts(&server).await?;
        assert_eq!(parts.len(), 4);
        assert_eq!(parts["assetData"].filename.as_deref(), Some("DSC00450.ARW"));
        assert_eq!(parts["assetData"].bytes, b"\x00\xffSony\r\n\x80");
        assert_eq!(
            parts["fileCreatedAt"].bytes,
            b"2026-12-02T07:36:03.001-06:00"
        );
        assert_eq!(parts["fileModifiedAt"].bytes, b"2026-12-02T19:45:06+00:00");
        let sidecar = &parts["sidecarData"];
        assert_eq!(sidecar.filename.as_deref(), Some("DSC00450.ARW.xmp"));
        assert_eq!(sidecar.media_type.as_deref(), Some("application/rdf+xml"));
        let xmp = Document::parse(str::from_utf8(&sidecar.bytes)?)?;
        let dates: Vec<_> = xmp
            .descendants()
            .filter(|n| {
                n.has_tag_name(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "Description"))
            })
            .filter_map(|n| n.attribute(("http://ns.adobe.com/exif/1.0/", "DateTimeOriginal")))
            .collect();
        assert_eq!(dates, ["2026-12-02T07:36:03.001-06:00"]);
        assert_eq!(upload.id, "raw");
        assert!(matches!(upload.status, UploadStatus::Created));
        Ok(())
    }
}
