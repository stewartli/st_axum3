// Topic: db

#![allow(unused)]
use axum::{
    BoxError, Json, Router,
    error_handling::HandleErrorLayer,
    extract::{FromRef, FromRequest, FromRequestParts, Request, State, rejection::JsonRejection},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Duration, Utc};
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    // 1. logger
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // 2. env load
    dotenvy::dotenv().ok();
    let config = MyConfig::new();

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
        .route("/", get(handle_config))
        .fallback_service(ServeDir::new("./static").not_found_service(ServeFile::new("404.html")))
        .layer(CorsLayer::permissive())
        .with_state(app_state);

    axum::serve(listener, app).await.unwrap();
}

// 1. config state
#[derive(Clone)]
struct MyConfig {
    db_url: String,
    jwt_sec: String,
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

impl MyConfig {
    fn new() -> Self {
        Self {
            db_url: std::env::var("DATABASE_URL").expect("unset var"),
            jwt_sec: std::env::var("JWT_SECRET").expect("unset var"),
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
        "my config => {}, {}, {}, {}, {}, {:?}",
        x.jwt_sec, x.port, x.admin_name, x.admin_email, x.admin_pass, x.static_dir
    )
}

// 2. sqlx crud
#[derive(serde::Serialize, serde::Deserialize, sqlx::FromRow)]
struct User {
    id: i64,
    name: String,
    email: String,
    role: String,
    created_at: DateTime<Utc>,
}

async fn list_users(State(x): State<AppState>) -> impl IntoResponse {
    let res = sqlx::query_as::<_, User>(AssertSqlSafe(format!(
        "select {}, name, email, role, created_at from users",
        "id"
    )))
    .fetch_all(&x.db)
    .await
    .unwrap();
    Json(res)
}
