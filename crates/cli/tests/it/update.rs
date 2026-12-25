//! `blance update`: signed, newer, and only for copies that our script installed.

use std::io::Write;

use minisign::KeyPair;

use crate::common::text;
use crate::house::{House, Person};

/// Offers a release that holds `program`, signed with a new key. Gives the public key.
fn offer(house: &House, version: &str, program: &[u8]) -> String {
    let keys = KeyPair::generate_unencrypted_keypair().unwrap();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(program.len() as u64);
    header.set_mode(0o755);
    tar.append_data(&mut header, "blance", program).unwrap();
    let archive = tar.into_inner().unwrap().finish().unwrap();
    let sum = data_encoding::HEXLOWER.encode(&<sha2::Sha256 as sha2::Digest>::digest(&archive));
    let name = format!("blance-{version}.tar.gz");
    let processor = if std::env::consts::OS == "macos" { "universal" } else { std::env::consts::ARCH };
    let list = serde_json::json!({
        "version": version, "base": format!("http://127.0.0.1:{}/dl/{version}", house.stand.port),
        "files": [{"name": name, "program": "cli", "system": std::env::consts::OS, "processor": processor,
            "kind": "tar.gz", "sha256": sum, "size": archive.len()}],
    });
    let list = list.to_string();
    let signature = minisign::sign(None, &keys.sk, list.as_bytes(), Some("blance"), None).unwrap().into_string();
    house.stand.on("GET /dl/stable.json", move |_| text(200, "application/json", list.clone()));
    house.stand.on("GET /dl/stable.json.minisig", move |_| text(200, "text/plain", signature.clone()));
    house.stand.on(&format!("GET /dl/{version}/{name}"), move |_| text(200, "application/gzip", archive.clone()));
    keys.pk.to_base64()
}

fn installed(house: &House, by_script: bool) -> Person {
    let person = Person::new(house);
    std::fs::create_dir_all(person.program.parent().unwrap()).unwrap();
    std::fs::File::create(&person.program).unwrap().write_all(b"old").unwrap();
    if by_script {
        std::fs::write(person.home("bin/.blance-from-script"), "1.0.0").unwrap();
    }
    person
}

#[tokio::test]
async fn a_copy_of_our_script_replaces_itself() {
    let house = House::new().await;
    let mut person = installed(&house, true);
    person.release_key = Some(offer(&house, "1.2.0", b"the new program"));
    let check = person.run("update --check").await;
    assert_eq!(check.err, "Version 1.2.0 is out, you have 1.0.0. Update with: blance update\n");
    assert_eq!(std::fs::read(&person.program).unwrap(), b"old");
    assert_eq!(person.run("update --check --json").await.json()["newest"], "1.2.0");
    assert_eq!(person.run("update").await.err, "Updated from 1.0.0 to 1.2.0.\n");
    assert_eq!(std::fs::read(&person.program).unwrap(), b"the new program");
}

#[tokio::test]
async fn a_copy_of_somebody_else_is_left_alone() {
    let house = House::new().await;
    let mut person = installed(&house, false);
    person.release_key = Some(offer(&house, "1.2.0", b"new"));
    let ran = person.run("update").await;
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("was not installed by our script.\nUpdate with: "), "{ran:?}");
    assert_eq!(std::fs::read(&person.program).unwrap(), b"old");
}

#[tokio::test]
async fn an_old_or_foreign_release_changes_nothing() {
    let house = House::new().await;
    let mut person = installed(&house, true);
    assert_eq!(person.run("update").await.code, 1, "a copy that was built without a key");
    person.release_key = Some(offer(&house, "1.0.0", b"new"));
    assert_eq!(person.run("update").await.err, "You have the newest version, 1.0.0.\n");
    offer(&house, "1.2.0", b"evil");
    let ran = person.run("update").await;
    assert_eq!(ran.err, "Error: The signature of the release is not right. Nothing was installed.\n");
    assert_eq!(std::fs::read(&person.program).unwrap(), b"old");
}
