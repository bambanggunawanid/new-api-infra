//! A server that writes bytes as it is told, for streams that end at any byte.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Answers connection number `n` with `answers[n]` and closes it.
pub struct Raw {
    pub port: u16,
    pub asked: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Raw {
    pub async fn new(answers: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let task = tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                read_request(&mut stream).await;
                count.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(&answer).await;
                let _ = stream.shutdown().await;
            }
            // Whoever comes once too often is counted.
            while let Ok((_, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        Self { port, asked, task }
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) {
    let mut raw = Vec::new();
    let mut piece = [0u8; 4096];
    loop {
        let count = stream.read(&mut piece).await.unwrap();
        raw.extend_from_slice(&piece[..count]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            assert!(count > 0, "a request without an end");
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        let length = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
        if raw.len() >= end + 4 + length.unwrap_or(0) {
            return;
        }
    }
}
