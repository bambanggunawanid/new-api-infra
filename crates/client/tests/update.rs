//! Updates: only what is signed with our key, newer, and whole.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::io::Write;

use blance_client::update::{Release, UpdateError, replace_program};
use blance_client::{Http, Program};
use common::{Stand, http, text};
use minisign::KeyPair;
use sha2::{Digest, Sha256};
use url::Url;

struct Shop {
    stand: Stand,
    keys: KeyPair,
    folder: Url,
    http: Http,
}

impl Shop {
    async fn new() -> Self {
        let stand = Stand::new().await;
        let folder = Url::parse(&format!("http://127.0.0.1:{}/dl", stand.port)).unwrap();
        Self { stand, keys: KeyPair::generate_unencrypted_keypair().unwrap(), folder, http: http().0 }
    }

    fn key(&self) -> String {
        self.keys.pk.to_base64()
    }

    fn sign(&self, list: &str) -> String {
        minisign::sign(None, &self.keys.sk, list.as_bytes(), Some("blance"), None).unwrap().into_string()
    }

    /// Puts a list and its signature on the shelf.
    fn show(&self, list: String, signature: String) {
        self.stand.on("GET /dl/stable.json", move |_| text(200, "application/json", list.clone()));
        self.stand.on("GET /dl/stable.json.minisig", move |_| text(200, "text/plain", signature.clone()));
    }

    fn list(&self, version: &str, archive: &[u8]) -> String {
        let sum = data_encoding::HEXLOWER.encode(&Sha256::digest(archive));
        let file = |system: &str, processor: &str, kind: &str| {
            serde_json::json!({"name": format!("blance-{version}-{system}-{processor}.{kind}"), "program": "cli",
                "system": system, "processor": processor, "kind": kind, "sha256": sum, "size": archive.len(), "signed": true})
        };
        serde_json::json!({
            "version": version, "at": "2026-12-23T07:00:00Z", "base": format!("http://127.0.0.1:{}/dl/{version}", self.stand.port),
            "files": [file("linux", "x86_64", "tar.gz"), file("macos", "universal", "tar.gz"), file("windows", "x86_64", "zip")],
        })
        .to_string()
    }

    async fn newest(&self) -> Result<Release, UpdateError> {
        Release::newest(&self.http, &self.folder, &self.key()).await
    }
}

fn tar_gz(name: &str, content: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, content) in [("README", b"read me".as_slice()), (name, content)] {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, content).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[tokio::test]
async fn a_signed_newer_release_is_loaded_checked_and_put_in_place() {
    let shop = Shop::new().await;
    let archive = tar_gz("blance", b"the new program");
    let list = shop.list("1.2.0", &archive);
    let signature = shop.sign(&list);
    shop.show(list, signature);
    let release = shop.newest().await.unwrap();
    let file = release.archive(Program::Cli, "linux", "x86_64").unwrap();
    assert_eq!(release.archive(Program::Cli, "macos", "aarch64").unwrap().name, "blance-1.2.0-macos-universal.tar.gz");
    assert!(matches!(release.archive(Program::Cli, "linux", "riscv64"), Err(UpdateError::NoFile(_))));
    assert!(release.archive(Program::Desktop, "linux", "x86_64").is_err());
    shop.stand
        .on("GET /dl/1.2.0/blance-1.2.0-linux-x86_64.tar.gz", move |_| text(200, "application/gzip", archive.clone()));
    let program = release.load(&shop.http, file, Program::Cli).await.unwrap();
    assert_eq!(program, b"the new program");

    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("blance");
    std::fs::write(&place, "old").unwrap();
    replace_program(&program, &place).unwrap();
    assert_eq!(std::fs::read(&place).unwrap(), program);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&place).unwrap().permissions().mode() & 0o111, 0o111);
    }
    assert!(replace_program(&program, &dir.path().join("no/such")).is_err());
}

#[tokio::test]
async fn a_wrong_signature_stops_everything() {
    let shop = Shop::new().await;
    let list = shop.list("1.2.0", b"x");
    let good = shop.sign(&list);
    let stranger = KeyPair::generate_unencrypted_keypair().unwrap();
    let foreign = minisign::sign(None, &stranger.sk, list.as_bytes(), None, None).unwrap().into_string();
    for (list, signature) in [
        (list.replace("1.2.0", "1.3.0"), good.clone()),
        (format!("{list} "), good.clone()),
        (list.clone(), foreign),
        (list.clone(), "nonsense".into()),
        (list.clone(), good.replace("trusted comment: blance", "trusted comment: other")),
    ] {
        shop.show(list, signature);
        assert!(matches!(shop.newest().await, Err(UpdateError::WrongSignature)));
    }
    shop.show(list, good);
    assert!(shop.newest().await.is_ok());
    assert!(matches!(Release::newest(&shop.http, &shop.folder, "nonsense").await, Err(UpdateError::WrongSignature)));
}

#[tokio::test]
async fn an_older_release_is_not_brought_back() {
    let shop = Shop::new().await;
    for version in ["0.9.0", "1.0.0", "1.0.0-beta.1", "soon"] {
        let list = shop.list(version, b"x");
        let signature = shop.sign(&list);
        shop.show(list, signature);
        let error = shop.newest().await.unwrap_err();
        assert!(matches!(error, UpdateError::NotNewer { .. } | UpdateError::WrongRelease(_)), "{version}: {error}");
    }
}

#[tokio::test]
async fn a_changed_or_odd_archive_is_not_installed() {
    let shop = Shop::new().await;
    for (archive, served, name) in [
        (tar_gz("blance", b"good"), b"other".to_vec(), "another file"),
        (tar_gz("blance", b"good"), [tar_gz("blance", b"good"), vec![0]].concat(), "a longer file"),
        (tar_gz("bin/blance", b"x"), tar_gz("bin/blance", b"x"), "another place"),
        (b"no archive".to_vec(), b"no archive".to_vec(), "no archive"),
    ] {
        let list = shop.list("1.2.0", &archive);
        let signature = shop.sign(&list);
        shop.show(list, signature);
        shop.stand.on("GET /dl/1.2.0/blance-1.2.0-linux-x86_64.tar.gz", move |_| {
            text(200, "application/gzip", served.clone())
        });
        let release = shop.newest().await.unwrap();
        let file = release.archive(Program::Cli, "linux", "x86_64").unwrap();
        assert!(release.load(&shop.http, file, Program::Cli).await.is_err(), "{name}");
    }
}

#[tokio::test]
async fn a_zip_for_windows_is_read_and_a_download_may_be_sent_on() {
    let shop = Shop::new().await;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("blance.exe", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"windows program").unwrap();
    let archive = zip.finish().unwrap().into_inner();
    let list = shop.list("1.2.0", &archive);
    let signature = shop.sign(&list);
    shop.show(list, signature);
    shop.stand.on("GET /dl/1.2.0/blance-1.2.0-windows-x86_64.zip", |_| {
        let mut response = text(302, "text/plain", "");
        response.headers_mut().insert("location", "/store/file?sig=1".parse().unwrap());
        response
    });
    shop.stand.on("GET /store/file", move |_| text(200, "application/zip", archive.clone()));
    let release = shop.newest().await.unwrap();
    let file = release.archive(Program::Cli, "windows", "x86_64").unwrap();
    assert_eq!(release.load(&shop.http, file, Program::Cli).await.unwrap(), b"windows program");
    let seen = &shop.stand.seen("GET /store/file")[0];
    assert_eq!((seen.query.as_str(), seen.header("authorization")), ("sig=1", ""));

    // In a circle, and to a place without https.
    for to in ["/dl/1.2.0/blance-1.2.0-windows-x86_64.zip", "http://evil.net/x"] {
        shop.stand.on("GET /dl/1.2.0/blance-1.2.0-windows-x86_64.zip", move |_| {
            let mut response = text(302, "text/plain", "");
            response.headers_mut().insert("location", to.parse().unwrap());
            response
        });
        assert!(release.load(&shop.http, file, Program::Cli).await.is_err(), "{to}");
    }
}
