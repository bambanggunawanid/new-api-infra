//! The service as customers see it, through Cloudflare and the tunnel.

use std::time::Duration;

use super::doors::is_error_json;
use super::{Look, Verdict};
use crate::deploy::smoke::Stream;
use crate::http::{Answer, Ask};
use crate::trouble::Result;

const TUNNEL: &str = "blancectl logs cloudflared; then Cloudflare, Zero Trust, Networks, Tunnels";
const NEED_KEY: &str = "Runbook, test key: make an internal account with a cap of Rp 10.000 a month, put its key into \
                        VERIFY_API_KEY and a cheap model into VERIFY_MODEL";

fn ask(look: &Look<'_>, ask: &Ask) -> Result<Answer> {
    look.ctl.http.send(ask)
}

pub fn models(look: &Look<'_>) -> Verdict {
    let Some(key) = &look.settings.host.verify_key else {
        return Verdict::open("There is no test key.", NEED_KEY);
    };
    let url = look.settings.host.api.at("/v1/models");
    match ask(look, &Ask::get(&url).header("authorization", &format!("Bearer {}", key.expose()))) {
        Ok(answer) => {
            let count = answer.json().get("data").and_then(|d| d.as_array().map(Vec::len)).unwrap_or(0);
            if answer.status == 200 && count > 0 {
                Verdict::pass(format!("{count} models"))
            } else {
                Verdict::fail(
                    format!("{url} answers {} with {count} models", answer.status),
                    "Operator console: is the test key working, and is a model switched on?",
                )
            }
        }
        Err(error) => Verdict::trouble(&error, TUNNEL),
    }
}

pub fn without_key(look: &Look<'_>) -> Verdict {
    let url = look.settings.host.api.at("/v1/models");
    match ask(look, &Ask::get(&url)) {
        Ok(answer) if answer.status == 401 && is_error_json(&answer.text()) => {
            Verdict::pass("401 as JSON: Cloudflare, tunnel, nginx and server are connected")
        }
        // Cloudflare Access answers with a redirect to its own sign-in page.
        Ok(answer) if answer.status == 302 || answer.header("location").contains("cloudflareaccess") => Verdict::fail(
            "Cloudflare asks for a sign-in in front of the API.",
            "Remove the Access application for this host",
        ),
        Ok(answer) => Verdict::fail(format!("{url} answers {} instead of 401", answer.status), TUNNEL),
        Err(error) => Verdict::trouble(&error, TUNNEL),
    }
}

/// Two short answers, one in each format. They must arrive piece by piece.
pub fn streaming(look: &Look<'_>) -> Verdict {
    let host = &look.settings.host;
    let (Some(key), Some(model)) = (&host.verify_key, &host.verify_model) else {
        return Verdict::open("There is no test key.", NEED_KEY);
    };
    let question = serde_json::json!({
        "model": model, "stream": true, "max_tokens": 200,
        "messages": [{ "role": "user", "content": "Count from 1 to 40. Write one number per line and nothing else." }]
    })
    .to_string();
    let mut problems = Vec::new();
    let mut good = Vec::new();
    for (name, path, last) in [("Messages", "/v1/messages", "message_stop"), ("Chat", "/v1/chat/completions", "[DONE]")]
    {
        let request = Ask::post(host.api.at(path), "application/json", question.clone())
            .header("authorization", &format!("Bearer {}", key.expose()))
            .header("anthropic-version", "2023-06-01")
            .within(Duration::from_secs(90));
        match ask(look, &request) {
            Ok(answer) => {
                let stream = measure(&answer, last);
                match stream.problem(host.min_spread_ms) {
                    Some(problem) => problems.push(format!("{name}: {problem}")),
                    None => good.push(format!("{name}: {} events in {} ms", stream.events, stream.spread_ms)),
                }
            }
            Err(error) => problems.push(format!("{name}: {}", error.what)),
        }
    }
    Verdict::of(
        &problems,
        good.join("; "),
        "The same question from inside: blancectl deploy --same tests it. If it works there, Cloudflare collects the answer",
    )
}

/// Events, their time, and whether the closing one came.
pub fn measure(answer: &Answer, last: &str) -> Stream {
    let text = answer.text();
    let mut times = Vec::new();
    let mut from = 0;
    for (at, line) in text.match_indices("data:").map(|(at, _)| (at, &text[at..])) {
        let data = line.lines().next().unwrap_or_default();
        if data.contains("\"ping\"") || at < from {
            continue;
        }
        from = at + data.len();
        // The moment when the end of this line had arrived.
        let arrived = answer.pieces.iter().find(|(_, length)| *length >= from).map_or(0, |(ms, _)| *ms);
        times.push(arrived);
    }
    let gaps = answer.pieces.windows(2).map(|pair| pair[1].0.saturating_sub(pair[0].0));
    Stream {
        status: answer.status,
        events: u64::try_from(times.len()).unwrap_or(u64::MAX),
        spread_ms: times.last().zip(times.first()).map_or(0, |(last, first)| last.saturating_sub(*first)),
        gap_ms: gaps.max().unwrap_or(0),
        ended: text.trim_end().lines().rev().take(3).any(|line| line.contains(last)),
        message: if answer.status == 200 { String::new() } else { text.chars().take(200).collect() },
    }
}

pub fn website(look: &Look<'_>) -> Verdict {
    let site = &look.settings.host.site;
    let mut problems = Vec::new();
    for (path, wanted) in
        [("/", 200), ("/login", 200), ("/healthz", 200), ("/service/providers", 404), ("/metrics", 404)]
    {
        match ask(look, &Ask::get(site.at(path))) {
            Ok(answer) if answer.status == wanted => {}
            Ok(answer) => problems.push(format!("{path} answers {} instead of {wanted}", answer.status)),
            Err(error) => problems.push(format!("{path}: {}", error.what)),
        }
    }
    Verdict::of(&problems, format!("{} answers, the operator console is not there", site.host()), TUNNEL)
}

/// PAR-325 check 10: Tripay accepts calls only from this address.
pub fn address(look: &Look<'_>) -> Verdict {
    let Some(wanted) = &look.settings.host.reserved_ip else {
        return Verdict::open(
            "RESERVED_PUBLIC_IP is empty.",
            "Reserve the address in the Oracle console and write it into .env; Tripay needs it",
        );
    };
    let found = ["https://checkip.amazonaws.com", "https://api.ipify.org", "https://ifconfig.me/ip"]
        .into_iter()
        .filter_map(|url| look.ctl.http.send(&Ask::get(url).within(Duration::from_secs(10))).ok())
        .map(|answer| answer.text().trim().to_owned())
        .find(|text| text.parse::<std::net::IpAddr>().is_ok());
    match found {
        Some(ip) if ip == *wanted => Verdict::pass(format!("calls leave from {ip}")),
        Some(ip) => Verdict::fail(
            format!("calls leave from {ip}, not from {wanted}"),
            "Oracle console: attach the reserved address to this machine",
        ),
        None => Verdict::warn("no service told us our address", "Run this again later"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(pieces: &[(u64, &str)]) -> Answer {
        let mut answer = Answer { status: 200, ..Answer::default() };
        for (at, text) in pieces {
            answer.body.extend_from_slice(text.as_bytes());
            answer.pieces.push((*at, answer.body.len()));
        }
        answer
    }

    #[test]
    fn events_are_timed_by_when_they_were_whole() {
        let stream = measure(
            &answer(&[
                (10, "event: a\ndata: {\"n\":"),
                (50, "1}\n\n"),
                (400, "data: {\"n\":2}\n\ndata: {\"type\":\"ping\"}\n\n"),
                (900, "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"),
            ]),
            "message_stop",
        );
        assert_eq!((stream.events, stream.spread_ms, stream.gap_ms, stream.ended), (3, 850, 500, true));
        assert_eq!(stream.problem(100), None);
    }

    #[test]
    fn a_collected_answer_and_a_cut_one_are_found() {
        let whole = "data: 1\n\ndata: 2\n\ndata: [DONE]\n\n";
        assert!(measure(&answer(&[(900, whole)]), "[DONE]").problem(100).unwrap().contains("collects"));
        let cut = measure(&answer(&[(1, "data: 1\n\n"), (500, "data: 2\n\n")]), "[DONE]");
        assert!(cut.problem(100).unwrap().contains("broke off"));
    }
}
