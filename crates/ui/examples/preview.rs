//! Renders every page with every sample to files, and serves them:
//! `cargo run -p blance-ui --features check --example preview -- <folder> [--serve <port>]`.
//!
//! The folder gets one file per state, `index.html` with links to all of them, and the assets. With `--serve` the pages come
//! with the security headers of the real server and are rendered again on every request, so a change of a template or a
//! style shows after a reload; `?theme=dark` and `?theme=light` choose the theme.

use std::error::Error;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::ExitCode;

use blance_ui::check::{self, Sample};
use blance_ui::{Assets, Engine, TemplateSet, ThemeChoice, headers};

/// The templates of the crates above this one are read from their folders, so the preview needs none of their code.
static WEB: TemplateSet =
    TemplateSet { prefix: "web", folder: concat!(env!("CARGO_MANIFEST_DIR"), "/../web/templates"), files: &[] };
static OPS: TemplateSet =
    TemplateSet { prefix: "ops", folder: concat!(env!("CARGO_MANIFEST_DIR"), "/../ops/templates"), files: &[] };

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().filter(|a| !a.starts_with("--")).map_or("target/preview", String::as_str);
    let port =
        args.iter().position(|a| a == "--serve").and_then(|at| args.get(at + 1)).map(|p| p.parse()).transpose()?;
    let (engine, assets) = check::engine(&[&WEB, &OPS])?;
    let wrong = write_all(&engine, &assets, Path::new(folder))?;
    if let Some(port) = port {
        serve(&engine, &assets, port)?;
    }
    Ok(if wrong == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn samples() -> Vec<Sample> {
    [&blance_ui::TEMPLATES, &WEB, &OPS].into_iter().flat_map(check::samples).collect()
}

fn write_all(engine: &Engine, assets: &Assets, folder: &Path) -> std::io::Result<usize> {
    let write = |name: &str, bytes: &[u8]| {
        let path = folder.join(name.trim_start_matches('/'));
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        std::fs::write(&path, bytes)
    };
    for asset in assets.all() {
        write(&asset.address, &asset.body)?;
    }
    let mut wrong = 0;
    let samples = samples();
    for sample in &samples {
        match sample.render(engine) {
            Ok(html) if sample.template.ends_with(".txt") => write(&format!("{}.txt", sample.slug()), html.as_bytes())?,
            Ok(html) => write(&format!("{}.html", sample.slug()), html.as_bytes())?,
            Err(error) => {
                wrong += 1;
                eprintln!("{} ({}): {error}", sample.template, sample.state);
            }
        }
    }
    write("index.html", index(&samples).as_bytes())?;
    println!("{} pages in {}, {wrong} failed", samples.len(), folder.display());
    Ok(wrong)
}

/// One line per template with its states.
fn index(samples: &[Sample]) -> String {
    let mut out = "<!doctype html><html lang=en><meta charset=utf-8><title>Pages</title><h1>Pages</h1><dl>".to_owned();
    let mut last = "";
    for sample in samples {
        if sample.template != last {
            out.push_str(&format!("<dt>{}<dd>", sample.template));
            last = &sample.template;
        }
        out.push_str(&format!(
            "<a href=\"/{0}.html\">{1}</a> (<a href=\"/{0}.html?theme=dark\">dark</a>) ",
            sample.slug(),
            sample.state
        ));
    }
    out
}

fn serve(engine: &Engine, assets: &Assets, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!("http://127.0.0.1:{port}/");
    for stream in listener.incoming().flatten() {
        // A browser that goes away in the middle of an answer is no reason to stop.
        let _ = answer(engine, assets, stream);
    }
    Ok(())
}

fn answer(engine: &Engine, assets: &Assets, mut stream: TcpStream) -> std::io::Result<()> {
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let address = line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let mut send = |status: &str, headers: &[(&str, &str)], body: &[u8]| {
        write!(stream, "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n", body.len())?;
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n")?;
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(body)
    };
    if let Some((asset, _)) = assets.find(path) {
        return send("200 OK", &[("content-type", asset.content_type)], &asset.body);
    }
    if path == "/favicon.svg" {
        return send("200 OK", &[("content-type", "image/svg+xml")], blance_tiles::mark::favicon().as_bytes());
    }
    let mut samples = samples();
    if path == "/" {
        return send("200 OK", &[("content-type", "text/html; charset=utf-8")], index(&samples).as_bytes());
    }
    let name = path.trim_start_matches('/').trim_end_matches(".html");
    let Some(sample) = samples.iter_mut().find(|s| s.slug() == name) else {
        return send("404 Not Found", &[], b"no such page");
    };
    sample.page.theme = query.strip_prefix("theme=").and_then(ThemeChoice::parse).or(sample.page.theme);
    let mut with = headers::for_page(headers::Kind::Page, false, true);
    with.push(("content-type", "text/html; charset=utf-8"));
    match sample.render(engine) {
        Ok(html) => send("200 OK", &with, html.as_bytes()),
        Err(error) => send(
            "500 Internal Server Error",
            &[("content-type", "text/plain; charset=utf-8")],
            error.to_string().as_bytes(),
        ),
    }
}
