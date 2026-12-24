//! Finds signed release files in the image registry.
//!
//! The build pushes `release.json` and its signature as the tag `release-<sequence>` of the image itself, a small image
//! that holds only these two files. Docker cannot list tags, so this talks to the registry directly.

use std::collections::BTreeMap;
use std::io::Read as _;

use data_encoding::BASE64;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{FILE, Release, SIGNATURE, open};
use crate::http::{Answer, Ask, Http};
use crate::trouble::{Result, Trouble};

/// Pages of tags that are read at most, 100 tags each.
const PAGES: usize = 50;
/// How many release files are opened while searching for a digest.
const SEARCH: usize = 60;
const KINDS: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, \
                     application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

/// A release and the bytes that prove it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub release: Release,
    pub file: Vec<u8>,
    pub signature: String,
}

/// One repository of a registry: `ghcr.io/<owner>/blance`.
pub struct Registry<'a> {
    http: &'a dyn Http,
    host: String,
    name: String,
    /// `user:password` in base64, as `docker login` stores it.
    login: Option<String>,
    token: std::cell::RefCell<Option<String>>,
    public_key: String,
}

impl<'a> Registry<'a> {
    /// `docker_config` is the text of `/root/.docker/config.json`, when there is one.
    pub fn new(http: &'a dyn Http, image: &str, docker_config: Option<&str>, public_key: &str) -> Result<Self> {
        let (host, name) = image
            .split_once('/')
            .filter(|(host, name)| !name.is_empty() && (host.contains('.') || host.contains(':')))
            .ok_or_else(|| Trouble::new("CORE_IMAGE has no registry in front, such as ghcr.io/owner/blance."))?;
        let config: Value = docker_config.and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        let login = config.pointer("/auths").and_then(|a| a.get(host)).and_then(|a| a.get("auth"));
        Ok(Self {
            http,
            host: host.to_owned(),
            name: name.to_owned(),
            login: login.and_then(Value::as_str).filter(|l| !l.is_empty()).map(str::to_owned),
            token: std::cell::RefCell::default(),
            public_key: public_key.to_owned(),
        })
    }

    /// The signed file about this image.
    pub fn find(&self, digest: &str) -> Result<Signed> {
        let mut is_foreign = false;
        for sequence in self.sequences()?.into_iter().take(SEARCH) {
            // A broken or foreign file among them must not hide the right one.
            let Ok((file, signature)) = self.fetch(sequence) else { continue };
            match open(&file, &signature, &self.public_key) {
                Ok(release) if release.digest == digest => return Ok(Signed { release, file, signature }),
                Ok(_) => {}
                Err(_) => is_foreign |= String::from_utf8_lossy(&file).contains(digest),
            }
        }
        if is_foreign {
            return Err(Trouble::new(format!(
                "The release file about {digest} is not signed with the key in RELEASE_PUBLIC_KEY."
            ))
            .next(
                "Compare RELEASE_PUBLIC_KEY in /opt/blance/.env with the key of the image workflow. If they are equal, \
                 somebody else made this image",
            ));
        }
        Err(Trouble::new(format!("No signed release file for {digest} was found in {}/{}.", self.host, self.name))
            .next("Look at the job \"sign\" of the image workflow, and copy the digest from there"))
    }

    /// The newest release, for the agent. `None` when there is no release with a higher number than `after`.
    pub fn newest(&self, after: u64) -> Result<Option<Signed>> {
        match self.sequences()?.first() {
            Some(sequence) if *sequence > after => {
                let (file, signature) = self.fetch(*sequence)?;
                Ok(Some(Signed { release: open(&file, &signature, &self.public_key)?, file, signature }))
            }
            _ => Ok(None),
        }
    }

    /// The numbers of all release tags, highest first.
    fn sequences(&self) -> Result<Vec<u64>> {
        let mut found = Vec::new();
        let mut path = format!("/v2/{}/tags/list?n=100", self.name);
        for _ in 0..PAGES {
            let answer = self.get(&path, "application/json")?;
            let json = answer.json();
            let tags = json.get("tags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            found.extend(tags.filter_map(|tag| tag.strip_prefix("release-")?.parse::<u64>().ok()));
            match next_page(answer.header("link")) {
                Some(next) => path = next,
                None => break,
            }
        }
        found.sort_unstable_by(|a, b| b.cmp(a));
        found.dedup();
        Ok(found)
    }

    /// The file and its signature, not checked.
    fn fetch(&self, sequence: u64) -> Result<(Vec<u8>, String)> {
        let mut manifest = self.get(&format!("/v2/{}/manifests/release-{sequence}", self.name), KINDS)?.json();
        // The build tool wraps even one image in an index: take the first real entry.
        if let Some(list) = manifest.get("manifests").and_then(Value::as_array) {
            let digest = list
                .iter()
                .find(|m| m.pointer("/platform/os").and_then(Value::as_str) != Some("unknown"))
                .and_then(|m| m.get("digest")?.as_str())
                .ok_or_else(|| Trouble::new(format!("release-{sequence} is an empty list.")))?
                .to_owned();
            manifest = self.get(&format!("/v2/{}/manifests/{digest}", self.name), KINDS)?.json();
        }
        let mut files = BTreeMap::new();
        for layer in manifest.get("layers").and_then(Value::as_array).into_iter().flatten().take(4) {
            let digest = layer.get("digest").and_then(Value::as_str).unwrap_or_default();
            let blob = self.get(&format!("/v2/{}/blobs/{digest}", self.name), "*/*")?.body;
            if format!("sha256:{}", data_encoding::HEXLOWER.encode(&Sha256::digest(&blob))) != digest {
                return Err(Trouble::new(format!("release-{sequence} arrived damaged.")));
            }
            unpack(&blob, &mut files);
        }
        let (Some(file), Some(signature)) = (files.remove(FILE), files.remove(SIGNATURE)) else {
            return Err(Trouble::new(format!("release-{sequence} does not hold {FILE} and {SIGNATURE}.")));
        };
        Ok((file, String::from_utf8_lossy(&signature).into_owned()))
    }

    fn get(&self, path: &str, accept: &str) -> Result<Answer> {
        let mut answer = self.once(path, accept)?;
        if answer.status == 401 {
            self.sign_in(answer.header("www-authenticate"))?;
            answer = self.once(path, accept)?;
        }
        if answer.status == 200 {
            return Ok(answer);
        }
        let trouble = Trouble::new(format!("{} answered {} for {path}", self.host, answer.status));
        Err(match answer.status {
            401 | 403 | 404 => trouble.next(format!(
                "If the image is private, sign in once: sudo docker login {}, with a token that may only read packages",
                self.host
            )),
            _ => trouble.next("Try again in a few minutes"),
        })
    }

    fn once(&self, path: &str, accept: &str) -> Result<Answer> {
        let scheme =
            if self.host.starts_with("127.0.0.1") || self.host.starts_with("localhost") { "http" } else { "https" };
        let mut ask = Ask::get(format!("{scheme}://{}{path}", self.host)).header("accept", accept).following();
        if let Some(token) = &*self.token.borrow() {
            ask = ask.header("authorization", token);
        }
        self.http.send(&ask)
    }

    /// Follows `Bearer realm="…",service="…",scope="…"`.
    fn sign_in(&self, challenge: &str) -> Result<()> {
        let refused = || Trouble::new(format!("{} did not let us sign in.", self.host));
        if challenge.trim_start().to_ascii_lowercase().starts_with("basic") {
            let login = self.login.as_ref().ok_or_else(refused)?;
            *self.token.borrow_mut() = Some(format!("Basic {login}"));
            return Ok(());
        }
        let part = |name: &str| {
            let start = challenge.find(&format!("{name}=\""))? + name.len() + 2;
            challenge[start..].split('"').next()
        };
        let mut realm = part("realm").and_then(|r| url::Url::parse(r).ok()).ok_or_else(refused)?;
        // The login goes only to the registry's own https address.
        let own = realm.host_str().is_some_and(|h| self.host.split(':').next() == Some(h));
        let fine = realm.scheme() == "https" || own;
        if let Some(service) = part("service") {
            realm.query_pairs_mut().append_pair("service", service);
        }
        let scope = format!("repository:{}:pull", self.name);
        realm.query_pairs_mut().append_pair("scope", &scope);
        let mut ask = Ask::get(realm);
        if let (Some(login), true) = (&self.login, own && fine) {
            ask = ask.header("authorization", &format!("Basic {login}"));
        }
        let json = self.http.send(&ask)?.json();
        let token =
            json.get("token").or_else(|| json.get("access_token")).and_then(Value::as_str).ok_or_else(refused)?;
        *self.token.borrow_mut() = Some(format!("Bearer {token}"));
        Ok(())
    }
}

/// The user of a stored login, for `verify`. Never the password.
pub fn login_user(docker_config: &str, host: &str) -> Option<String> {
    let config: Value = serde_json::from_str(docker_config).ok()?;
    let auth = config.pointer("/auths")?.get(host)?.get("auth")?.as_str()?;
    let text = String::from_utf8(BASE64.decode(auth.as_bytes()).ok()?).ok()?;
    text.split_once(':').map(|(user, _)| user.to_owned())
}

fn next_page(link: &str) -> Option<String> {
    let (address, rest) = link.strip_prefix('<')?.split_once('>')?;
    // Only a path on the same host is followed.
    (rest.contains("next") && address.starts_with('/')).then(|| address.to_owned())
}

fn unpack(blob: &[u8], files: &mut BTreeMap<String, Vec<u8>>) {
    let plain: Box<dyn std::io::Read> = match blob {
        [0x1f, 0x8b, ..] => Box::new(flate2::read::GzDecoder::new(blob)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => match zstd::Decoder::new(blob) {
            Ok(decoder) => Box::new(decoder),
            Err(_) => return,
        },
        _ => Box::new(blob),
    };
    let mut archive = tar::Archive::new(plain.take(4 * 1024 * 1024));
    let Ok(entries) = archive.entries() else { return };
    for entry in entries.flatten().take(16) {
        let name = entry.path().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        let mut bytes = Vec::new();
        if let Ok(name) = name
            && (name == FILE || name == SIGNATURE)
            && entry.take(64 * 1024).read_to_end(&mut bytes).is_ok()
        {
            files.insert(name, bytes);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::Write as _;

    use super::*;
    use crate::http::tests::FakeHttp;
    use crate::release::tests::{Signer, digest, release};

    fn sha(bytes: &[u8]) -> String {
        format!("sha256:{}", data_encoding::HEXLOWER.encode(&Sha256::digest(bytes)))
    }

    fn layer(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, *bytes).unwrap();
        }
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(&tar.into_inner().unwrap()).unwrap();
        gzip.finish().unwrap()
    }

    /// Puts signed releases into a registry that wants a token.
    pub fn serve(http: &FakeHttp, signer: &Signer, releases: &[Release]) {
        let tags: Vec<String> = releases.iter().map(|r| format!("\"release-{}\"", r.sequence)).collect();
        let list = format!("{{\"tags\":[\"latest\",\"release-x\",{}]}}", tags.join(","));
        http.on("/tags/list", 200, &list);
        for release in releases {
            let (file, signature) = signer.release(release);
            let blob = layer(&[(FILE, &file), (SIGNATURE, signature.as_bytes())]);
            let manifest = format!("{{\"layers\":[{{\"digest\":\"{}\"}}]}}", sha(&blob));
            let index = format!(
                "{{\"manifests\":[{{\"digest\":\"sha256:att\",\"platform\":{{\"os\":\"unknown\"}}}},{{\"digest\":\"{}\"}}]}}",
                sha(manifest.as_bytes())
            );
            http.on(&format!("/manifests/release-{}", release.sequence), 200, &index);
            http.on(&format!("/manifests/{}", sha(manifest.as_bytes())), 200, &manifest);
            let path = format!("/blobs/{}", sha(&blob));
            http.rule(move |ask| {
                let answer = Answer { status: 200, body: blob.clone(), ..Answer::default() };
                ask.url.ends_with(&path).then_some(Ok(answer))
            });
        }
        http.rule(|ask| {
            let token = ask.headers.iter().any(|(n, v)| n == "authorization" && v == "Bearer t0k");
            let headers = BTreeMap::from([(
                "www-authenticate".to_owned(),
                "Bearer realm=\"https://ghcr.io/token\",service=\"ghcr.io\",scope=\"x\"".to_owned(),
            )]);
            (ask.url.contains("/v2/") && !token).then(|| Ok(Answer { status: 401, headers, ..Answer::default() }))
        });
        http.on("https://ghcr.io/token", 200, "{\"token\":\"t0k\"}");
    }

    const IMAGE: &str = "ghcr.io/someone/blance";

    #[test]
    fn a_release_is_found_by_its_digest() {
        let (http, signer) = (FakeHttp::default(), Signer::new());
        serve(&http, &signer, &[release(3), release(12), release(9)]);
        let registry = Registry::new(&http, IMAGE, None, &signer.public()).unwrap();
        assert_eq!(registry.find(&digest(9)).unwrap().release, release(9));
        assert!(registry.find(&digest(4)).unwrap_err().what.contains("No signed release file"));
        assert_eq!(registry.newest(9).unwrap().unwrap().release.sequence, 12);
        assert_eq!(registry.newest(12).unwrap(), None);
    }

    #[test]
    fn the_stored_login_goes_only_to_the_registry_itself() {
        let (http, signer) = (FakeHttp::default(), Signer::new());
        serve(&http, &signer, &[release(3)]);
        let config = r#"{"auths":{"ghcr.io":{"auth":"bWU6aHVudGVyMg=="}}}"#;
        Registry::new(&http, IMAGE, Some(config), &signer.public()).unwrap().newest(0).unwrap();
        let basic = |ask: &Ask| ask.headers.iter().any(|(_, v)| v.starts_with("Basic"));
        assert_eq!(http.asked.borrow().iter().filter(|a| basic(a)).count(), 1);

        let http = FakeHttp::default();
        http.rule(|_| {
            let challenge = "Bearer realm=\"https://elsewhere.example/token\"".to_owned();
            let headers = BTreeMap::from([("www-authenticate".to_owned(), challenge)]);
            Some(Ok(Answer { status: 401, headers, ..Answer::default() }))
        });
        assert!(Registry::new(&http, IMAGE, Some(config), &signer.public()).unwrap().newest(0).is_err());
        assert!(!http.asked.borrow().iter().any(basic));
        assert_eq!(login_user(config, "ghcr.io").unwrap(), "me");
    }

    #[test]
    fn a_file_signed_by_somebody_else_is_not_a_release() {
        let (http, signer) = (FakeHttp::default(), Signer::new());
        serve(&http, &Signer::new(), &[release(3)]);
        let registry = Registry::new(&http, IMAGE, None, &signer.public()).unwrap();
        assert!(registry.newest(0).unwrap_err().what.contains("not signed"));
        assert!(registry.find(&digest(3)).is_err());
    }

    #[test]
    fn pages_are_followed_on_the_same_host_only() {
        assert_eq!(next_page("</v2/x/tags/list?last=a&n=100>; rel=\"next\"").unwrap(), "/v2/x/tags/list?last=a&n=100");
        assert_eq!(next_page("<https://elsewhere/v2/x>; rel=\"next\""), None);
        assert_eq!(next_page(""), None);
    }
}
