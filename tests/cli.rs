//! Exercise both shipped binaries through a real, certificate-verified HTTPS connection.
use serde_json::{Value, json};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    process::{Child, Command, Output, Stdio},
    thread,
    time::Duration,
};
use tempfile::TempDir;

struct Fixture {
    server: Child,
    config: TempDir,
    url: String,
    owner: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Fixture {
    fn start() -> Self {
        let config = tempfile::tempdir().unwrap();
        let mut daemon = Command::new(env!("CARGO_BIN_EXE_locusd"));
        daemon.env_clear().arg("--config").arg(config.path());
        let init = daemon.arg("init").output().unwrap();
        assert!(
            init.status.success(),
            "{}",
            String::from_utf8_lossy(&init.stderr)
        );
        let owner = String::from_utf8(init.stdout).unwrap().trim().to_string();

        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let url = format!("https://{addr}");
        let server = Command::new(env!("CARGO_BIN_EXE_locusd"))
            .env_clear()
            .arg("--config")
            .arg(config.path())
            .args(["serve", "--bind", &addr.to_string(), "--origin", &url])
            .spawn()
            .unwrap();
        let mut fixture = Self {
            server,
            config,
            url,
            owner,
        };
        for _ in 0..100 {
            if TcpStream::connect(addr).is_ok() {
                return fixture;
            }
            assert!(
                fixture.server.try_wait().unwrap().is_none(),
                "Server failed to start"
            );
            thread::sleep(Duration::from_millis(50));
        }
        panic!("Server did not start");
    }

    fn cli(&self, token: &str) -> Command {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_locus"));
        cli.env_clear()
            .env("LOCUS_URL", &self.url)
            .env("LOCUS_CA", self.config.path().join("localhost-ca.pem"))
            .env("LOCUS_TOKEN", token);
        cli
    }

    fn json(&self, token: &str, args: &[&str]) -> Value {
        json_output(self.cli(token).args(args).arg("--json").output().unwrap())
    }

    fn denied(&self, token: &str, args: &[&str], reason: &str) {
        let result = self.cli(token).args(args).output().unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains(token));
        assert!(result.stdout.is_empty());
    }
}

fn json_output(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cli_owner_and_agent_round_trip() {
    let server = Fixture::start();
    let owner = server.owner.as_str();
    let run = |args: &[&str]| server.json(owner, args);
    let path = "career/projects/goal";

    let untrusted = server
        .cli(owner)
        .env_remove("LOCUS_CA")
        .arg("list")
        .output()
        .unwrap();
    assert!(!untrusted.status.success());
    let help = server.cli(owner).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(!String::from_utf8_lossy(&help.stdout).contains(owner));

    run(&["dimensions", "create", "career/projects"]);
    let mut put = server
        .cli(owner)
        .args([
            "--json",
            "put",
            path,
            "-",
            "--type",
            "json",
            "--provenance",
            "Personal plan",
            "--sensitivity",
            "sensitive",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    put.stdin
        .take()
        .unwrap()
        .write_all(br#"{"goals":["publish"],"active":true}"#)
        .unwrap();
    let created = json_output(put.wait_with_output().unwrap());
    assert_eq!(created["value"]["goals"][0], "publish");
    assert_eq!(created["version"], 1);
    let updated = run(&[
        "update",
        path,
        "false",
        "--type",
        "boolean",
        "--if-version",
        "1",
    ]);
    assert_eq!(updated["value"], false);
    assert_eq!(updated["sensitivity"], "sensitive");
    assert_eq!(updated["provenance"], "Personal plan");
    server.denied(
        owner,
        &["update", path, "stale", "--if-version", "1"],
        "Expected version",
    );
    assert_eq!(run(&["history", path])[1], created);

    let agent = run(&["agents", "create", "Planner"]);
    let id = agent["agent"]["id"].as_str().unwrap();
    let token = agent["token"].as_str().unwrap();
    assert_eq!(server.json(token, &["dimensions"]), json!([]));
    server.denied(token, &["get", path], "404");
    let grant = run(&[
        "grant",
        id,
        "--parameter",
        path,
        "--include-sensitive",
        "--for",
        "30m",
    ]);
    assert_eq!(server.json(token, &["list", "career"]), json!([updated]));
    server.denied(token, &["put", "career/extra", "other"], "403");
    server.denied(token, &["history", path], "403");
    run(&["revoke", grant["id"].as_str().unwrap()]);
    assert_eq!(server.json(token, &["list"]), json!([]));
    run(&["agents", "revoke", id]);
    server.denied(token, &["list"], "401");

    server.denied(owner, &["delete", path], "--yes");
    run(&["delete", path, "--yes", "--if-version", "2"]);
    run(&["dimensions", "delete", "career/projects"]);
    let events = run(&["logs", "--limit", "10"]);
    assert_eq!(events.as_array().unwrap().len(), 10);
    assert!(!events.to_string().contains(token));
}

#[test]
fn token_file_takes_precedence_and_redirects_stop_at_the_first_response() {
    use std::io::{BufRead, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    std::fs::write(&path, "test-fixture\n").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut headers = String::new();
        for line in BufReader::new(&stream).lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            headers.push_str(&line.to_lowercase());
            headers.push('\n');
        }
        assert!(headers.contains("authorization: bearer test-fixture\n"));
        stream.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_locus"))
        .env_clear()
        .env("LOCUS_URL", url)
        .env("LOCUS_TOKEN", "wrong-token")
        .arg("list")
        .arg("--token-file")
        .arg(path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("307"), "{error}");
    assert!(!error.contains("test-fixture"));
    worker.join().unwrap();
}
