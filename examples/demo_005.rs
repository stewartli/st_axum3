// Topic: auth + error

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    BoxError, Json, Router,
    error_handling::HandleErrorLayer,
    extract::{FromRef, FromRequest, FromRequestParts, Request, State, rejection::JsonRejection},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::extract::WithRejection;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};
use tower_http::{
    catch_panic::CatchPanicLayer,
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
    create_admin1(&db, &config).await;
    tracing::info!("db starts ok");

    // 4. state
    let app_state = AppState { db, config };

    // 5. web server
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(handle_config).post(handle_api_json))
        .route(
            "/user",
            get(list_users)
                .post(handle_login)
                .layer(tower::timeout::TimeoutLayer::new(
                    std::time::Duration::from_secs(2),
                ))
                // handler [Result] vs services [BoxError]
                .layer(HandleErrorLayer::new(handle_timeout_error)),
        )
        .fallback_service(ServeDir::new("./static").not_found_service(ServeFile::new("404.html")))
        .layer(CorsLayer::permissive())
        .layer(CatchPanicLayer::custom(handle_panic))
        .layer(middleware::from_fn(handle_server_error))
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

async fn create_admin1(db: &PgPool, config: &MyConfig) {
    let res: i64 = sqlx::query_scalar("select count(*) from users")
        .fetch_one(db)
        .await
        .unwrap();
    if res > 0 {
        tracing::info!("not first time");
    } else {
        let h = hash_passwd(&config.admin_pass);
        sqlx::query(
            "insert into users(name, email, password_hash, role) values ($1, $2, $3, 'admin')",
        )
        .bind(&config.admin_name)
        .bind(&config.admin_email)
        .bind(&h)
        .execute(db)
        .await
        .unwrap();
    }
}

// 2. login auth
const TOKEN_LIFETIME_HOURS: i64 = 24;

#[derive(serde::Serialize, serde::Deserialize)]
struct MyClaim {
    sub: i64,
    role: String,
    exp: usize,
}

#[derive(serde::Deserialize)]
struct LogIn {
    email: String,
    password: String,
}

#[derive(serde::Serialize)]
struct LogOut {
    token: String,
    user: User,
}

#[derive(sqlx::FromRow)]
struct UserWithHash {
    id: i64,
    role: String,
    password_hash: String,
}

fn hash_passwd(x: &str) -> String {
    Argon2::default()
        .hash_password(x.as_bytes())
        .map(|h| h.to_string())
        .expect("fail to get passwd")
}

fn verify_passwd(x: &str, hash_in_db: &str) -> bool {
    match PasswordHash::new(hash_in_db) {
        Ok(res) => Argon2::default()
            .verify_password(x.as_bytes(), &res)
            .is_ok(),
        Err(_) => false,
    }
}

fn create_tk(id: i64, role: &str, secret: &str) -> String {
    let exp = Utc::now() + Duration::hours(TOKEN_LIFETIME_HOURS);
    let claim = MyClaim {
        sub: id,
        role: role.into(),
        exp: exp.timestamp() as usize,
    };
    let key = EncodingKey::from_secret(secret.as_bytes()).expect("fail to encode jwt");
    encode(&Header::default(), &claim, &key).unwrap()
}

async fn handle_login(
    State(x): State<AppState>,
    Json(input): Json<LogIn>,
) -> Result<Json<LogOut>, StatusCode> {
    let email = input.email.to_lowercase();
    let idx = sqlx::query_as::<_, UserWithHash>(
        "select id, role, password_hash from users where email = $1",
    )
    .bind(&email)
    .fetch_optional(&x.db)
    .await
    .unwrap();

    let found = match idx {
        Some(res) if verify_passwd(&input.password, &res.password_hash) => res,
        _ => return Err(StatusCode::NOT_FOUND),
    };

    let token = create_tk(found.id, &found.role, &x.config.jwt_sec);
    // not in use
    let _ = hash_passwd("something");

    Ok(Json(LogOut {
        token,
        user: User {
            id: found.id,
            name: "me".to_string(),
            email,
            role: found.role,
            created_at: Utc::now(),
        },
    }))
}

// 3. sqlx crud
#[allow(unused)]
struct AuthUser {
    id: i64,
    role: String,
}

impl<S> FromRequestParts<S> for AuthUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = StatusCode;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let app = AppState::from_ref(state);
        let tk = parts
            .headers
            .get("Authorization")
            .and_then(|x| x.to_str().ok())
            .and_then(|x| x.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;

        let key = DecodingKey::from_secret(app.config.jwt_sec.as_bytes())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let data = decode::<MyClaim>(&tk, &key, &Validation::default())
            .map_err(|_| StatusCode::UNAUTHORIZED)?;

        Ok(AuthUser {
            id: data.claims.sub,
            role: data.claims.role,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize, sqlx::FromRow)]
struct User {
    id: i64,
    name: String,
    email: String,
    role: String,
    created_at: DateTime<Utc>,
}

async fn list_users(State(x): State<AppState>, auth: AuthUser) -> impl IntoResponse {
    // sqlx::query("select 1").execute(&x.db).await.unwrap();
    // let mut trx = x.db.begin().await.unwrap();
    // trx.commit().await.unwrap();
    if &auth.role != "admin" {
        return Json(vec![]);
    }
    let res = sqlx::query_as::<_, User>(AssertSqlSafe(format!(
        "select {}, name, email, role, created_at from users",
        "id"
    )))
    .fetch_all(&x.db)
    .await
    .unwrap();
    Json(res)
}

// 4. timeout extensions
#[derive(Clone, Debug)]
struct AdminErrorInfo {
    pub status: u16,
    pub message: String,
}

#[allow(unused)]
#[derive(serde::Serialize)]
struct Problem {
    #[serde(rename = "type")]
    problem_type: String,
    title: String,
    status: u16,
    detail: String,
}

#[allow(unused)]
#[derive(Debug, thiserror::Error)]
enum AppError {
    #[error("request timeout")]
    Timeout,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let problem = Problem {
            problem_type: format!("http problems/{}", self),
            title: "Error".to_string(),
            status: 501,
            detail: self.to_string(),
        };
        let marker = AdminErrorInfo {
            status: 501,
            message: self.to_string(),
        };
        let mut res = (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "application/problem+json")],
            serde_json::to_string(&problem).unwrap_or_else(|_| {
                r#"{"title":"serialization of the problem failed"}"#.to_string()
            }),
        )
            .into_response();
        // side-channel data attached to the response. Never sent to the client
        res.extensions_mut().insert(marker);
        res
    }
}

async fn handle_server_error(req: Request, next: Next) -> Result<Response, AppError> {
    let res = next.run(req).await;
    if let Some(info) = res.extensions().get::<AdminErrorInfo>() {
        tracing::error!(status = info.status, message = %info.message, "request failed");
    }
    Ok(res)
}

async fn handle_timeout_error(err: BoxError) -> (StatusCode, String) {
    // err.downcast_ref()
    if err.is::<tower::timeout::error::Elapsed>() {
        (
            StatusCode::REQUEST_TIMEOUT,
            "Request took too long".to_string(),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Unhandled internal error: {err}"),
        )
    }
}

fn handle_panic(x: Box<dyn std::any::Any + Send + 'static>) -> Response {
    let res = x
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| x.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string());
    println!("panic: {res}");
    AppError::Timeout.into_response()
}

// 5. custom extractor
struct MyApiJson<T>(T);

impl<S, T> FromRequest<S> for MyApiJson<T>
where
    // Json<T> must impl serde::Deserialize
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ();
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(x)) => Ok(Self(x)),
            Err(_) => Err(()),
        }
    }
}

#[allow(unused)]
struct MyApiJson1<T>(T);

impl<S, T> FromRequest<S> for MyApiJson1<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ();
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(x)) => Ok(Self(x)),
            Err(_) => Err(()),
        }
    }
}

async fn handle_api_json(MyApiJson(x): MyApiJson<String>) -> String {
    if x.starts_with("ho") {
        String::from("num is ge")
    } else {
        String::new()
    }
}

impl From<JsonRejection> for AppError {
    fn from(_rej: JsonRejection) -> Self {
        AppError::Timeout
    }
}

#[allow(unused)]
async fn handle_api_json1(
    WithRejection(Json(x), _): WithRejection<Json<String>, AppError>,
) -> String {
    if x.starts_with("ho") {
        "num is ge".to_string()
    } else {
        String::new()
    }
}
