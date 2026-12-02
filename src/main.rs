// Topic: db + auth

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json, Router,
    extract::{FromRef, FromRequestParts, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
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
    create_admin1(&db, &config).await;
    tracing::info!("db starts ok");

    // 4. state
    let app_state = AppState { db, config };

    // 5. web server
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(handle_config))
        .route("/user", get(list_users).post(handle_login))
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

// 2. login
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
