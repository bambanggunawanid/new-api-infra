use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::Ms;
use serde_json::Value;

use crate::process::{Call, Output, Runner, run_to_file};
use crate::trouble::{Result, Trouble};

/// One container of our Compose project, as Docker describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub service: String,
    /// `created`, `running`, `exited`, …
    pub status: String,
    /// `healthy`, `unhealthy`, `starting`, or empty without a health check.
    pub health: String,
    pub restarts: u64,
    pub exit_code: i64,
    pub out_of_memory: bool,
    pub started: Option<Ms>,
    /// The reference it was made from: `ghcr.io/x/blance@sha256:…`.
    pub image: String,
    /// What Compose remembers to see whether a service changed.
    pub config_hash: String,
    /// Published ports as `127.0.0.1:8082`.
    pub published: Vec<String>,
}

impl Container {
    pub fn running(&self) -> bool {
        self.status == "running" || self.status == "restarting" || self.status == "paused"
    }

    pub fn healthy(&self) -> bool {
        self.status == "running" && (self.health == "healthy" || self.health.is_empty())
    }
}

/// How Compose is called: which file, and the values it may see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compose {
    pub project: String,
    /// `./edge` in the file means this folder, whichever release the file comes from.
    pub folder: PathBuf,
    pub file: PathBuf,
    pub env: BTreeMap<String, String>,
    pub profiles: Vec<String>,
}

/// A container that does one thing and is removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Once {
    pub image: String,
    pub user: String,
    /// `None`: no network at all.
    pub network: Option<String>,
    /// Folder or file here, place inside, read-only.
    pub mounts: Vec<(PathBuf, String, bool)>,
    pub env: BTreeMap<String, String>,
    pub entrypoint: Option<String>,
    pub args: Vec<String>,
    pub limit: Duration,
}

/// Everything this tool asks Docker to do.
pub trait Docker {
    /// All containers of the project, running or not.
    fn containers(&self) -> Result<Vec<Container>>;
    fn compose(&self, compose: &Compose, args: &[&str], limit: Duration) -> Result<Output>;
    fn exec(&self, container: &str, args: &[&str], env: &BTreeMap<String, String>, limit: Duration) -> Result<Output>;
    fn once(&self, once: &Once) -> Result<Output>;
    fn has_image(&self, image: &str) -> Result<bool>;
    fn pull(&self, image: &str) -> Result<()>;
    /// Copies a file or folder out of an image, as a tar file.
    fn copy_out(&self, image: &str, path: &str, to: &Path) -> Result<()>;
    fn signal(&self, container: &str, signal: &str) -> Result<()>;
    fn stop(&self, container: &str, wait: Duration) -> Result<()>;
    fn restart(&self, container: &str) -> Result<()>;
    /// The command lines of the programs in a container.
    fn programs(&self, container: &str) -> Result<Vec<String>>;
    /// Memory in use, in percent of the container's limit.
    fn memory(&self, container: &str) -> Result<f64>;
    fn remove(&self, container: &str) -> Result<()>;
    fn remove_image(&self, image: &str) -> Result<()>;

    fn container(&self, service: &str) -> Result<Option<Container>> {
        Ok(self.containers()?.into_iter().find(|c| c.service == service))
    }
}

/// Docker through its command line.
pub struct Cli<R> {
    pub run: R,
    pub project: String,
}

impl<R: Runner> Cli<R> {
    fn docker(args: &[&str]) -> Call {
        Call::new("docker").args(args.iter().copied())
    }

    fn compose_call(compose: &Compose, args: &[&str]) -> Call {
        let mut call = Self::docker(&["compose", "--project-name", &compose.project])
            .arg("--project-directory")
            .arg(compose.folder.display().to_string())
            // Compose would read a file named .env by itself. Only this program reads it.
            .args(["--env-file", "/dev/null", "--file"])
            .arg(compose.file.display().to_string());
        for profile in &compose.profiles {
            call = call.args(["--profile", profile]);
        }
        call.env = compose.env.clone();
        call.args(args.iter().copied())
    }
}

impl<R: Runner> Docker for Cli<R> {
    fn containers(&self) -> Result<Vec<Container>> {
        let label = format!("label=com.docker.compose.project={}", self.project);
        let ids = self.run.must(&Self::docker(&["ps", "--all", "--quiet", "--no-trunc", "--filter", &label]))?.text();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // One that disappears between the two calls makes `inspect` fail, but it still prints the others.
        let output = self.run.run(&Self::docker(&["container", "inspect"]).args(ids.lines()))?;
        let list: Vec<Value> = serde_json::from_slice(&output.out)
            .map_err(|error| Trouble::new(format!("docker inspect: {error}\n    {}", output.tail())))?;
        let mut found: Vec<Container> = list.iter().filter_map(read_container).collect();
        found.sort_by(|a, b| a.service.cmp(&b.service));
        Ok(found)
    }

    fn compose(&self, compose: &Compose, args: &[&str], limit: Duration) -> Result<Output> {
        self.run.must(&Self::compose_call(compose, args).within(limit))
    }

    fn exec(&self, container: &str, args: &[&str], env: &BTreeMap<String, String>, limit: Duration) -> Result<Output> {
        let mut call = Call::new("docker").arg("exec");
        for name in env.keys() {
            // Only the name: Docker takes the value from this process, so the list of processes does not show it.
            call = call.args(["--env", name]);
        }
        call.env.clone_from(env);
        self.run.run(&call.arg(container).args(args.iter().copied()).within(limit))
    }

    fn once(&self, once: &Once) -> Result<Output> {
        let mut call = Self::docker(&["run", "--rm", "--read-only", "--cap-drop", "ALL"])
            .args(["--security-opt", "no-new-privileges:true", "--pids-limit", "256", "--memory", "2g"])
            .args([
                "--tmpfs",
                "/tmp:mode=1777,size=64m",
                "--tmpfs",
                "/run:mode=1777,size=1m",
                "--pull",
                "never",
                "--user",
                &once.user,
            ])
            .args(["--network", once.network.as_deref().unwrap_or("none")]);
        for (from, to, read_only) in &once.mounts {
            let mode = if *read_only { ",readonly" } else { "" };
            call = call.arg("--mount").arg(format!("type=bind,source={},target={to}{mode}", from.display()));
        }
        for name in once.env.keys() {
            call = call.args(["--env", name]);
        }
        call.env.clone_from(&once.env);
        if let Some(entrypoint) = &once.entrypoint {
            call = call.args(["--entrypoint", entrypoint]);
        }
        self.run.run(&call.arg(&once.image).args(once.args.iter().cloned()).within(once.limit))
    }

    fn has_image(&self, image: &str) -> Result<bool> {
        Ok(self.run.run(&Self::docker(&["image", "inspect", "--format", "{{.Id}}", image]))?.ok())
    }

    fn pull(&self, image: &str) -> Result<()> {
        self.run.must(&Self::docker(&["pull", "--quiet", image]).within(Duration::from_mins(10))).map(|_| ())
    }

    fn copy_out(&self, image: &str, path: &str, to: &Path) -> Result<()> {
        // The command is never started; an image without one needs any word here.
        let id =
            self.run.must(&Self::docker(&["create", "--pull", "never", "--network", "none", image, "none"]))?.text();
        let from = format!("{id}:{path}");
        let copied = run_to_file(&Self::docker(&["cp", &from, "-"]).within(Duration::from_mins(2)), &to.to_path_buf());
        let removed = self.run.must(&Self::docker(&["rm", "--force", &id]));
        copied.and(removed.map(|_| ()))
    }

    fn signal(&self, container: &str, signal: &str) -> Result<()> {
        self.run.must(&Self::docker(&["kill", "--signal", signal, container])).map(|_| ())
    }

    fn stop(&self, container: &str, wait: Duration) -> Result<()> {
        let seconds = wait.as_secs().to_string();
        let call = Self::docker(&["stop", "--time", &seconds, container]);
        self.run.must(&call.within(wait + Duration::from_secs(30))).map(|_| ())
    }

    fn restart(&self, container: &str) -> Result<()> {
        self.run.must(&Self::docker(&["restart", "--time", "10", container])).map(|_| ())
    }

    fn programs(&self, container: &str) -> Result<Vec<String>> {
        let text = self.run.must(&Self::docker(&["top", container, "-eo", "pid,args"]))?.text();
        // The first line names the columns; Docker wants the process number among them.
        Ok(text
            .lines()
            .skip(1)
            .filter_map(|l| l.trim().split_once(' ').map(|(_, args)| args.trim().to_owned()))
            .collect())
    }

    fn memory(&self, container: &str) -> Result<f64> {
        let text =
            self.run.must(&Self::docker(&["stats", "--no-stream", "--format", "{{.MemPerc}}", container]))?.text();
        text.trim_end_matches('%').parse().map_err(|_| Trouble::new(format!("docker stats says \"{text}\"")))
    }

    fn remove(&self, container: &str) -> Result<()> {
        self.run.must(&Self::docker(&["rm", "--force", container])).map(|_| ())
    }

    fn remove_image(&self, image: &str) -> Result<()> {
        self.run.must(&Self::docker(&["image", "rm", image])).map(|_| ())
    }
}

fn read_container(of: &Value) -> Option<Container> {
    let text = |path: &str| of.pointer(path).and_then(Value::as_str).unwrap_or_default().to_owned();
    let published = of.pointer("/HostConfig/PortBindings").and_then(Value::as_object).into_iter().flatten();
    Some(Container {
        name: text("/Name").trim_start_matches('/').to_owned(),
        service: of.pointer("/Config/Labels/com.docker.compose.service")?.as_str()?.to_owned(),
        status: text("/State/Status"),
        health: text("/State/Health/Status"),
        restarts: of.pointer("/RestartCount").and_then(Value::as_u64).unwrap_or(0),
        exit_code: of.pointer("/State/ExitCode").and_then(Value::as_i64).unwrap_or(0),
        out_of_memory: of.pointer("/State/OOMKilled").and_then(Value::as_bool).unwrap_or(false),
        started: Ms::parse(&text("/State/StartedAt")),
        image: text("/Config/Image"),
        config_hash: text("/Config/Labels/com.docker.compose.config-hash"),
        published: published
            .filter_map(|(_, list)| list.as_array())
            .flatten()
            .map(|to| {
                let part = |name: &str| to.get(name).and_then(Value::as_str).unwrap_or_default();
                format!("{}:{}", part("HostIp"), part("HostPort"))
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Writes down each call and gives the same answer to all.
    struct Notes(RefCell<Vec<Call>>, Output);

    impl Runner for Notes {
        fn run(&self, call: &Call) -> Result<Output> {
            self.0.borrow_mut().push(call.clone());
            Ok(self.1.clone())
        }
        fn attach(&self, call: &Call) -> Result<i32> {
            self.run(call).map(|output| output.code)
        }
    }

    fn cli(out: &str) -> Cli<Notes> {
        let output = Output { out: out.as_bytes().to_vec(), ..Output::default() };
        Cli { run: Notes(RefCell::default(), output), project: "blance".to_owned() }
    }

    #[test]
    fn secrets_travel_beside_the_arguments() {
        let docker = cli("");
        let env = BTreeMap::from([("VERIFY_API_KEY".to_owned(), "hunter2".to_owned())]);
        docker.exec("blance-core-blue-1", &["/blance-server", "probe"], &env, Duration::from_secs(1)).unwrap();
        let once = Once { image: "x@sha256:1".to_owned(), user: "1:1".to_owned(), env: env.clone(), ..Once::default() };
        docker.once(&once).unwrap();
        let compose = Compose { env, profiles: vec!["replica".to_owned()], ..Compose::default() };
        docker.compose(&compose, &["up", "-d"], Duration::from_secs(1)).unwrap();
        for call in docker.run.0.borrow().iter() {
            assert!(!call.shown().contains("hunter2"), "{}", call.shown());
            assert_eq!(call.env["VERIFY_API_KEY"], "hunter2");
        }
    }

    #[test]
    fn a_container_for_one_task_has_no_rights_and_no_network() {
        let docker = cli("");
        let once = Once {
            image: "x@sha256:1".to_owned(),
            user: "10001:10001".to_owned(),
            mounts: vec![(PathBuf::from("/a"), "/data".to_owned(), true)],
            args: vec!["doctor".to_owned()],
            ..Once::default()
        };
        docker.once(&once).unwrap();
        let shown = docker.run.0.borrow()[0].shown();
        for part in
            ["--read-only", "--cap-drop ALL", "--network none", "--pull never", "source=/a,target=/data,readonly"]
        {
            assert!(shown.contains(part), "{part} in {shown}");
        }
        assert!(shown.ends_with("x@sha256:1 doctor"));
    }

    #[test]
    fn compose_never_reads_the_settings_file_by_itself() {
        let docker = cli("");
        let compose = Compose {
            project: "blance".to_owned(),
            folder: PathBuf::from("/opt/blance/compose"),
            file: PathBuf::from("/opt/blance/releases/ab/kit/compose/compose.yml"),
            ..Compose::default()
        };
        docker.compose(&compose, &["config", "-q"], Duration::from_secs(1)).unwrap();
        assert_eq!(
            docker.run.0.borrow()[0].shown(),
            "docker compose --project-name blance --project-directory /opt/blance/compose --env-file /dev/null --file \
             /opt/blance/releases/ab/kit/compose/compose.yml config -q"
        );
    }

    #[test]
    fn programs_are_read_without_their_numbers() {
        let docker = cli(
            "PID   COMMAND\n 1204  nginx: master process nginx -c x\n 99999 nginx: worker process is shutting down\n",
        );
        assert_eq!(
            docker.programs("x").unwrap(),
            ["nginx: master process nginx -c x", "nginx: worker process is shutting down"].map(|l| l.to_owned())
        );
    }

    #[test]
    fn a_container_is_read_from_inspect() {
        let json = r#"[{"Name":"/blance-core-blue-1","RestartCount":2,
          "State":{"Status":"running","ExitCode":0,"OOMKilled":false,"StartedAt":"2026-12-23T07:00:00.5Z","Health":{"Status":"healthy"}},
          "Config":{"Image":"ghcr.io/x/blance@sha256:ab","Labels":{"com.docker.compose.service":"core-blue","com.docker.compose.config-hash":"h1"}},
          "HostConfig":{"PortBindings":{"8082/tcp":[{"HostIp":"127.0.0.1","HostPort":"8082"}]}}}]"#;
        let found = cli(json).containers().unwrap();
        assert_eq!(found.len(), 1);
        let one = &found[0];
        assert!(one.running() && one.healthy());
        assert_eq!((one.service.as_str(), one.restarts, one.config_hash.as_str()), ("core-blue", 2, "h1"));
        assert_eq!(one.published, ["127.0.0.1:8082"]);
        assert_eq!(one.started, Ms::parse("2026-12-23T07:00:00.5Z"));
    }
}
