//! The real nginx with the settings of the machine in front of the finished server (E16). It needs Docker.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use blance_e2e::{PATIENCE, Plan, Slot, Stack, messages, streamed};
use blance_testkit::{Answer, End, Gate, eventually, free_port, plain_client};

use crate::{MESSAGES, RP};

const IMAGE: &str = "nginx:1.30.9-alpine";
/// Our own name for the model API: nginx passes the host on without a port, as on the real machine.
const HOST: &str = "api.example.com";

/// A container that goes when the test ends.
struct Nginx {
    name: String,
    url: String,
}

impl Drop for Nginx {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "--force", &self.name]).output();
    }
}

/// Copies a folder and changes the texts in it.
fn copy(from: &Path, to: &Path, change: &impl Fn(String) -> String) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap_or_else(|error| panic!("{}: {error}", from.display())) {
        let path = entry.unwrap().path();
        let place = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy(&path, &place, change);
        } else {
            std::fs::write(place, change(std::fs::read_to_string(&path).unwrap())).unwrap();
        }
    }
}

/// Starts nginx with the files of `deploy/compose/edge`. Only the ports are others: tests run beside each other.
async fn nginx(stack: &Stack) -> Nginx {
    let ports = [free_port(), free_port(), free_port()];
    let [api, web, health] = ports.each_ref().map(blance_testkit::Port::number);
    let core = stack.listeners(Slot::Blue)[0].trim_start_matches("http://").to_owned();
    let folder = stack.folder().join("edge");
    let change = |text: String| {
        text.replace("listen 80 default_server;", &format!("listen 127.0.0.1:{api} default_server;"))
            .replace("listen 8080 default_server;", &format!("listen 127.0.0.1:{web} default_server;"))
            .replace("listen 127.0.0.1:8090;", &format!("listen 127.0.0.1:{health};"))
            .replace("default web; 80 api;", &format!("default web; {api} api;"))
    };
    copy(&PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/compose/edge")), &folder, &change);
    std::fs::create_dir_all(folder.join("live")).unwrap();
    let upstream = format!("upstream core {{ server {core} max_fails=0; keepalive 64; }}\n");
    std::fs::write(folder.join("live/upstream.conf"), upstream).unwrap();
    drop(ports);

    let nginx = Nginx { name: format!("blance-e2e-{api}"), url: format!("http://127.0.0.1:{api}") };
    let mount = format!("{}:/etc/nginx/blance:ro", folder.display());
    let mut command = Command::new("docker");
    command.args(["run", "--detach", "--network=host", "--read-only", "--tmpfs=/tmp:mode=1777", "--name", &nginx.name]);
    command.args(["--volume", &mount, "--entrypoint", "nginx", IMAGE]);
    command.args(["-c", "/etc/nginx/blance/nginx.conf", "-g", "daemon off;"]);
    let started = command.output().expect("these tests need Docker");
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
    let client = plain_client();
    eventually(PATIENCE, || async {
        client.get(format!("http://127.0.0.1:{health}/healthz")).send().await.is_ok_and(|answer| answer.status() == 200)
    })
    .await;
    nginx
}

#[tokio::test]
async fn e16_an_answer_of_130_seconds_a_stream_and_32_mb_pass_the_real_nginx() {
    let settings = vec![
        ("SITE_URL", "https://example.com".to_owned()),
        ("API_URL", format!("https://{HOST}")),
        ("OPS_URL", "https://box.tail.ts.net:8443".to_owned()),
    ];
    let stack = Plan { settings, ..Plan::default() }.start().await;
    let nginx = nginx(&stack).await;
    let key = stack.db.key(&stack.customer("rina").await.buyer).await;
    let client = plain_client();
    let post = |body: String| {
        let request = client.post(format!("{}{MESSAGES}", nginx.url)).header("host", HOST).header("cf-ipcountry", "ID");
        request.header("authorization", key.bearer()).header("content-type", "application/json").body(body)
    };
    let model = &stack.outside.model;

    // A stream comes piece by piece: the first words are there while the provider still writes.
    let gate = Gate::new();
    model.next(Answer::text("satu dua tiga").gate_after(4, &gate));
    let mut answer = post(streamed(messages("halo")).to_string()).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    assert!(blance_e2e::read_until(&mut answer, "satu").await.contains("message_start"));
    gate.open();
    assert!(answer.text().await.unwrap().contains("message_stop"));
    // Whoever leaves nginx leaves the provider, too.
    model.next(Answer::text("satu dua tiga").hang_after(4));
    let mut answer = post(streamed(messages("halo")).to_string()).send().await.unwrap();
    blance_e2e::read_until(&mut answer, "satu").await;
    drop(answer);
    assert_eq!(model.last().ended_within(Duration::from_secs(5)).await, End::ClientLeft);

    // A picture of nearly 32 MB passes, one that is larger is refused by nginx in the words of the API.
    let picture = |megabytes: usize| {
        let source =
            serde_json::json!({"type": "base64", "media_type": "image/png", "data": "A".repeat(megabytes << 20)});
        let turn = serde_json::json!([{"role": "user", "content": [{"type": "image", "source": source}]}]);
        blance_e2e::with(messages("x"), "messages", turn).to_string()
    };
    assert_eq!(post(picture(31)).send().await.unwrap().status(), 200);
    let refused = post(picture(33)).send().await.unwrap();
    assert_eq!(refused.status(), 413);
    assert!(refused.text().await.unwrap().contains("request_too_large"));

    // 130 seconds without a word of the provider, on the real clock: nobody in between gives up.
    model.next(Answer::text("satu dua").status_after(Duration::from_secs(130)));
    let begin = Instant::now();
    let answer = post(messages("halo").to_string()).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    assert!(begin.elapsed() < Duration::from_secs(100), "the first byte comes before the tunnel gives up");
    let id = blance_e2e::id_of(&answer);
    let text = answer.text().await.unwrap();
    assert!(begin.elapsed() > Duration::from_secs(129), "{:?}", begin.elapsed());
    let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["content"][0]["text"], "satu dua");
    assert_eq!(stack.row(id).await.cost, RP(27));
    stack.is_clean().await;
}
