//! A bucket as Litestream needs it, on this computer: it outlives every test machine.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};
use blance_common::{Clock as _, Ms, SystemClock};

struct File {
    bytes: Bytes,
    /// Litestream writes the time of each piece into its headers.
    meta: HeaderMap,
    /// Litestream deletes what is older than its seven days.
    at: Ms,
}

type Files = Arc<Mutex<BTreeMap<String, File>>>;

/// Listens on all addresses, because each machine reaches this computer at another one. Returns the port.
pub fn open() -> u16 {
    let files = Files::default();
    let answer = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        std::future::ready(answer(&files, &method, &uri, &headers, body))
    };
    let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, Router::new().fallback(answer)).await.unwrap();
        });
    });
    port
}

fn answer(files: &Files, method: &Method, uri: &Uri, headers: &HeaderMap, body: Bytes) -> Response {
    let mut files = files.lock().unwrap();
    let path = uri.path().trim_matches('/').to_owned();
    match (method.as_str(), path.contains('/')) {
        ("PUT", true) => {
            let meta = headers
                .iter()
                .filter(|(name, _)| name.as_str().starts_with("x-amz-meta-"))
                .map(|(n, v)| (n.clone(), v.clone()));
            files.insert(path, File { bytes: body, meta: meta.collect(), at: SystemClock.now() });
            [(header::ETAG, "\"x\"")].into_response()
        }
        ("GET" | "HEAD", true) => match files.get(&path) {
            Some(file) => (file.meta.clone(), [(header::ETAG, "\"x\"")], file.bytes.clone()).into_response(),
            None => (StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response(),
        },
        ("GET", false) => {
            let query = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes());
            let begin =
                query.into_owned().find(|(name, _)| name == "prefix").map_or_else(String::new, |(_, value)| value);
            let list: String = files
                .iter()
                .filter_map(|(path, file)| {
                    Some((path.strip_prefix(&format!("{}/", uri.path().trim_matches('/')))?, file))
                })
                .filter(|(name, _)| name.starts_with(&begin))
                .map(|(name, file)| {
                    let (size, at) = (file.bytes.len(), file.at);
                    format!(
                        "<Contents><Key>{name}</Key><LastModified>{at}</LastModified><Size>{size}</Size></Contents>"
                    )
                })
                .collect();
            format!("<ListBucketResult><IsTruncated>false</IsTruncated>{list}</ListBucketResult>").into_response()
        }
        // Several files at once.
        ("POST", false) => {
            let text = String::from_utf8_lossy(&body);
            for name in text.split("<Key>").skip(1).filter_map(|part| part.split("</Key>").next()) {
                files.remove(&format!("{path}/{name}"));
            }
            "<DeleteResult></DeleteResult>".into_response()
        }
        other => panic!("the bucket was asked for {other:?} {uri}"),
    }
}
