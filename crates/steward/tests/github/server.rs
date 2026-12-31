//! A local server that answers in GitHub's place.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use steward::github::GitHub;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

pub struct Received {
    /// The path and query.
    pub url: String,
    pub accept: String,
    pub body: Value,
}

pub enum Reply {
    Json(Value),
    /// The items of one page, and the URL of the next.
    Page(Value, String),
    Status(u16, Value),
    /// Closes the connection without an answer.
    Hangup,
    /// Closes the connection halfway through the body.
    CutOff,
}

/// What the server was asked for, in order.
pub type Log = Arc<Mutex<Vec<String>>>;

/// Starts a server that answers with `reply`, given each request and how many came
/// before it.
pub async fn serve(reply: impl Fn(&Received, usize) -> Reply + Send + 'static) -> (GitHub, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let log = Log::default();
    let asked = Arc::clone(&log);
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.expect("a connection");
            let mut stream = BufReader::new(stream);
            let received = receive(&mut stream).await;
            let before = {
                let mut asked = asked.lock().expect("no test panics with the lock");
                asked.push(received.url.clone());
                asked.len() - 1
            };
            answer(stream.into_inner(), reply(&received, before)).await;
        }
    });
    (GitHub::at(&address, "t").expect("a client"), log)
}

async fn receive(stream: &mut BufReader<TcpStream>) -> Received {
    let mut url = String::new();
    let mut accept = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await.expect("a header");
        let line = line.trim_end().to_ascii_lowercase();
        if url.is_empty() {
            url = line.split(' ').nth(1).expect("a path").to_owned();
        } else if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().expect("a length");
        } else if let Some(value) = line.strip_prefix("accept:") {
            value.trim().clone_into(&mut accept);
        } else if line.is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.expect("a body");
    Received {
        url,
        accept,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    }
}

async fn answer(mut stream: TcpStream, reply: Reply) {
    let (status, link, body, sent) = match reply {
        Reply::Json(body) => (200, String::new(), body, 1),
        Reply::Page(body, next) => {
            let host = stream.local_addr().expect("an address");
            let link = format!("link: <http://{host}{next}>; rel=\"next\"\r\n");
            (200, link, body, 1)
        }
        Reply::Status(status, body) => (status, String::new(), body, 1),
        Reply::Hangup => return,
        Reply::CutOff => (200, String::new(), json!(["cut", "off"]), 2),
    };
    let body = body.to_string();
    // One connection for each request, so that a hangup never meets a reused one, which
    // the HTTP client would repeat by itself.
    let head = format!(
        "HTTP/1.1 {status} -\r\nconnection: close\r\n{link}content-length: {}\r\n\r\n",
        body.len()
    );
    let sent = &body[..body.len() / sent];
    stream
        .write_all(format!("{head}{sent}").as_bytes())
        .await
        .expect("the client reads the answer");
}

pub fn asked(log: &Log) -> Vec<String> {
    log.lock().expect("no test panics with the lock").clone()
}
