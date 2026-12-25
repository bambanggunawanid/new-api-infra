//! Files for programs.

use blance_shapes::SiteInfo;
use blance_testkit::TestDb;

use crate::common::{Plan, downloads, downloads_signed_by, set};

#[tokio::test]
async fn par_181_robots_and_the_map_of_the_site() {
    let service = Plan::default().open().await;
    let robots = service.get("/robots.txt").await.text();
    assert!(
        robots.contains("Disallow: /app\n")
            && robots.contains("Allow: /apps\n")
            && robots.contains("Disallow: /pay/\n")
    );
    assert!(robots.ends_with("Sitemap: http://localhost:4000/sitemap.xml\n"));
    let map = service.get("/sitemap.xml").await;
    assert!(map.header("content-type").starts_with("application/xml"));
    let text = map.text();
    assert_eq!(text.matches("<url>").count(), 24);
    for part in text.split("<loc>http://localhost:4000").skip(1) {
        let path = part.split("</loc>").next().unwrap();
        assert_eq!(service.get(path).await.status, 200, "{path}");
    }
    let llms = service.get("/llms.txt").await.text();
    assert!(
        llms.starts_with("# BlanceAI") && llms.contains("http://api.localhost:4000/v1") && llms.contains("## Legal")
    );
}

#[tokio::test]
async fn nothing_on_the_host_of_the_api_is_for_a_search_engine() {
    use tower::ServiceExt as _;
    let request = axum::http::Request::get("/robots.txt").body(axum::body::Body::empty()).unwrap();
    let answer = blance_site::api_routes().oneshot(request).await.unwrap();
    let body = axum::body::to_bytes(answer.into_body(), 1_000).await.unwrap();
    assert_eq!(&body[..], b"User-agent: *\nDisallow: /\n");
}

#[tokio::test]
async fn clients_find_everything_from_the_address_of_the_site() {
    let service = Plan::default().open().await;
    let info: SiteInfo = serde_json::from_str(&service.get("/.well-known/blance.json").await.text()).unwrap();
    assert_eq!((info.api_base.as_str(), info.site.as_str()), ("http://api.localhost:4000", "http://localhost:4000"));
    assert_eq!((info.oauth.authorize.as_str(), info.downloads, info.clients.cli), ("/authorize", None, None));
    let (_server, folder, key) = downloads("1.4.0").await;
    let service = Plan { downloads: Some((folder.clone(), key)), ..Plan::default() }.open().await;
    service.site.read_downloads().await.unwrap();
    let info: SiteInfo = serde_json::from_str(&service.get("/.well-known/blance.json").await.text()).unwrap();
    assert_eq!(info.downloads.as_deref(), Some(folder.as_str()));
    assert_eq!(info.clients.cli.unwrap().latest, "1.4.0");
}

#[tokio::test]
async fn security_txt_ends_within_a_year() {
    let service = Plan::default().open().await;
    let text = service.get("/.well-known/security.txt").await.text();
    assert!(text.contains("Contact: mailto:support@blance.example\n") && text.contains("Expires: 2027-06-"), "{text}");
    set(&service.db, "brand.support_email", serde_json::json!("")).await;
    assert_eq!(service.get("/.well-known/security.txt").await.status, 404);
}

#[tokio::test]
async fn pictures_have_their_kind_and_size() {
    let service = Plan::default().open().await;
    assert!(service.get("/favicon.svg").await.text().starts_with("<svg"));
    for (path, width) in [("/apple-touch-icon.png", 180), ("/og.png", 1_200)] {
        let answer = service.get(path).await;
        assert_eq!((answer.status, answer.header("content-type")), (200, "image/png"), "{path}");
        assert_eq!(u32::from_be_bytes(answer.body[16..20].try_into().unwrap()), width, "{path}");
    }
}

#[tokio::test]
async fn security_12_the_install_scripts_carry_the_signed_checksums() {
    let empty = Plan::default().open().await;
    for path in ["/install.sh", "/install.ps1"] {
        let answer = empty.get(path).await;
        assert!(answer.status == 200 && answer.text().contains("There is no download yet"), "{path}");
    }
    assert!(empty.get("/apps").await.text().contains("The apps are not released yet."));
    let (_server, folder, key) = downloads("1.4.0").await;
    let service = Plan { downloads: Some((folder, key)), ..Plan::default() }.open().await;
    service.site.read_downloads().await.unwrap();
    let script = service.get("/install.sh").await;
    assert_eq!(script.header("content-type"), "text/plain; charset=utf-8");
    let text = script.text();
    assert!(text.contains("version='1.4.0'") && text.contains("base='https://dl.blance.example/v1.4.0'"));
    assert!(text.contains("  blance-1.4.0-linux-x86_64.tar.gz") && !text.contains('@'.to_string().repeat(2).as_str()));
    assert!(!text.contains("blance-desktop"));
    let apps = service.get("/apps").await.text();
    assert!(apps.contains("https://dl.blance.example/v1.4.0/blance-desktop-1.4.0-macos-universal.dmg"));
    assert!(apps.contains("not signed” means"));
}

/// Whoever holds the folder has every list that we ever signed. The newest one that was offered is known after a restart too.
#[tokio::test]
async fn security_12_an_older_release_is_not_offered_again_even_after_a_restart() {
    let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let offers = async |version: &str, db: TestDb| {
        let (server, folder, key) = downloads_signed_by(version, &pair).await;
        let service = Plan { downloads: Some((folder, key)), models: false, ..Plan::default() }.open_on(db).await;
        let read = service.site.read_downloads().await.map_err(|error| error.to_string());
        drop(server);
        (read, service.get("/install.sh").await.text(), service.db)
    };
    let (read, script, db) = offers("1.10.0", TestDb::new()).await;
    assert!(read.is_ok() && script.contains("version='1.10.0'"), "{read:?}");
    let (read, script, db) = offers("1.9.7", db).await;
    assert_eq!(read, Err("version 1.9.7 is older than 1.10.0".to_owned()));
    assert!(script.contains("There is no download yet"), "{script}");
    let (read, _, db) = offers("1.10.0", db).await;
    assert!(read.is_ok(), "the same one is offered again: {read:?}");
    let (read, script, _db) = offers("1.10.1", db).await;
    assert!(read.is_ok() && script.contains("version='1.10.1'"), "{read:?}");
}

/// The script runs in a real shell: it finds its file, and it stops when that is not there.
#[tokio::test]
async fn the_shell_understands_the_script() {
    let (_server, folder, key) = downloads("1.4.0").await;
    let service = Plan { downloads: Some((folder, key)), ..Plan::default() }.open().await;
    service.site.read_downloads().await.unwrap();
    let script = service.db.folder().join("install.sh");
    std::fs::write(&script, service.get("/install.sh").await.text()).unwrap();
    let run = |word: &str| {
        let home = service.db.folder().to_owned();
        std::process::Command::new("sh").arg(&script).arg(word).env("HOME", home).output().unwrap()
    };
    assert!(String::from_utf8(run("--uninstall").stdout).unwrap().contains("There is no blance in"));
    assert!(String::from_utf8(run("--nonsense").stderr).unwrap().contains("Not installed: unknown word"));
}

#[tokio::test]
async fn a_list_that_is_not_ours_changes_nothing() {
    let (_server, folder, _) = downloads("1.4.0").await;
    let (_other, _, key) = downloads("9.9.9").await;
    let service = Plan { downloads: Some((folder, key)), ..Plan::default() }.open().await;
    assert!(service.site.read_downloads().await.is_err());
    assert!(service.get("/install.sh").await.text().contains("There is no download yet"));
}

#[tokio::test]
async fn par_229_the_way_back_from_a_payment_decides_nothing() {
    let service = Plan::default().open().await;
    for (asked, to) in [
        ("/pay/return/?o=TU-20261223-7KQ2MZ", "/app/money/TU-20261223-7KQ2MZ"),
        ("/pay/return?o=//evil.example", "/app/money"),
        ("/pay/return/", "/app/money"),
    ] {
        let answer = service.get(asked).await;
        assert_eq!((answer.status, answer.header("location")), (303, to), "{asked}");
    }
}

/// PAR-320
#[tokio::test]
async fn files_of_the_pages_are_kept_only_under_their_own_address() {
    let service = Plan::default().open().await;
    let html = service.get("/").await.text();
    let address = html.split('"').find(|part| part.starts_with("/assets/landing.")).unwrap();
    assert!(service.get(address).await.header("cache-control").contains("immutable"));
    let old = service.get("/assets/landing.0000000000.css").await;
    assert_eq!((old.status, old.header("cache-control")), (200, "no-store"));
    assert_eq!(service.get("/assets/none.css").await.status, 404);
}
