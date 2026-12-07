// Topic: sqlite

use std::{path::PathBuf, sync::Arc};

use axum::{
    Router,
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
    routing::get,
};
use sqlx::{
    SqlitePool,
    pool::PoolConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use tokio::{task::JoinSet, time::MissedTickBehavior};

#[tokio::main]
async fn main() {
    // 1. config state
    let config = MyConfig::load("test.toml").expect("fail config");
    let _config_str = MyConfig::set("# hello = world", "hello", None);

    let app_state = AppState::open(config).await;
    app_state.run().await;

    // 2. web server
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", get(async || "hello world").post(handle_err))
        .route("/api/{name}/{date}", get(handle_job).post(handle_job1))
        .with_state(app_state);

    axum::serve(listener, app).await.unwrap();
}

// 1. toml config
#[derive(Clone, serde::Deserialize)]
struct MyConfig {
    db: PathBuf,
    tel: PathBuf,
}

impl MyConfig {
    fn load(x: &str) -> std::io::Result<Self> {
        let txt = std::fs::read_to_string(x)?;
        let mut config: Self = toml::from_str(&txt).expect("fail toml");
        // create sqlite db from config.toml
        let p = std::path::Path::new(x)
            .parent()
            .unwrap_or(std::path::Path::new("."));
        config.db = p.join(&config.db);
        config.tel = p.join(&config.tel);
        Ok(config)
    }
    fn set(x: &str, key: &str, val: Option<&str>) -> String {
        let mut res = String::new();
        // read in config.toml as text
        for line in x.lines() {
            let line1 = line.trim_start_matches("# ");
            let is_key = line1.split_once('=').is_some_and(|(k, _)| k.trim() == key);
            match (is_key, val) {
                (true, Some(v)) => res += &format!("{key} = {v}"),
                (true, None) => res += &format!("# {line1}"),
                (false, _) => res += line,
            }
            res.push('\n');
        }
        res
    }
}

#[derive(Clone)]
struct AppState {
    config: MyConfig,
    db: SqlitePool,
}

impl AppState {
    async fn open(config: MyConfig) -> Arc<Self> {
        let res = SqliteConnectOptions::new()
            .filename(&config.db)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let db = SqlitePoolOptions::new()
            .max_connections(3)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect_with(res)
            .await
            .unwrap();
        Arc::new(Self { config, db })
    }
    async fn check(&self) -> Option<PoolConnection<sqlx::Sqlite>> {
        match self.db.acquire().await {
            Ok(x) => Some(x),
            Err(sqlx::Error::PoolTimedOut) => None,
            Err(_) => None,
        }
    }
    async fn run(&self) {
        let mut conn = self.check().await.unwrap();
        let row: sqlx::Result<(i64, i64)> = sqlx::query_as("select 1").fetch_one(&mut *conn).await;
        println!(
            "db = {}, row = {:?}",
            self.config.db.display(),
            row.unwrap()
        )
    }
}

// 2. path extractor
// method 1: From
struct MyJob {
    name: String,
    date: String,
}

impl From<(String, String)> for MyJob {
    fn from(value: (String, String)) -> Self {
        Self {
            name: value.0,
            date: value.1,
        }
    }
}

impl MyJob {
    fn desc(&self) -> String {
        format!(
            "impl From<(String, String)> for MyJob {}, {}",
            self.name, self.date
        )
    }
}

async fn handle_job(
    State(x): State<Arc<AppState>>,
    Path((name, date)): Path<(String, String)>,
) -> impl IntoResponse {
    println!("db pool size = {}, idle = {}", x.db.size(), x.db.num_idle());
    let job: MyJob = (name, date).into();
    job.desc()
}

// method 2: Deserialize
#[derive(serde::Deserialize)]
struct MyJob1 {
    name: String,
    date: String,
}

impl MyJob1 {
    fn desc(&self) -> String {
        format!(
            "impl From<(String, String)> for MyJob {}, {}",
            self.name, self.date
        )
    }
}

async fn handle_job1(State(x): State<Arc<AppState>>, Path(job): Path<MyJob1>) -> impl IntoResponse {
    println!("db pool size = {}, idle = {}", x.db.size(), x.db.num_idle());
    job.desc()
}

// 3. sqlx error
type AppResult<T> = std::result::Result<T, AppErr>;

#[derive(Debug, thiserror::Error)]
enum AppErr {
    #[error("{0}")]
    DbError(String),
    #[error("{0}")]
    Custom(String),
}

impl From<sqlx::Error> for AppErr {
    fn from(value: sqlx::Error) -> Self {
        match value {
            sqlx::Error::Database(x) if x.is_unique_violation() => {
                Self::DbError(String::from("user exists"))
            }
            x => Self::Custom(x.to_string()),
        }
    }
}

impl IntoResponse for AppErr {
    fn into_response(self) -> axum::response::Response {
        todo!()
    }
}

async fn handle_err(x: HeaderMap) -> AppResult<()> {
    let res = x
        .get("x-client")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown");
    println!("x-client = {}", res);
    Ok(())
}

// 4. tokio async
#[allow(unused)]
fn handle_tick(x: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(10));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            // JoinSet
            let mut res = JoinSet::new();
            for i in 1..3 {
                res.spawn(async move {
                    println!("check one [{i}] now");
                });
            }
            while let Some(_out) = res.join_next().await {
                println!("ok done");
            }
        }
    });
}
