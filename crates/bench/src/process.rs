//! What the system knows about a process, and about everybody else on this machine.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

/// The clock of `/proc` ticks a hundred times a second on every Linux that we use.
const TICK: f64 = 0.01;

/// A running program.
#[derive(Clone, Copy, Debug)]
pub struct Process(pub u32);

impl Process {
    /// This program.
    pub fn own() -> Self {
        Self(std::process::id())
    }

    fn file(self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/{}/{name}", self.0))
    }

    /// Seconds of processor time so far, of all its threads.
    pub fn cpu(self) -> f64 {
        let text = std::fs::read_to_string(self.file("stat")).unwrap_or_default();
        // The name in brackets may hold spaces.
        let numbers: Vec<&str> = text.rsplit_once(')').map_or("", |(_, rest)| rest).split_whitespace().collect();
        let ticks = |at: usize| numbers.get(at).and_then(|word| word.parse::<f64>().ok()).unwrap_or_default();
        (ticks(11) + ticks(12)) * TICK
    }

    /// A line of `/proc/<id>/status` in MB.
    fn megabytes(self, name: &str) -> f64 {
        let text = std::fs::read_to_string(self.file("status")).unwrap_or_default();
        let line = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
        line.and_then(|line| line.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or_default() / 1024.0
    }

    /// Memory that it occupies now, in MB.
    pub fn resident(self) -> f64 {
        self.megabytes("VmRSS")
    }

    /// The most it occupied since [`Process::forget_peak`].
    pub fn peak(self) -> f64 {
        self.megabytes("VmHWM")
    }

    pub fn forget_peak(self) {
        let _ = std::fs::write(self.file("clear_refs"), "5");
    }

    /// Open files and connections.
    pub fn descriptors(self) -> usize {
        std::fs::read_dir(self.file("fd")).map_or(0, Iterator::count)
    }

    /// Open files whose name has this in it.
    pub fn files_named(self, part: &str) -> usize {
        let files = std::fs::read_dir(self.file("fd")).into_iter().flatten().flatten();
        let names = files.filter_map(|file| std::fs::read_link(file.path()).ok());
        names.filter(|name| name.to_string_lossy().contains(part)).count()
    }

    /// Open connections of this process to a port on this machine.
    pub fn connections_to(self, port: u16) -> usize {
        let files = std::fs::read_dir(self.file("fd")).into_iter().flatten().flatten();
        let own: HashSet<String> = files
            .filter_map(|file| {
                let name = std::fs::read_link(file.path()).ok()?.into_os_string().into_string().ok()?;
                Some(name.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())
            })
            .collect();
        let table = std::fs::read_to_string(self.file("net/tcp")).unwrap_or_default();
        let to = format!(":{port:04X}");
        let ours = |line: &str| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let inode = *words.get(9)?;
            (words[2].ends_with(&to) && own.contains(inode)).then(|| inode.to_owned())
        };
        // The system writes the table while it changes: on a busy machine a line can be there twice.
        table.lines().filter_map(ours).collect::<HashSet<_>>().len()
    }
}

/// How much the machine worked while something was measured, and for whom.
#[derive(Clone, Debug)]
pub struct Watch {
    began: Instant,
    all: f64,
    ours: f64,
    gateway: f64,
    of: Process,
}

/// What a [`Watch`] saw, in processor cores.
#[derive(Clone, Copy, Debug, Default)]
pub struct Work {
    pub seconds: f64,
    /// Processor seconds of the gateway.
    pub gateway: f64,
    /// Cores that customers and the stand-in used.
    pub generator_cores: f64,
    /// Cores that programs used which have nothing to do with us.
    pub others_cores: f64,
}

impl Watch {
    pub fn start(gateway: Process) -> Self {
        Self { began: Instant::now(), all: busy(), ours: Process::own().cpu(), gateway: gateway.cpu(), of: gateway }
    }

    pub fn stop(&self) -> Work {
        let seconds = self.began.elapsed().as_secs_f64();
        let gateway = self.of.cpu() - self.gateway;
        let ours = Process::own().cpu() - self.ours;
        let is_the_same = self.of.0 == std::process::id();
        let known = if is_the_same { ours } else { ours + gateway };
        Work {
            seconds,
            gateway,
            generator_cores: ours / seconds,
            others_cores: ((busy() - self.all - known) / seconds).max(0.0),
        }
    }
}

/// Seconds that all processors together have worked, or were taken away by the host of this virtual machine.
fn busy() -> f64 {
    let text = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let all = text.lines().next().unwrap_or_default().split_whitespace().skip(1);
    let ticks: Vec<f64> = all.filter_map(|word| word.parse().ok()).collect();
    // user, nice, system, idle, iowait, irq, softirq, steal
    [0, 1, 2, 5, 6, 7].iter().filter_map(|at| ticks.get(*at)).sum::<f64>() * TICK
}

/// The average number of programs that wanted to run in the last minute.
pub fn load_average() -> String {
    let text = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    text.split_whitespace().next().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_knows_its_connections_and_its_work() {
        let own = Process::own();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(own.connections_to(port), 0, "somebody who listens is no connection");
        let open = [(); 2].map(|()| std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
        assert_eq!(own.connections_to(port), 2);
        let folder = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(folder.path().join("only-here")).unwrap();
        assert_eq!((own.files_named("only-here"), own.files_named("nowhere")), (1, 0));
        drop(file);
        assert!(own.descriptors() >= 3 && own.resident() > 1.0);
        drop(open);
        let watch = Watch::start(own);
        let before = own.cpu();
        while own.cpu() < before + 0.05 {}
        let work = watch.stop();
        assert!(work.gateway > 0.03, "{work:?}");
    }
}
