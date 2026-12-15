use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::{env, fs, thread, time::Instant};

// Hit the actual HTTPS listener with fresh connections. Check the same 20 commits
// in the same order against the independent client checkout on every request.
struct History {
    url: String,
    creds: Value,
    expected: Vec<String>,
}

impl History {
    fn get(&self, role: &str) -> Result<f64> {
        let start = Instant::now();
        let mut curl = Command::new("curl")
            .args([
                "-qSs",
                "--noproxy",
                "*",
                "--max-time",
                "30",
                "--cacert",
                &env::var("E7_CA")?,
                "-H",
                "@-",
                "-w",
                "\n%{http_code}",
                &self.url,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(
            curl.stdin.take().unwrap(),
            "PRIVATE-TOKEN: {}",
            self.creds[role]["token"].as_str().unwrap()
        )?;
        let result = curl.wait_with_output()?;
        let ms = start.elapsed().as_secs_f64() * 1000.;
        ensure!(result.status.success(), "curl failed");
        let body = std::str::from_utf8(&result.stdout)?;
        let (body, code) = body.rsplit_once('\n').unwrap();
        if role == "outsider" {
            ensure!(code == "404", "outsider read returned {code}");
        } else {
            ensure!(code == "200", "history returned {code}");
            let rows: Vec<Value> = serde_json::from_str(body)?;
            ensure!(
                rows.iter().map(|r| &r["id"]).eq(self.expected.iter()),
                "history mismatch"
            );
        }
        Ok(ms)
    }
}

pub fn history(verify: bool) -> Result<()> {
    let dir = env::var("E7_ROOT")? + "/git";
    let project = fs::read_to_string(format!("{dir}/id"))?
        .trim()
        .parse::<u64>()?;
    let git = Command::new("git")
        .current_dir(format!("{dir}/repo"))
        .args(["rev-list", "--max-count=20", "main"])
        .output()?;
    ensure!(git.status.success());
    let history = History {
        url: format!(
            "{}/api/v4/projects/{project}/repository/commits?ref_name=main&per_page=20",
            env::var("E7_BASE")?
        ),
        creds: serde_json::from_slice(&fs::read(env::var("E7_CREDS")?)?)?,
        expected: String::from_utf8(git.stdout)?
            .lines()
            .map(String::from)
            .collect(),
    };
    ensure!(history.expected.len() == 20);
    if verify {
        for role in ["owner", "developer", "reporter", "outsider"] {
            history.get(role)?;
        }
        println!(
            "{}",
            json!({"head":history.expected[0],"verified":20,"outsider":404})
        );
        return Ok(());
    }
    let n = env::var("E7_N")?.parse::<usize>()?;
    ensure!(n > 0 && n.is_multiple_of(4));
    for clients in [1, 4] {
        let start = Instant::now();
        let values = thread::scope(|scope| {
            let client = || {
                (0..n / clients)
                    .map(|_| history.get("reporter"))
                    .collect::<Result<Vec<_>>>()
            };
            let threads: Vec<_> = (0..clients).map(|_| scope.spawn(client)).collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Result<Vec<_>>>()
        })?;
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
        for ms in values.into_iter().flatten() {
            println!(
                "{}",
                json!({"op":format!("api.history.c{clients}"),"ms":ms,"wall_ms":elapsed_ms,"ok":true})
            );
        }
    }
    Ok(())
}
