// Topic: builder

use std::{future::Future, pin::Pin};

use axum::{Router, handler::Handler, http::StatusCode, routing::get};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

#[tokio::main]
async fn main() {
    App::new()
        .with_db(make_db)
        .with_route(make_route)
        .with_mw(|r| r.layer(TraceLayer::new_for_http()))
        .fallback(async || (StatusCode::NOT_MODIFIED, "fallback 404"))
        .run()
        .await;
}

// 1. lib.rs
type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

struct App {
    db: Option<Box<dyn FnOnce() -> BoxFuture<PgPool> + Send + Sync>>,
    route: Router<Option<PgPool>>,
}

impl App {
    fn new() -> Self {
        Self {
            db: None,
            route: Router::new(),
        }
    }
    fn with_db<F, Fut>(mut self, f: F) -> Self
    where
        F: FnOnce() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PgPool> + Send + 'static,
    {
        self.db = Some(Box::new(move || Box::pin(f())));
        self
    }
    fn with_route<F>(mut self, f: F) -> Self
    where
        F: FnOnce(Router<Option<PgPool>>) -> Router<Option<PgPool>>,
    {
        self.route = f(self.route);
        self
    }
    fn with_mw<F>(mut self, f: F) -> Self
    where
        F: FnOnce(Router<Option<PgPool>>) -> Router<Option<PgPool>>,
    {
        // middleware is a tower Layer
        self.route = f(self.route);
        self
    }
    fn fallback<H, T>(mut self, handler: H) -> Self
    where
        // Router<S>::fallback requires H: Handler<T, S>
        H: Handler<T, Option<PgPool>>,
        T: 'static,
    {
        // 1> mem::take, 2> wrapper struct, 3> axum::MethodRouter,
        // let res = std::mem::take(&mut self.route);
        self.route = self.route.fallback(handler);
        self
    }
    async fn run(self) {
        let pool = match self.db {
            Some(f) => Some(f().await),
            None => None,
        };
        // with_state(Option<>)
        let app = self.route.with_state(pool);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
            .await
            .unwrap();
        axum::serve(listener, app).await.unwrap();
    }
}

// 2. main.rs
async fn make_db() -> PgPool {
    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL not set");
    let db = PgPoolOptions::new()
        .max_connections(5)
        .connect(&db_url)
        .await
        .expect("fail to create db");
    sqlx::migrate!().run(&db).await.unwrap();
    db
}

fn make_route(x: Router<Option<PgPool>>) -> Router<Option<PgPool>> {
    x.route("/health", get(async || "hello world"))
        .layer(CorsLayer::permissive())
}
