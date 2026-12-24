//! Both public doors as cloudflared sees them, asked from inside the nginx container, and the operator door from here.

use std::collections::BTreeMap;
use std::time::Duration;

use super::{Look, Verdict};
use crate::ctl::Ctl;
use crate::docker::{Container, Once};
use crate::guard;
use crate::http::Ask;
use crate::layout::NGINX_UID;
use crate::settings::Host;
use crate::trouble::{Result, Trouble};

const API: u16 = 80;
const WEB: u16 = 8080;

/// Pages of the operator console. On the public website they must not exist.
const OPERATOR_PAGES: [&str; 8] = [
    "/money",
    "/money/codes",
    "/customers",
    "/service/providers",
    "/service/switches",
    "/log/audit",
    "/operators",
    "/setup-2fa",
];

/// Status, headers in lower case, body.
#[derive(Debug, Default, PartialEq, Eq)]
struct Reply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: String,
}

/// Whether an answer of the server comes through nginx. While maintenance is on nobody shall get one.
pub fn reaches_server(ctl: &Ctl, host: &Host) -> Result<()> {
    if ctl.files.exists(&ctl.layout.maintenance("edge")) {
        return Ok(());
    }
    let edge = ctl.docker.container("edge-proxy")?;
    let said = match through(ctl, edge.as_ref(), host, WEB, "/healthz", &[]) {
        Ok(reply) if reply.status == 200 => return Ok(()),
        Ok(reply) => format!("answers {}", reply.status),
        Err(error) if error.next.is_some() => return Err(error),
        Err(_) => "gives no answer".to_owned(),
    };
    let what = format!("nginx does not reach the server and {said}, so nobody is served.");
    Err(match guard::firewall(ctl) {
        Err(rules) => Trouble::new(format!("{what} {}", rules.what)).next(rules.next.unwrap_or_default()),
        Ok(()) => Trouble::new(what).next("blancectl logs edge-proxy, then sudo systemctl restart docker"),
    })
}

fn ask(look: &Look<'_>, port: u16, path: &str, more: &[&str]) -> Result<Reply> {
    through(look.ctl, look.container("edge-proxy"), &look.settings.host, port, path, more)
}

/// Asks one of the doors with `curl` in the container of nginx. It counts as cloudflared there.
fn through(ctl: &Ctl, edge: Option<&Container>, host: &Host, port: u16, path: &str, more: &[&str]) -> Result<Reply> {
    let edge =
        edge.filter(|c| c.running()).ok_or_else(|| Trouble::new("edge-proxy does not run.").next("blancectl up"))?;
    let name = if port == API { host.api.authority() } else { host.site.authority() };
    let (host, url) = (format!("Host: {name}"), format!("http://127.0.0.1:{port}{path}"));
    let mut args = vec!["curl", "--silent", "--show-error", "--include", "--max-time", "15", "--header", &host];
    args.extend_from_slice(more);
    args.push(&url);
    let output = ctl.docker.exec(&edge.name, &args, &BTreeMap::new(), Duration::from_secs(20))?;
    if !output.ok() {
        return Err(Trouble::new(format!("{path}: {}", output.tail())));
    }
    read(&String::from_utf8_lossy(&output.out)).ok_or_else(|| Trouble::new(format!("{path}: no HTTP answer")))
}

fn read(text: &str) -> Option<Reply> {
    let (head, body) = text.split_once("\r\n\r\n").or_else(|| text.split_once("\n\n"))?;
    let status: u16 = head.split_whitespace().nth(1)?.parse().ok()?;
    if status == 100 {
        return read(body);
    }
    let headers = head
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    Some(Reply { status, headers, body: body.to_owned() })
}

/// Compares the status of a path and adds a problem when it differs.
fn expect(look: &Look<'_>, port: u16, path: &str, wanted: u16, problems: &mut Vec<String>) -> Reply {
    match ask(look, port, path, &[]) {
        Ok(reply) => {
            if reply.status != wanted {
                problems.push(format!("{path} answers {} instead of {wanted}", reply.status));
            }
            reply
        }
        Err(error) => {
            problems.push(error.what);
            Reply::default()
        }
    }
}

pub fn api(look: &Look<'_>) -> Verdict {
    let mut problems = Vec::new();
    expect(look, API, "/", 404, &mut problems);
    let refused = expect(look, API, "/v1/models", 401, &mut problems);
    if refused.status == 401 && !is_error_json(&refused.body) {
        problems.push("the refusal of /v1/models is not a JSON error".to_owned());
    }
    for path in ["/.env", "/login", "/api/pay/webhook/tripay", "/metrics"] {
        expect(look, API, path, 404, &mut problems);
    }
    Verdict::of(&problems, "only the model API answers, and only with a key", "blancectl logs edge-proxy")
}

pub fn web(look: &Look<'_>) -> Verdict {
    let mut problems = Vec::new();
    let home = expect(look, WEB, "/", 200, &mut problems);
    if home.status == 200 && !home.headers.contains_key("content-security-policy") {
        problems.push("the home page has no Content-Security-Policy".to_owned());
    }
    for path in ["/login", "/signup"] {
        expect(look, WEB, path, 200, &mut problems);
    }
    // The docs have an address with a slash at the end, and send people there who forget it.
    match ask(look, WEB, "/docs", &[]).map(|reply| reply.headers.get("location").cloned().unwrap_or_default()) {
        Ok(place) if place.starts_with("/docs/") => drop(expect(look, WEB, &place, 200, &mut problems)),
        _ => drop(expect(look, WEB, "/docs", 200, &mut problems)),
    }
    for path in OPERATOR_PAGES.iter().chain(&["/metrics", "/readyz", "/.env"]) {
        expect(look, WEB, path, 404, &mut problems);
    }
    let hint = expect(look, WEB, "/v1/models", 404, &mut problems);
    if hint.status == 404 && !hint.body.contains(look.settings.host.api.host()) {
        problems.push("/v1/ does not say where the API is".to_owned());
    }
    Verdict::of(
        &problems,
        "home, sign-in and docs answer; no page of the operator console exists here",
        "blancectl logs edge-proxy",
    )
}

/// PAR-343: an unsigned callback is refused, and never with a server error, which would make the sender try again.
pub fn forged(look: &Look<'_>) -> Verdict {
    let json = ["--header", "Content-Type: application/json", "--data-raw"];
    let form = ["--data-raw"];
    let calls: [(&str, Vec<&str>); 3] = [
        ("tripay", {
            let mut call = vec!["--header", "X-Callback-Event: payment_status", "--header", "X-Callback-Signature: 00"];
            call.extend(json);
            call.push(r#"{"reference":"VERIFY-FORGED","merchant_ref":"VERIFY","status":"PAID","total_amount":50000}"#);
            call
        }),
        ("duitku", {
            let mut call = form.to_vec();
            call.push(
                "merchantCode=VERIFY&amount=50000&merchantOrderId=VERIFY&resultCode=00&reference=VERIFY&signature=00",
            );
            call
        }),
        ("oxapay", {
            let mut call = vec!["--header", "HMAC: 00"];
            call.extend(json);
            call.push(r#"{"track_id":"VERIFY-FORGED","status":"Paid","order_id":"VERIFY","amount":50000}"#);
            call
        }),
    ];
    let mut problems = Vec::new();
    let mut seen = Vec::new();
    for (provider, call) in &calls {
        match ask(look, WEB, &format!("/api/pay/webhook/{provider}"), call) {
            Ok(reply) if (400..500).contains(&reply.status) => seen.push(format!("{provider} {}", reply.status)),
            // Tripay hears 200 whatever happened; what counts stands in the body.
            Ok(reply) if reply.status == 200 && reply.body.to_lowercase().contains("invalid signature") => {
                seen.push(format!("{provider} \"invalid signature\""));
            }
            Ok(reply) if reply.status >= 500 => problems.push(format!("{provider} answers {}", reply.status)),
            Ok(reply) => problems.push(format!("{provider} ACCEPTED a forged callback ({})", reply.status)),
            Err(error) => problems.push(error.what),
        }
    }
    Verdict::of(
        &problems,
        format!("refused: {}", seen.join(", ")),
        "If one was accepted: set PAY_PROVIDER=none, blancectl deploy --same, and look at the newest payments",
    )
}

/// PAR-310, PAR-311: the console answers this machine, and nobody else.
pub fn operator(look: &Look<'_>) -> Verdict {
    let mut problems = Vec::new();
    let url = format!("http://127.0.0.1:{}/login", look.ctl.layout.ops_port);
    let name = look.settings.host.ops.authority();
    // As `tailscale serve` asks for a device of the tailnet. The server refuses whoever comes without such an address.
    let ask = Ask::get(url).header("host", &name).header("x-forwarded-for", "100.64.0.1");
    match look.ctl.http.send(&ask) {
        Ok(answer) => {
            if answer.status != 200 {
                problems.push(format!("the sign-in page answers {}", answer.status));
            } else {
                if !answer.header("content-security-policy").contains("default-src") {
                    problems.push("the console has no Content-Security-Policy".to_owned());
                }
                if !answer.header("cache-control").contains("no-store") {
                    problems.push("a browser may store pages of the console".to_owned());
                }
            }
        }
        Err(error) => problems.push(error.what),
    }
    // Another container in the same network plays an intruder.
    let stranger = look.ctl.docker.once(&Once {
        image: format!("nginx:{}", look.settings.host.pins.nginx),
        user: format!("{NGINX_UID}:{NGINX_UID}"),
        network: Some(look.ctl.layout.network("opsdoor")),
        entrypoint: Some("curl".to_owned()),
        args: ["--silent", "--output", "/dev/null", "--max-time", "5", "--write-out", "%{http_code}"]
            .into_iter()
            .map(str::to_owned)
            .chain([format!("http://{}.4.60:8082/login", look.ctl.layout.net)])
            .collect(),
        limit: Duration::from_secs(30),
        ..Once::default()
    });
    match stranger {
        Ok(output) if output.text() == "403" => {}
        Ok(output) => problems.push(format!("another container gets {} instead of 403", output.text())),
        Err(error) => problems.push(error.what),
    }
    Verdict::of(&problems, "answers this machine, refuses containers", "blancectl logs ops-proxy")
}

/// Both client families read `error.message`.
pub fn is_error_json(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .is_ok_and(|json| json.pointer("/error/message").and_then(|m| m.as_str()).is_some_and(|m| !m.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_of_curl_is_read() {
        let reply =
            read("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 404 Not Found\r\nX-Kind: a: b\r\n\r\nline\n\nline").unwrap();
        assert_eq!(
            (reply.status, reply.headers["x-kind"].as_str(), reply.body.as_str()),
            (404, "a: b", "line\n\nline")
        );
        assert_eq!(read("nonsense"), None);
    }

    #[test]
    fn an_error_has_a_message() {
        assert!(is_error_json(r#"{"type":"error","error":{"message":"No key."}}"#));
        assert!(!is_error_json(r#"{"error":{"message":""}}"#));
        assert!(!is_error_json("<html>"));
    }
}
