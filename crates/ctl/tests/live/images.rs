//! What the test machines are made of: the image of a release with the real kit and the real `blancectl`, and the other end
//! of the tunnel. Built once and kept, as long as nothing in them changes.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest as _, Sha256};

use crate::machine::sh;

/// The nginx of `.env.example`.
pub const NGINX: &str = "nginx:1.30.9-alpine";
/// Another one, for a deploy that changes it.
pub const OTHER_NGINX: &str = "nginx:1.31-alpine";
pub const REGISTRY: &str = "registry:3";
/// The one of `.env.example`.
pub const LITESTREAM: &str = "litestream/litestream:0.5.21";
pub const UBUNTU: &str = "ubuntu:24.04";

/// Who plays the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Server {
    /// `program/`: it can also be broken on purpose.
    Stand,
    /// The real one, as customers get it.
    Real,
    /// Server and bot built with the feature `testing`: only these accept a model maker, a mail service and Telegram that a
    /// test plays. They start through `program/wrap.rs`, which can also spoil a release.
    Open,
}

/// The folder with the finished `blance-server`, `blance-bot` and `blancectl`, and test builds of the first two in
/// `testing/`. `cargo xtask live` fills it.
pub fn finished() -> Option<PathBuf> {
    std::env::var_os("BLANCE_LIVE_PROGRAMS").map(PathBuf::from).filter(|folder| folder.join("blance-server").exists())
}

pub struct Images {
    pub release: String,
    pub tunnel: String,
    /// Holds `ca.pem`, the authority that test machines believe.
    pub certificates: PathBuf,
    /// The test build of the server in the image, for releases that change it.
    pub testing: Option<PathBuf>,
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A program from `BLANCE_LIVE_PROGRAMS`, else the one that cargo built beside this test.
fn built(finished_name: &str, own: &str) -> PathBuf {
    if let Some(file) = finished().map(|folder| folder.join(finished_name)).filter(|file| file.exists()) {
        return file;
    }
    let mut place = std::env::current_exe().unwrap();
    place.pop();
    place.pop();
    place.join(own)
}

pub fn program() -> PathBuf {
    built("live_program", "examples/live_program")
}

pub fn blancectl() -> PathBuf {
    built("blancectl", "blancectl")
}

/// Why no machine can be started here, if so.
pub fn missing() -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    if !release.contains("VERSION_ID=\"24.04\"") {
        return Some("the test machines borrow /usr of this one, so it must be Ubuntu 24.04".to_owned());
    }
    for program in [
        "/usr/bin/dockerd",
        "/usr/lib/systemd/systemd",
        "/usr/sbin/iptables",
        "/usr/bin/rclone",
        "/usr/bin/pkill",
        "/usr/sbin/mkfs.ext4",
    ] {
        if !Path::new(program).exists() {
            return Some(format!("{program} is not installed"));
        }
    }
    let docker = Command::new("docker").args(["info", "--format", "{{json .DriverStatus}}"]).output();
    match docker {
        // Local images have a digest only in this image store.
        Ok(output) if String::from_utf8_lossy(&output.stdout).contains("containerd") => None,
        Ok(output) if output.status.success() => Some("Docker has no containerd image store".to_owned()),
        _ => Some("Docker does not answer".to_owned()),
    }
}

pub fn here(image: &str) -> bool {
    Command::new("docker").args(["image", "inspect", image]).output().unwrap().status.success()
}

/// Builds what is not here yet. Tests run in several programs, so one waits for the other.
pub fn build(kind: Server) -> Images {
    let place = std::env::temp_dir().join("blance-live-build");
    std::fs::create_dir_all(&place).unwrap();
    let lock = File::create(place.join("lock")).unwrap();
    lock.lock().unwrap();
    for image in [NGINX, OTHER_NGINX, REGISTRY, UBUNTU] {
        if !here(image) {
            sh("docker", &["pull", "-q", image]);
        }
    }
    let mut hash = Sha256::new();
    let real = finished().unwrap_or_default();
    let (server, bot) = match kind {
        Server::Stand => (program(), program()),
        Server::Real | Server::Open => (real.join("blance-server"), real.join("blance-bot")),
    };
    let open =
        (kind == Server::Open).then(|| ["blance-server", "blance-bot"].map(|name| real.join("testing").join(name)));
    let files = [program(), blancectl(), server.clone(), bot.clone()];
    for file in files.into_iter().chain(open.iter().flatten().cloned()) {
        hash.update(std::fs::read(file).unwrap());
    }
    for file in sh("find", &[root().join("deploy").to_str().unwrap(), "-type", "f"])
        .lines()
        .collect::<std::collections::BTreeSet<_>>()
    {
        hash.update(std::fs::read(file).unwrap());
    }
    let tag = data_encoding::HEXLOWER.encode(&hash.finalize()[..6]);
    let (release, tunnel) = (format!("blance-live/release:{tag}"), format!("blance-live/tunnel:{tag}"));
    let certificates = place.join(&tag);
    if !(here(&release) && here(&tunnel) && certificates.join("ca.pem").exists()) {
        std::fs::create_dir_all(&certificates).unwrap();
        make(&place, [&server, &bot], &release, &tunnel, &certificates);
    }
    let release = match &open {
        None => release,
        Some(programs) => with_testing(&place, programs, &release),
    };
    Images { release, tunnel, certificates, testing: open.map(|[server, _]| server) }
}

/// `build.sh` refuses a test build, and it must. So the test builds are laid over the finished image.
fn with_testing(place: &Path, [server, bot]: &[PathBuf; 2], release: &str) -> String {
    let name = format!("{release}-open");
    if !here(&name) {
        let folder = place.join("open");
        std::fs::create_dir_all(&folder).unwrap();
        for (from, to) in [(server, "server.real"), (bot, "bot.real"), (&program(), "wrap")] {
            std::fs::copy(from, folder.join(to)).unwrap();
        }
        let text = format!(
            "FROM {release}\nCOPY --chmod=0555 server.real /blance-server.real\nCOPY --chmod=0555 bot.real /blance-bot.real\n\
             COPY --chmod=0555 wrap /blance-server\nCOPY --chmod=0555 wrap /blance-bot\nENV TEST_LOOPBACK_PROVIDERS=1\n"
        );
        std::fs::write(folder.join("Dockerfile"), text).unwrap();
        sh("docker", &["build", "-q", "--provenance=false", "-t", &name, folder.to_str().unwrap()]);
    }
    name
}

fn make(place: &Path, [server, bot]: [&Path; 2], release: &str, tunnel: &str, certificates: &Path) {
    let programs = place.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    for (from, to) in [
        (server.to_path_buf(), "blance-server"),
        (bot.to_path_buf(), "blance-bot"),
        (program(), "cloudflared"),
        (blancectl(), "blancectl"),
    ] {
        std::fs::copy(from, programs.join(to)).unwrap();
    }
    // The script that also makes the real image.
    let script = root().join("deploy/image/build.sh");
    sh("bash", &[script.to_str().unwrap(), release, programs.to_str().unwrap(), "-q"]);
    let authority_key = rcgen::KeyPair::generate().unwrap();
    let mut authority = rcgen::CertificateParams::new(Vec::new()).unwrap();
    authority.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    authority.distinguished_name.push(rcgen::DnType::CommonName, "blance test machines");
    let certificate = authority.self_signed(&authority_key).unwrap();
    let issuer = rcgen::Issuer::new(authority, authority_key);
    let key = rcgen::KeyPair::generate().unwrap();
    let names = ["shop.test", "api.shop.test"].map(str::to_owned).to_vec();
    let leaf = rcgen::CertificateParams::new(names).unwrap().signed_by(&key, &issuer).unwrap();
    std::fs::write(certificates.join("ca.pem"), certificate.pem()).unwrap();
    std::fs::write(programs.join("cert.pem"), leaf.pem()).unwrap();
    std::fs::write(programs.join("key.pem"), key.serialize_pem()).unwrap();
    let dockerfile = format!(
        "FROM {release}\nCOPY cloudflared /usr/local/bin/cloudflared\nCOPY --chmod=0555 cert.pem key.pem /tls/\n\
         USER 65532:65532\nENTRYPOINT [\"cloudflared\"]\n"
    );
    std::fs::write(programs.join("Dockerfile"), dockerfile).unwrap();
    sh("docker", &["build", "-q", "--provenance=false", "-t", tunnel, programs.to_str().unwrap()]);
}
