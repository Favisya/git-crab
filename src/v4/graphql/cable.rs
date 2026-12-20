//! Same-origin Action Cable transport for CE's GraphqlChannel.
use super::{ApiRequest, ApiSchema, DENIED, mr_list};
use crate::{App, access::WebResult, sessions};
use async_graphql::{
    Context, Error, InputValueResult, Request, Result, Scalar, ScalarType, Subscription, Value,
    parser::types::OperationType,
};
use axum::{
    Extension,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::HeaderMap,
    response::Response,
};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    sync::broadcast,
    time::{Duration, interval},
};
use tokio_stream::StreamMap;

pub(super) type Updates = broadcast::Sender<i64>;

struct IssuableId(mr_list::MergeRequestId);

#[Scalar(name = "IssuableID")]
impl ScalarType for IssuableId {
    fn parse(value: Value) -> InputValueResult<Self> {
        mr_list::MergeRequestId::parse(value)
            .map(Self)
            .map_err(|e| e.propagate())
    }

    fn to_value(&self) -> Value {
        self.0.to_value()
    }
}

pub(super) struct Subscriptions;

#[Subscription]
impl Subscriptions {
    async fn merge_request_reviewers_updated<'a>(
        &self,
        ctx: &'a Context<'_>,
        issuable_id: IssuableId,
    ) -> Result<impl Stream<Item = Result<mr_list::MergeRequestObject>> + 'a> {
        let request = ctx.data::<ApiRequest>()?;
        let mut events = ctx.data::<Updates>()?.subscribe();
        let IssuableId(mr_list::MergeRequestId(id)) = issuable_id;
        Ok(async_stream::try_stream! {
            loop {
                match events.recv().await {
                    Ok(changed) if changed != id => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                    // A slow client needs only the current state.
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
                // A tab can outlive a session or membership. Recheck both before
                // resolving the GraphQL selection through the normal read path.
                let actor = super::super::viewer(&request.app, &request.headers).await
                    .map_err(|_| Error::new(DENIED))?;
                if actor != request.actor { break; }
                let Some(review) = mr_list::by_id(ctx, mr_list::MergeRequestId(id)).await? else { break };
                yield review;
            }
        })
    }
}

pub(super) async fn upgrade(
    State(app): State<App>,
    Extension(schema): Extension<ApiSchema>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> WebResult<Response> {
    if !sessions::same_origin(&app, &headers)
        || sessions::browser_session_digest(&headers).is_none()
    {
        return Err(crate::access::missing());
    }
    let actor = super::super::viewer(&app, &headers).await?;
    let request = ApiRequest {
        app,
        actor,
        headers,
    };
    Ok(socket
        .protocols(["actioncable-v1-json"])
        .max_frame_size(128 * 1024)
        .max_message_size(128 * 1024)
        .on_upgrade(move |socket| async move {
            let _ = serve(socket, schema, request).await;
        }))
}

#[derive(Deserialize)]
struct Command {
    command: String,
    identifier: String,
}

#[derive(Deserialize)]
struct Channel {
    channel: String,
    #[serde(flatten)]
    request: Request,
}

fn subscription(identifier: &str) -> Option<Request> {
    let Channel {
        channel,
        mut request,
    } = serde_json::from_str(identifier).ok()?;
    if channel != "GraphqlChannel"
        || request.operation_name.as_deref() != Some("mergeRequestReviewersUpdated")
    {
        return None;
    }
    let document = request.parsed_query().ok()?;
    if document
        .operations
        .iter()
        .any(|(_, op)| op.node.ty != OperationType::Subscription)
    {
        return None;
    }
    Some(request.disable_introspection())
}

async fn serve(
    mut socket: WebSocket,
    schema: ApiSchema,
    request: ApiRequest,
) -> Result<(), axum::Error> {
    let mut streams = StreamMap::new();
    let mut ping = interval(Duration::from_secs(3));
    socket.send(Message::text(r#"{"type":"welcome"}"#)).await?;
    loop {
        let reply = tokio::select! {
            _ = ping.tick() => json!({"type":"ping", "message":chrono::Utc::now().timestamp()}),
            Some((identifier, result)) = streams.next(), if !streams.is_empty() => {
                json!({"identifier":identifier, "message":{"result":result, "more":true}})
            }
            incoming = socket.recv() => {
                let Some(incoming) = incoming else {break};
                let text = match incoming? {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(Command { command, identifier }) = serde_json::from_str(&text) else { break };
                if command == "unsubscribe" {
                    streams.remove(&identifier);
                    continue;
                }
                if command != "subscribe" { continue; }
                if streams.len() < 16 && let Some(query) = subscription(&identifier) {
                    streams.insert(identifier.clone(), schema.execute_stream(query.data(request.clone())));
                    json!({"type":"confirm_subscription", "identifier":identifier})
                } else {
                    json!({"type":"reject_subscription", "identifier":identifier})
                }
            }
        };
        socket.send(Message::text(reply.to_string())).await?;
    }
    Ok(())
}

#[test]
fn cable_accepts_subscriptions_only() {
    fn channel(query: &str) -> String {
        json!({
            "channel":"GraphqlChannel",
            "operationName":"mergeRequestReviewersUpdated",
            "nonce":"test",
            "variables":{"issuableId":"gid://gitlab/MergeRequest/42"},
            "query":query,
        })
        .to_string()
    }
    let watch = "subscription mergeRequestReviewersUpdated($issuableId: IssuableID!) {
        mergeRequestReviewersUpdated(issuableId: $issuableId) { id }
    }";
    assert!(subscription(&channel(watch)).is_some());
    assert!(
        subscription(&channel(
            "query mergeRequestReviewersUpdated { currentUser { id } }"
        ))
        .is_none()
    );
    assert!(subscription(&channel(&format!("{watch} mutation Other {{ update }}"))).is_none());
}
