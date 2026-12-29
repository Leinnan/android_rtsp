//! HTTP server for the ONVIF services and snapshots.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, WWW_AUTHENTICATE};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::soap::{self, Call};
use super::{DEVICE_PATH, MEDIA_PATH, PTZ_PATH, SNAPSHOT_PATH};
use crate::auth::Verdict;
use crate::server::Context;

const MAX_BODY: usize = 64 * 1024;
/// Longest a connection stays open; clients reconnect as needed.
const CONNECTION_LIFETIME: Duration = Duration::from_secs(60);
const WRONG_LOGIN_DELAY: Duration = Duration::from_millis(500);

type Reply = Response<Full<Bytes>>;

/// Serves one HTTP connection. `local` is the address the client reached.
pub async fn serve(context: Arc<Context>, stream: TcpStream, local: SocketAddr) {
    let service = service_fn(move |request| {
        let context = Arc::clone(&context);
        async move { Ok::<_, Infallible>(answer(&context, request, local).await) }
    });
    let connection =
        hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service);
    let _ = tokio::time::timeout(CONNECTION_LIFETIME, connection).await;
}

fn reply(status: StatusCode, content_type: &str, body: impl Into<Bytes>) -> Reply {
    let mut response = Response::new(Full::new(body.into()));
    *response.status_mut() = status;
    if let Ok(value) = content_type.parse() {
        response.headers_mut().insert(CONTENT_TYPE, value);
    }
    response
}

fn empty(status: StatusCode) -> Reply {
    reply(
        status,
        "text/plain",
        status.canonical_reason().unwrap_or(""),
    )
}

async fn unauthorized(context: &Context, verdict: Verdict) -> Reply {
    if verdict == Verdict::Wrong {
        tokio::time::sleep(WRONG_LOGIN_DELAY).await;
    }
    let mut response = empty(StatusCode::UNAUTHORIZED);
    if let Ok(challenge) = context.login.challenge(verdict == Verdict::Stale).parse() {
        response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
    }
    response
}

async fn answer(context: &Context, request: Request<Incoming>, local: SocketAddr) -> Reply {
    let authorization = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let request_uri = request.uri().path_and_query().map_or_else(
        || request.uri().path(),
        hyper::http::uri::PathAndQuery::as_str,
    );
    let login =
        context
            .login
            .check_digest(request.method().as_str(), request_uri, authorization, false);
    match (request.method(), request.uri().path()) {
        (&Method::GET, SNAPSHOT_PATH) => {
            if login != Verdict::Granted {
                return unauthorized(context, login).await;
            }
            match context.snapshots.take(&*context.host).await {
                Some(jpeg) => {
                    let mut response = reply(StatusCode::OK, "image/jpeg", jpeg);
                    response.headers_mut().insert(
                        CACHE_CONTROL,
                        hyper::header::HeaderValue::from_static("no-store"),
                    );
                    response
                }
                None => empty(StatusCode::SERVICE_UNAVAILABLE),
            }
        }
        (&Method::POST, DEVICE_PATH | MEDIA_PATH | PTZ_PATH) => {
            let Ok(body) = Limited::new(request.into_body(), MAX_BODY).collect().await else {
                return empty(StatusCode::PAYLOAD_TOO_LARGE);
            };
            let body = body.to_bytes();
            let Some(call) = std::str::from_utf8(&body).ok().and_then(Call::parse) else {
                // Some clients, curl among them, leave the body out until
                // they have the login challenge.
                return if login == Verdict::Granted {
                    empty(StatusCode::BAD_REQUEST)
                } else {
                    unauthorized(context, login).await
                };
            };
            // Clients need the camera's clock before they can log in with
            // WS-Security.
            if call.operation != "GetSystemDateAndTime" {
                let login = match (&login, &call.token) {
                    (Verdict::Granted, _) | (_, None) => login,
                    (_, Some(token)) => context.login.check_token(token),
                };
                if login != Verdict::Granted {
                    return unauthorized(context, login).await;
                }
            }
            let (ok, xml) = soap::respond(context, &call, local);
            let status = if ok {
                StatusCode::OK
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            reply(status, "application/soap+xml; charset=utf-8", xml)
        }
        (_, SNAPSHOT_PATH | DEVICE_PATH | MEDIA_PATH | PTZ_PATH) => {
            empty(StatusCode::METHOD_NOT_ALLOWED)
        }
        _ => empty(StatusCode::NOT_FOUND),
    }
}
