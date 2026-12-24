//! E43: who reaches whom, what the machine shows to others, and headers that somebody made up.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::TcpStream;

use crate::town::Town;

/// Every address on which something of ours listens, `@` for the slot that is live, and who may open a connection to it.
const DOORS: [(&str, &str, &[&str]); 9] = [
    ("the API door of nginx", "172.30.1.20:80", &["cloudflared", "edge-proxy"]),
    ("the website door of nginx", "172.30.1.20:8080", &["cloudflared", "edge-proxy"]),
    ("the server for customers", "172.30.2.@:8080", &["edge-proxy", "core"]),
    ("the server for operators", "172.30.3.@:9090", &["ops-proxy", "core"]),
    ("the server for the bot", "172.30.7.@:9091", &["bot", "core"]),
    // The server shares a network with each of the two. nginx refuses it: see below.
    ("nginx from the side of the server", "172.30.2.20:80", &["edge-proxy", "core"]),
    ("the operators' nginx from the side of the server", "172.30.3.60:8082", &["ops-proxy", "core"]),
    ("the operators' nginx", "172.30.4.60:8082", &["ops-proxy"]),
    ("the health of the operators' nginx", "172.30.4.60:8090", &[]),
];
const EVERYBODY: [&str; 5] = ["cloudflared", "edge-proxy", "ops-proxy", "core", "bot"];

/// Oracle's address, at which every program could read who this machine is there. Its name server has the same one.
const IDENTITY: &str = "169.254.169.254:80";
const NAMES: &str = "169.254.169.254:53";

/// A computer behind the machine that has Oracle's address, and a program that listens on every address of the machine, as
/// somebody may start one by mistake. Without them a door would look closed because nobody is behind it. The firewall is made
/// anew when the user of the workflows is there; it keeps nothing open for the model maker of these tests (port 9999).
fn neighbours(town: &Town) {
    let machine = &town.machine;
    machine
        .run(
            "set -e; ip netns add cloud; ip link add cloud0 type veth peer name cloud1 netns cloud
            ip address add 192.0.2.1/30 dev cloud0; ip link set cloud0 up
            ip -n cloud address add 192.0.2.2/30 dev cloud1; ip -n cloud address add 169.254.169.254/32 dev cloud1
            ip -n cloud link set cloud1 up
            ip route add 169.254.169.254 via 192.0.2.2
            for port in 53 80; do systemd-run --unit=cloud-$port ip netns exec cloud /usr/local/sbin/model-maker 0.0.0.0:$port; done
            systemd-run --unit=careless /usr/local/sbin/model-maker 0.0.0.0:7777
            useradd --system ghrunner; blance-firewall apply
            iptables -I BLANCE-IN 1 -p tcp --dport 9999 -j ACCEPT",
        )
        .good();
    let reaches = |who: &str, to: &str| {
        machine.run(&format!("timeout 2 runuser -u {who} -- bash -c 'exec 3<>/dev/tcp/{}'", to.replace(':', "/"))).code
            == 0
    };
    machine.until("the neighbours", 30, || [IDENTITY, NAMES].iter().all(|at| reaches("root", at)));
    machine.round("the job of a workflow does not read who the machine is", || {
        assert!(reaches("nobody", IDENTITY) && !reaches("ghrunner", IDENTITY) && reaches("ghrunner", NAMES));
    });
    let careless = town.wait(TcpStream::connect((town.at, 7777)));
    assert!(careless.is_ok(), "nobody listens on every address: {careless:?}");
}

/// Runs a line in the network of a container. The images themselves hold no tools.
fn inside(town: &Town, slot: &str, who: &str, line: &str) -> String {
    let service = if who == "core" { format!("core-{slot}") } else { who.to_owned() };
    let find = format!("docker inspect --format '{{{{.State.Pid}}}}' blance-{service}-1");
    let id = town.machine.run(&find).good().text;
    town.machine.run(&format!("nsenter --target {id} --net {line}")).text
}

/// Those of these addresses to which a container can open a connection. All are tried at once: most of them stay silent.
fn opens(town: &Town, slot: &str, who: &str, to: &[String]) -> Vec<String> {
    let list = to.join(" ");
    let line = format!(
        "bash -c 'for to in {list}; do (timeout 2 bash -c \"exec 3<>/dev/tcp/${{to/://}}\" 2>/dev/null && echo $to) & done; wait'"
    );
    inside(town, slot, who, &line).lines().map(str::to_owned).collect()
}

#[test]
fn e43_every_door_is_open_only_for_whom_it_is_meant_and_made_up_headers_do_nothing() {
    let Some(_runtime) = crate::ready() else { return };
    let town = Town::new("e43", 24);
    let machine = &town.machine;
    machine.first_deploy();
    // Somewhere outside: the mail service of this test.
    let outside = town.outside();
    neighbours(&town);
    for slot in ["blue", "green"] {
        machine.round(&format!("who reaches whom, with {slot}"), || {
            if slot == "green" {
                machine.ctl(&format!("deploy {} --watch 5", machine.good_release())).good();
            }
            assert_eq!(machine.live().0, slot);
            let own = if slot == "blue" { "11" } else { "12" };
            let mut wrong = Vec::new();
            // The machine itself: its registry, its operator door, and the careless program.
            let machine_itself: Vec<String> =
                (1..=8).flat_map(|net| [22, 5000, 7777, 8082].map(|port| format!("172.30.{net}.1:{port}"))).collect();
            for who in EVERYBODY {
                let doors = DOORS.map(|(_, at, _)| at.replace('@', own));
                let world = [outside.clone(), IDENTITY.to_owned(), NAMES.to_owned()];
                let open = opens(&town, slot, who, &[&doors[..], &world, &machine_itself].concat());
                for ((name, _, may), at) in DOORS.iter().zip(&doors) {
                    if open.contains(at) != may.contains(&who) {
                        wrong.push(format!(
                            "{who} to {name} ({at}) is {}",
                            if open.contains(at) { "open" } else { "closed" }
                        ));
                    }
                }
                // Only those who have business outside get there.
                for (at, name) in [(&world[0], "the world outside"), (&world[2], "Oracle's name server")] {
                    if open.contains(at) != ["cloudflared", "core", "bot"].contains(&who) {
                        wrong.push(format!("{who} to {name}"));
                    }
                }
                if open.contains(&world[1]) {
                    wrong.push(format!("{who} to the page with the identity of the machine"));
                }
                wrong.extend(
                    open.iter()
                        .filter(|at| machine_itself.contains(at))
                        .map(|at| format!("{who} to the machine at {at}")),
                );
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        });
    }
    machine.run("systemctl stop careless").good();
    machine.round("nothing listens beyond 127.0.0.1", || {
        // 9999 is the model maker of this test.
        let open = machine.run("ss -ltnH | awk '{print $4}' | grep -v '^127\\.\\|^\\[::1\\]' | grep -v ':9999$'").text;
        assert_eq!(open, "", "open to everybody");
        let published = machine.run("docker ps --format '{{.Names}} {{.Ports}}' | grep '^blance-.*->'").text;
        assert_eq!(published, "blance-ops-proxy-1 80/tcp, 127.0.0.1:8082->8082/tcp");
        for port in [22, 80, 443, 2375, 5000, 8080, 8082, 8090, 9090, 9091, 20241] {
            let at = SocketAddr::from((town.at, port));
            let tried = town.wait(tokio::time::timeout(Duration::from_secs(1), TcpStream::connect(at)));
            assert!(!matches!(tried, Ok(Ok(_))), "port {port} is open from outside");
        }
        // The list is no proof unless the way there works.
        assert!(town.wait(TcpStream::connect((town.at, 9999))).is_ok());
    });
    machine.round("only root of the machine reaches the operator door and the containers", || {
        let code = |who: &str, url: &str| {
            let curl = format!("curl -s -m 3 -o /dev/null -w '%{{http_code}}' -H 'Host: box.tail1.ts.net:8443' -H 'X-Forwarded-For: 100.64.0.9' -H 'Tailscale-User-Login: owner@example.com' {url}");
            machine.run(&format!("runuser -u {who} -- {curl}")).text
        };
        assert_eq!(code("root", "http://127.0.0.1:8082/login"), "200");
        for url in ["http://127.0.0.1:8082/login", "http://172.30.4.60:8082/login", "http://172.30.3.12:9090/login"] {
            assert_eq!(code("nobody", url), "000", "{url}");
        }
        // Not even root stands in for the proxy of the operators or for that of the customers.
        assert_eq!(code("root", "http://172.30.3.12:9090/login"), "403");
        assert_eq!(code("root", "http://172.30.2.12:8080/login"), "421");
        for path in ["metrics", "healthz", "readyz"] {
            assert_eq!(code("root", &format!("http://127.0.0.1:8082/{path}")), "404", "{path}");
        }
    });
    made_up_headers(&town);
    machine.no_faults();
}

fn made_up_headers(town: &Town) {
    let machine = &town.machine;
    let slot = machine.live().0;
    let forged = "-H 'X-Real-IP: 1.1.1.1' -H 'X-Forwarded-For: 1.1.1.1' -H 'Forwarded: for=1.1.1.1' -H 'True-Client-IP: 1.1.1.1' \
        -H 'X-Forwarded-Host: evil.test' -H 'X-Blance-Door: web' -H 'X-Blance-Telegram-User: 5000' \
        -H 'Tailscale-User-Login: owner@example.com' -H 'CF-Connecting-IP: 203.0.113.50' -H 'CF-IPCountry: ID'";
    let curl = "curl -s -m 10 -w ' %{http_code}'";
    machine.round("a visitor is who Cloudflare says", || {
        let key = &machine.key;
        let body = crate::town::question();
        let line = format!("{curl} http://172.30.1.20/v1/messages -H 'Host: api.shop.test' -H 'x-api-key: {key}' -H 'anthropic-version: 2023-06-01' -H 'content-type: application/json' {forged} -d '{body}'");
        let said = inside(town, &slot, "cloudflared", &line);
        assert!(said.ends_with(" 200"), "{said}");
        assert_eq!(town.one("SELECT ip FROM requests ORDER BY id DESC LIMIT 1"), "203.0.113.50");
    });
    machine.round("nobody becomes an operator at the website", || {
        for path in ["customers", "service", "money/unknown", "metrics", "readyz", "internal/ready"] {
            for (port, host) in [
                (8080, "shop.test"),
                (8080, "box.tail1.ts.net:8443"),
                (80, "api.shop.test"),
                (80, "box.tail1.ts.net:8443"),
            ] {
                let line = format!("{curl} -o /dev/null http://172.30.1.20:{port}/{path} -H 'Host: {host}' {forged}");
                let said = inside(town, &slot, "cloudflared", &line);
                assert!(["404", "421"].contains(&said.trim()), "{host} {port} /{path}: {said}");
            }
        }
    });
    machine.round("another container is not believed, whatever it says", || {
        for (who, at, wanted) in [
            ("core", "172.30.2.20:80/v1/models", "403"),
            ("core", "172.30.2.20:8080/login", "403"),
            ("core", "172.30.3.60:8082/login", "403"),
        ] {
            let said =
                inside(town, &slot, who, &format!("{curl} -o /dev/null http://{at} -H 'Host: shop.test' {forged}"));
            assert_eq!(said.trim(), wanted, "{who} at {at}");
        }
        // The bot asks its own door with its own password and gets nothing without it.
        let own = if slot == "blue" { "11" } else { "12" };
        let said = inside(
            town,
            &slot,
            "bot",
            &format!("{curl} -o /dev/null http://172.30.7.{own}:9091/internal/notices {forged}"),
        );
        assert!(["401", "403", "404"].contains(&said.trim()), "{said}");
    });
    machine.round("made up addresses buy no more tries", || {
        let line = format!("for n in $(seq 60); do {curl} -o /dev/null -X POST http://172.30.1.20:8080/login -H 'Host: shop.test' -H 'CF-Connecting-IP: 203.0.113.60' -H \"X-Real-IP: 10.0.0.$n\" -H \"X-Forwarded-For: 10.0.0.$n\" -d x=1; done");
        let said = inside(town, &slot, "cloudflared", &format!("bash -c '{}'", line.replace('\'', "'\\''")));
        let refused = said.split_whitespace().filter(|code| *code == "429").count();
        assert!(refused >= 20, "{refused} of 60 were refused: {said}");
    });
}
