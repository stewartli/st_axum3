// Topic: channel

use askama::Template;
use axum::{
    Json, Router,
    extract::State,
    response::{Html, IntoResponse},
    routing::{get, post},
};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() {
    let (tx, mut rx) = mpsc::channel::<i32>(10);

    tokio::spawn(async move {
        let mut total = 0;
        while let Some(x) = rx.recv().await {
            total += x;
            println!("current number: {total}");
        }
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();

    let app = Router::new()
        .route("/", post(handle_tx))
        .route("/sales", get(handle_temp))
        .with_state(tx);

    axum::serve(listener, app).await.unwrap();
}

// 1. tx state
#[derive(serde::Deserialize)]
struct MyNum {
    num: i32,
}

async fn handle_tx(State(x): State<mpsc::Sender<i32>>, Json(y): Json<MyNum>) -> String {
    let _ = x.send(y.num).await;
    format!("req number: {}", y.num)
}

// 2. html template
#[derive(askama::Template)]
#[template(path = "sales.html")]
struct Sales {
    name: String,
    age: i32,
}

async fn handle_temp() -> impl IntoResponse {
    Html(
        Sales {
            name: "lucy".to_string(),
            age: 23,
        }
        .render()
        .unwrap(),
    )
}

// 3. test
#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::{self, Body},
        http::{Request, StatusCode},
        routing::get,
    };
    use tower::ServiceExt;

    fn create_app() -> Router {
        Router::new().route("/health", get(async || "hello health"))
    }

    #[tokio::test]
    async fn test_health_check() {
        let req = Request::builder()
            .uri("/health")
            .body(Body::empty())
            .unwrap();

        let res = create_app().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let bytes = body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&bytes[..], b"hello health");
    }
}
