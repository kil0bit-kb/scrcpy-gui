//! The HTTP side: one stateless `POST /mcp` endpoint answering with JSON.

use std::future::Future;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use serde_json::Value;

use super::protocol::{self, Rpc};

const BODY_LIMIT: usize = 1 << 20;
const LOCAL_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

/// What the server needs from the app.
pub trait Backend: Send + Sync + 'static {
    /// Read per request, so a regenerated token applies at once.
    fn token(&self) -> String;
    /// A request arrived; `info` is the client's name and version from `initialize`.
    fn seen(&self, user_agent: &str, info: Option<(String, Option<String>)>);
    /// Runs a known tool and returns its MCP result.
    fn call(&self, name: String, arguments: Value) -> impl Future<Output = Value> + Send;
}

pub fn router<B: Backend>(backend: Arc<B>, port: u16) -> Router {
    Router::new()
        .route("/mcp", any(handle::<B>))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state((backend, port))
}

fn origin_allowed(origin: &str) -> bool {
    let Some((_, authority)) = origin.split_once("://") else { return false };
    LOCAL_HOSTS.iter().any(|host| {
        authority.strip_prefix(host).is_some_and(|rest| {
            rest.is_empty() || rest.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok())
        })
    })
}

/// Refuses DNS rebinding: the name the client used must be this machine's.
fn host_allowed(host: &str, port: u16) -> bool {
    LOCAL_HOSTS.iter().any(|local| host.eq_ignore_ascii_case(&format!("{local}:{port}")))
}

/// Compares in constant time for a given length.
fn token_matches(authorization: &str, token: &str) -> bool {
    let Some((scheme, given)) = authorization.split_once(' ') else { return false };
    scheme.eq_ignore_ascii_case("bearer")
        && !token.is_empty()
        && given.len() == token.len()
        && given.bytes().zip(token.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

async fn handle<B: Backend>(
    State((backend, port)): State<(Arc<B>, u16)>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let text = |name| headers.get(name).map(|v: &header::HeaderValue| v.to_str().unwrap_or_default());
    if text(header::ORIGIN).is_some_and(|o| !origin_allowed(o)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !text(header::HOST).is_some_and(|h| host_allowed(h, port)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !text(header::AUTHORIZATION).is_some_and(|a| token_matches(a, &backend.token())) {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
    }
    if method != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response();
    }
    let user_agent = text(header::USER_AGENT).unwrap_or_default();
    let (reply, info) = match protocol::parse(&body) {
        Rpc::Accepted => (None, None),
        Rpc::Reply { body, client } => (Some(body), client),
        Rpc::Call { id, name, arguments } => {
            backend.seen(user_agent, None);
            let result = backend.call(name, arguments).await;
            return json(protocol::response(id, result));
        }
    };
    backend.seen(user_agent, info);
    match reply {
        Some(body) => json(body),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn json(body: Value) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Stub;

    impl Backend for Stub {
        fn token(&self) -> String {
            "secret".into()
        }
        fn seen(&self, _: &str, _: Option<(String, Option<String>)>) {}
        async fn call(&self, name: String, _: Value) -> Value {
            protocol::success(json!({ "called": name }))
        }
    }

    #[test]
    fn origin_host_and_token_checks() {
        for ok in ["http://127.0.0.1", "http://localhost:3000", "https://[::1]:8"] {
            assert!(origin_allowed(ok), "{ok}");
        }
        for bad in ["null", "http://evil.example", "http://localhost.evil.example", "http://127.0.0.1@evil", "http://localhost:x"] {
            assert!(!origin_allowed(bad), "{bad}");
        }
        assert!(host_allowed("127.0.0.1:47821", 47821) && host_allowed("localhost:47821", 47821));
        assert!(host_allowed("[::1]:47821", 47821));
        for bad in ["127.0.0.1", "127.0.0.1:1", "evil.example:47821", ""] {
            assert!(!host_allowed(bad, 47821), "{bad}");
        }
        assert!(token_matches("Bearer abc", "abc"));
        for bad in ["Bearer abd", "Bearer ab", "Bearer ", "abc", "Basic abc"] {
            assert!(!token_matches(bad, "abc"), "{bad}");
        }
        assert!(!token_matches("Bearer ", ""));
    }

    #[tokio::test]
    async fn serves_over_real_http() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router(Arc::new(Stub), port)).await });
        let url = format!("http://127.0.0.1:{port}/mcp");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let post = |body: Value| client.post(&url).body(body.to_string());
        let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });

        for request in [post(init.clone()), post(list.clone()).bearer_auth("wrong")] {
            let reply = request.send().await.unwrap();
            assert_eq!(reply.status(), 401);
            assert_eq!(reply.headers()["www-authenticate"], "Bearer");
        }
        let reply = post(init).bearer_auth("secret").send().await.unwrap();
        assert_eq!(reply.status(), 200);
        let reply: Value = reply.json().await.unwrap();
        assert_eq!(reply["result"]["serverInfo"]["name"], "scrcpy-gui");
        let reply: Value = post(list.clone()).bearer_auth("secret").send().await.unwrap().json().await.unwrap();
        assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), protocol::tools().len());
        let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "app_status" } });
        let reply: Value = post(call).bearer_auth("secret").send().await.unwrap().json().await.unwrap();
        assert_eq!(reply["result"]["structuredContent"]["called"], "app_status");
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(post(note).bearer_auth("secret").send().await.unwrap().status(), 202);

        for request in [client.get(&url), client.delete(&url)] {
            let reply = request.bearer_auth("secret").send().await.unwrap();
            assert_eq!(reply.status(), 405);
            assert_eq!(reply.headers()["allow"], "POST");
        }
        let foreign = post(list.clone()).bearer_auth("secret").header("origin", "http://evil.example");
        assert_eq!(foreign.send().await.unwrap().status(), 403);
        let rebound = post(list).bearer_auth("secret").header("host", "evil.example");
        assert_eq!(rebound.send().await.unwrap().status(), 403);
        let big = client.post(&url).bearer_auth("secret").body("x".repeat(BODY_LIMIT + 1));
        assert_eq!(big.send().await.unwrap().status(), 413);
    }
}
