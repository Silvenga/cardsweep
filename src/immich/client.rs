use anyhow::{Context, Result, ensure};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, RequestBuilder, Url};
use serde::de::DeserializeOwned;
use std::num::NonZeroUsize;
use std::time::Duration;

pub struct Immich {
    http: Client,
    base: Url,
    pub upload_request_buffer: NonZeroUsize,
}

impl Immich {
    pub fn new(base: Url, api_key: &str) -> Result<Self> {
        ensure!(
            matches!(base.scheme(), "http" | "https"),
            "Immich URL must use http or https"
        );
        let http = Client::builder()
            .tls_backend_native()
            .redirect(Policy::none())
            .default_headers(api_key_headers(api_key)?)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .build()?;
        Ok(Self {
            http,
            base,
            upload_request_buffer: NonZeroUsize::new(4096).unwrap(),
        })
    }

    pub fn build_request(&self, method: Method, segments: &[&str]) -> RequestBuilder {
        let mut url = self.base.clone();
        let base_path = self.base.path().trim_end_matches('/');
        url.set_path(base_path);
        {
            let mut path = url.path_segments_mut().expect("HTTP URL has path segments");
            path.pop_if_empty();
            if !base_path.ends_with("/api") {
                path.push("api");
            }
            path.extend(segments);
        }
        self.http.request(method, url)
    }

    pub async fn send<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
        let response = request.send().await?.error_for_status()?;
        ensure!(
            response.status().is_success(),
            "unexpected Immich HTTP status {}",
            response.status()
        );
        Ok(response.json().await?)
    }
}

fn api_key_headers(key: &str) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    let mut value = HeaderValue::from_str(key).context("Invalid API key header")?;
    value.set_sensitive(true);
    headers.insert(HeaderName::from_static("x-api-key"), value);
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_building_a_request_then_the_api_path_should_be_added_only_if_missing() -> Result<()> {
        for (input, expected) in [
            ("http://immich.local:2283", "http://immich.local:2283/api"),
            (
                "https://example.com/photos/",
                "https://example.com/photos/api",
            ),
            (
                "https://example.com/photos/api",
                "https://example.com/photos/api",
            ),
            (
                "https://example.com/photos/api/",
                "https://example.com/photos/api",
            ),
        ] {
            let client = Immich::new(input.parse()?, "key")?;

            let request = client
                .build_request(Method::GET, &["assets", "sample"])
                .build()?;

            assert_eq!(request.url().as_str(), format!("{expected}/assets/sample"));
        }
        Ok(())
    }

    #[test]
    fn when_given_an_api_key_then_headers_should_contain_the_key_as_a_sensitive_value() -> Result<()>
    {
        let headers = api_key_headers("test-key")?;

        let value = &headers["x-api-key"];
        assert_eq!(value, "test-key");
        assert!(value.is_sensitive());
        Ok(())
    }
}
