//! Downloads the images GPUI draws: avatars, and images in pull request text.

use std::future::Future;
use std::pin::Pin;

use gpui_kit::http_client::http::HeaderValue;
use gpui_kit::http_client::{AsyncBody, HttpClient, Request, Response, Url};
use tokio::runtime::Handle;

/// GPUI ships without an HTTP client and loads no remote image until it is given one.
///
/// It sends no GitHub token. The URLs come from text that any GitHub account can write.
pub struct Images {
    client: reqwest::Client,
    runtime: Handle,
}

impl Images {
    pub fn new(runtime: Handle) -> Self {
        Self {
            client: reqwest::Client::new(),
            runtime,
        }
    }
}

type Answer = Pin<Box<dyn Future<Output = anyhow::Result<Response<AsyncBody>>> + Send>>;

impl HttpClient for Images {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> Answer {
        let client = self.client.clone();
        // reqwest needs Tokio, and GPUI polls this on an executor of its own.
        let download = self.runtime.spawn(async move {
            let answer = client.get(request.uri().to_string()).send().await?;
            let status = answer.status().as_u16();
            let body = answer.bytes().await?;
            anyhow::Ok(
                Response::builder()
                    .status(status)
                    .body(AsyncBody::from_bytes(body))?,
            )
        });
        Box::pin(async move { download.await? })
    }
}
