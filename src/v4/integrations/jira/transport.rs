use super::{Request, Transport};
use crate::ci::remote::Fetch;
use anyhow::{Result, ensure};
use serde_json::Value;
use url::Url;

impl Transport for Fetch {
    async fn send(&self, url: Url, authorization: &str, request: Request) -> Result<Value> {
        let headers = [
            ("Authorization", authorization.to_owned()),
            ("Accept", "application/json".to_owned()),
            ("Content-Type", "application/json".to_owned()),
        ];
        let link = matches!(&request, Request::Post(data) | Request::Put(data)
            if data["object"]["url"].is_string());
        let response = match request {
            Request::Get => return self.get_webhook_json(url, &headers).await,
            Request::Post(data) => {
                self.post_webhook(url, &headers, &serde_json::to_vec(&data)?, true)
                    .await?
            }
            Request::Put(data) => {
                self.put_webhook(url, &headers, &serde_json::to_vec(&data)?)
                    .await?
            }
        };
        // CE treats Jira's per-issue link quota as terminal. Do not retry
        // a published comment or apply this exception to other 413 errors.
        if link
            && response.status == 413
            && response
                .body
                .contains("REMOTE_ISSUE_LINKS_PER_ISSUE_LIMIT_EXCEEDED")
        {
            return Ok(Value::Null);
        }
        ensure!(
            (200..300).contains(&response.status),
            "Jira returned HTTP {}",
            response.status
        );
        Ok(Value::Null)
    }
}
