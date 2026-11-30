// Topic: channel

use axum::{Json, Router, extract::State, routing::post};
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

    let app = Router::new().route("/", post(handle_tx)).with_state(tx);

    axum::serve(listener, app).await.unwrap();
}

// 1. tx
#[derive(serde::Deserialize)]
struct MyNum {
    num: i32,
}

async fn handle_tx(State(x): State<mpsc::Sender<i32>>, Json(y): Json<MyNum>) -> String {
    let _ = x.send(y.num).await;
    format!("req number: {}", y.num)
}
