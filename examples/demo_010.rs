// Topic: path

use std::{collections::HashMap, net::SocketAddr};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    Router,
    extract::{ConnectInfo, FromRequestParts, Path, Request, rejection::PathRejection},
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use tower_http::set_header::SetResponseHeaderLayer;

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(async || "hello world").post(handle_login))
        .route("/{role}/{job}", get(handle_job))
        .layer(middleware::from_fn(handle_header))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'"),
        ))
        .into_make_service_with_connect_info::<SocketAddr>();

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            handle_signal().await;
            tracing::info!("server shut down");
        })
        .await
        .unwrap();
}

// 1. auth passwd
fn hash_passwd(x: &str) -> Result<String, String> {
    // let salt = SaltString::generate();
    let res = Argon2::default()
        .hash_password(x.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(res.to_string())
}

fn verify_passwd(x: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|r| Argon2::default().verify_password(x.as_bytes(), &r).is_ok())
}

async fn handle_hash(x: String) -> String {
    tokio::task::spawn_blocking(move || hash_passwd(&x).unwrap())
        .await
        .unwrap()
}

async fn handle_verify(x: String, hash: Option<String>) -> bool {
    let (hash, real) = match hash {
        Some(x) => (x, true),
        None => (String::new(), false),
    };
    let res = tokio::task::spawn_blocking(move || verify_passwd(&x, &hash))
        .await
        .unwrap();
    res && real
}

async fn handle_login() -> impl IntoResponse {
    if handle_verify(handle_hash("hello".to_string()).await, None).await {
        "it works"
    } else {
        "did not work"
    }
}

// 2. custom extractor
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "role", rename_all = "lowercase")]
enum MyRole {
    Admin,
    Staff,
    Super,
}

struct MyJob {
    role: MyRole,
    name: String,
}

impl MyJob {
    fn run(&self) -> String {
        format!("{} is {:?}", self.name, self.role)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for MyJob {
    type Rejection = PathRejection;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        // extract path params from req
        let Path(x) = Path::<HashMap<String, String>>::from_request_parts(parts, state).await?;
        Ok(Self {
            role: MyRole::Admin,
            name: x.get("job").unwrap().to_owned(),
        })
    }
}

struct MyClient(String);

impl<S: Send + Sync> FromRequestParts<S> for MyClient {
    type Rejection = ();
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let res = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|x| x.0.ip().to_string());
        Ok(Self(res.unwrap()))
    }
}

async fn handle_job(x: MyJob, MyClient(y): MyClient) -> impl IntoResponse {
    x.run() + y.as_str()
}

#[sqlx::test]
async fn test_db(db: sqlx::PgPool) {
    db.close().await;
}

// 3. middleware header
async fn handle_header(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let out = res.headers_mut();
    let csp = "default-src 'self'";
    for (name, val) in [
        (header::CONTENT_SECURITY_POLICY, csp),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        out.entry(name).or_insert(HeaderValue::from_static(val));
    }
    res
}

// use tokio_util::sync::CancellationToken;
async fn handle_signal() {
    let a1 = async { tokio::signal::ctrl_c().await.unwrap() };
    #[cfg(unix)]
    let a2 = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .unwrap()
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let a3 = std::future::pending::<()>();
    tokio::select! {
        _ = a1 => {},
        _ = a2 => {},
    }
}
