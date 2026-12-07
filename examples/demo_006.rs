// Topic: macros

use axum::{
    Json, Router,
    extract::{
        FromRef, FromRequest, FromRequestParts, Path, Request, State,
        rejection::{JsonRejection, PathRejection},
    },
    response::IntoResponse,
    routing::get,
};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};
use tower::ServiceBuilder;
use tower_http::{
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing::Span;
use tracing_subscriber::EnvFilter;
use url::Url;

#[tokio::main]
async fn main() {
    // 1. env load
    dotenvy::dotenv().ok();
    let config = MyConfig::new();

    // 2. logger
    let logger = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()));

    if config.prod {
        logger
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .init();
    } else {
        logger.init();
    }

    // 3. create db
    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.db_url)
        .await
        .expect("fail to start db");

    sqlx::migrate!().run(&db).await.expect("fail to migrate db");
    tracing::info!("db starts ok");

    // 4. state
    let app_state = AppState { db, config };

    // 5. web server
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route(
            "/",
            get(handle_config).post(list_users).put(handle_api_json),
        )
        .fallback_service(ServeDir::new("./static").not_found_service(ServeFile::new("404.html")))
        .layer(CorsLayer::permissive())
        .layer(
            ServiceBuilder::new()
                .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
                .layer(TraceLayer::new_for_http().make_span_with(handle_req_id))
                .layer(PropagateRequestIdLayer::x_request_id()),
        )
        .with_state(app_state);

    axum::serve(listener, app).await.unwrap();
}

// 1. config state
#[derive(Clone)]
struct MyConfig {
    db_url: String,
    jwt_sec: String,
    // PROD=true cargo run
    prod: bool,
    port: u16,
    admin_name: String,
    admin_email: String,
    admin_pass: String,
    static_dir: Option<String>,
}

#[derive(Clone)]
struct AppState {
    db: PgPool,
    config: MyConfig,
}

impl FromRef<AppState> for MyConfig {
    fn from_ref(input: &AppState) -> Self {
        input.config.clone()
    }
}

impl std::fmt::Display for MyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "this is config")
    }
}

impl MyConfig {
    fn new() -> Self {
        Self {
            db_url: std::env::var("DATABASE_URL").expect("unset var"),
            jwt_sec: std::env::var("JWT_SECRET").expect("unset var"),
            prod: std::env::var("PROD")
                .ok()
                .and_then(|x| x.parse().ok())
                .unwrap_or(false),
            port: std::env::var("PORT")
                .ok()
                .and_then(|x| x.parse().ok())
                .unwrap_or(3000),
            admin_name: std::env::var("ADMIN_NAME").unwrap_or_else(|_| "admin".into()),
            admin_email: std::env::var("ADMIN_EMAIL").unwrap_or_else(|_| "admin@google.com".into()),
            admin_pass: std::env::var("ADMIN_PASSWORD").unwrap_or_else(|_| "admin".into()),
            static_dir: std::env::var("STATIC_DIR").ok().filter(|x| !x.is_empty()),
        }
    }
}

async fn handle_config(State(x): State<MyConfig>) -> String {
    format!(
        "my config => {}, {}, {}, {}, {}, {}, {:?}",
        x.jwt_sec, x.prod, x.port, x.admin_name, x.admin_email, x.admin_pass, x.static_dir
    )
}

// 2. custom extractor
struct MyApiErr(String);

impl From<JsonRejection> for MyApiErr {
    fn from(rej: axum::extract::rejection::JsonRejection) -> Self {
        Self(rej.to_string())
    }
}

impl From<PathRejection> for MyApiErr {
    fn from(rej: PathRejection) -> Self {
        Self(rej.to_string())
    }
}

impl IntoResponse for MyApiErr {
    fn into_response(self) -> axum::response::Response {
        self.0.into_response()
    }
}

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(MyApiErr))]
struct MyAppJson<T>(T);

#[derive(FromRequestParts)]
#[from_request(via(Path), rejection(MyApiErr))]
struct MyAppPath<T>(T);

async fn handle_api_json(MyAppPath(p): MyAppPath<i32>, MyAppJson(x): MyAppJson<String>) -> String {
    format!("path = {p}, body = {x}")
}

// 3. tracing log
tokio::task_local! {
    static NUM: i32
}

fn handle_url(x: &str) -> String {
    NUM.scope(19, async move {
        println!("num = 19");
    });

    let res = Url::parse(x).unwrap();
    if !matches!(res.scheme(), "https") {
        String::from("not https")
    } else {
        res.to_string()
    }
}

fn handle_req_id(req: &Request) -> Span {
    let id = req
        .headers()
        .get("x-request-id")
        .and_then(|x| x.to_str().ok())
        .unwrap_or_default();
    tracing::info_span!("request", method = %req.method(), uri = %handle_url(&req.uri().to_string()), id)
}

// 4. sqlx crud
#[allow(unused)]
#[derive(Clone, serde::Serialize, sqlx::Type)]
#[sqlx(transparent)]
struct MyEmail(String);

#[allow(unused)]
async fn create_db(x: &str) -> sqlx::Result<PgPool> {
    let res = PgPoolOptions::new().max_connections(5).connect(x).await?;
    Ok(res)
}

#[derive(Debug, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
struct User {
    id: i64,
    name: String,
    email: String,
    role: String,
    created_at: DateTime<Utc>,
}

#[tracing::instrument(skip_all, fields(config = %x.config), ret)]
// ? [Debug], % [Display]
async fn list_users(State(x): State<AppState>) -> impl IntoResponse {
    // email: MyEmail [column: Type] for sqlx::query!() / query_as!()
    let res = sqlx::query_as::<_, User>(AssertSqlSafe(format!(
        "select {}, name, email, role, created_at from users",
        "id"
    )))
    .fetch_all(&x.db)
    .await
    .unwrap();
    Json(res)
}
