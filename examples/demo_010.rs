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
use sqlx::{
    AssertSqlSafe, FromRow,
    postgres::{PgPoolOptions, PgRow},
};
use tower_http::set_header::SetResponseHeaderLayer;

#[tokio::main]
async fn main() {
    let db = PgPoolOptions::new().connect("url").await.unwrap();
    let _users = handle_db::<User>(&db).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(async || "hello world").post(handle_login))
        .route("/{role}/{job}", get(handle_job))
        .layer(middleware::map_response(handle_res))
        .layer(middleware::from_fn(handle_header))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'"),
        ))
        .method_not_allowed_fallback(async || "not allowed")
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
        // parts.extract::<User>().await;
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

async fn handle_res(res: Response) -> Response {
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

#[allow(unused)]
async fn handle_watch() {
    let (tx, mut rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        let _ = tx.send(true);
    });
    tokio::select! {
        _ = rx.changed() => println!("signalled, value = {}", *rx.borrow()),
        _ = tokio::time::sleep(tokio::time::Duration::from_secs(3)) => println!("timed out"),
    }
}

#[allow(unused)]
async fn handle_sql(db: &sqlx::PgPool, x: &str) -> std::io::Result<()> {
    let res = std::fs::read_to_string(x)?;
    for stmt in res.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(AssertSqlSafe(stmt)).execute(db).await.unwrap();
    }
    Ok(())
}

#[allow(unused)]
#[derive(sqlx::FromRow)]
struct User {
    id: i64,
    name: String,
    address: String,
}

async fn handle_db<T>(db: &sqlx::PgPool) -> sqlx::Result<Vec<T>>
where
    T: for<'a> FromRow<'a, PgRow> + Unpin + Send,
{
    sqlx::query_as("select id, name, address from users")
        .fetch_all(db)
        .await
}
