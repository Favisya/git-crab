"""Run the paired CE replacement checks and write a report keyed by roadmap criteria."""
import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import os
import re
from secrets import token_urlsafe
import subprocess
import sys

from run import HERE, PIN, api, ce_tools, disposable_server, git, smoke


ROOT = HERE.parents[1]
SUITES = {
    "schemas": "E01.02.02-01",
    "qa_native_api": "E01.02.02-01",
    "qa_native_browser": "E02.01.01-01",
    "performance": "E07.02.02-01",
    "paired_fixture": "E01.02.01-01",
}
SERVER_SOURCE = ("Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain.toml", "src", "migrations", "web", "frontend", "interop")


def write_log(path, log, secrets):
    path.parent.mkdir(parents=True, exist_ok=True)
    for secret in secrets:
        log = log.replace(secret, "[redacted]")
    log = re.sub(r"(?:glpat-|glrt-|glcbt-|fg_)[A-Za-z0-9_-]+", "[redacted]", log)
    path.write_text(log, encoding="utf-8")


def execute(command, path, env, secrets):
    try:
        result = subprocess.run(command, cwd=ROOT, env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=700)
        raw, code = result.stdout, result.returncode
    except subprocess.TimeoutExpired as error:
        raw, code = error.output or b"", 124
    write_log(path, raw.decode(errors="replace"), secrets)
    return code


@contextmanager
def qa_target(args, ce, env):
    group, visibility = args.ce_qa_group, args.ce_qa_group_visibility
    settings = {"GITLAB_SANDBOX_NAME": group, "QA_GROUP_VISIBILITY": visibility}
    if ce:
        yield args.ce_base, env | settings, ()
        return
    with disposable_server(None, prefix="forge-native-qa-") as (_, local_env, base, user, token):
        password = token_urlsafe(24)
        subprocess.run([smoke.BINARY, "set-password", user], env=local_env, check=True,
                       input=(password + "\n").encode(), timeout=60)
        status, _ = api(base, token, "/groups", "POST", {"name": group, "path": group, "visibility": visibility})
        if status != 201:
            raise RuntimeError(f"Create local QA group: HTTP {status}")
        local_env.pop("GITLAB_QA_ADMIN_ACCESS_TOKEN", None)
        settings.update(GITLAB_USERNAME=user, GITLAB_PASSWORD=password, GITLAB_QA_ACCESS_TOKEN=token,
                        QA_NO_ADMIN_ENV="true")
        yield base, local_env | settings, (password, token)


def read_json(path):
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (FileNotFoundError, json.JSONDecodeError):
        return {}
    return value if isinstance(value, dict) else {}


def check(results, name, target, passed, evidence, reason=None, **details):
    status = "skipped" if passed is None else "passed" if passed else "failed"
    results.append({"criterion": SUITES[name], "mode": name, "target": target,
                    "status": status, "evidence": evidence, "reason": reason, **details})
    print(f"{target} {name}: {status}", flush=True)


def target_checks(args, target, env, results, secrets):
    launcher = ce_tools.require("qa/run-gitlab-qa")
    upstream, root = args.upstream, args.output / target
    ce = target == "ce"
    remote = ["--base", args.ce_base] if ce else []
    contracts = root / "contracts"
    contract_file = contracts / "report.json"
    contract_log = contracts / "command.log"
    code = execute([sys.executable, HERE / "run.py", ROOT, upstream, "--label", target,
                    "--output", contracts, *remote], contract_log, env, secrets)
    evidence = str((contract_file if contract_file.is_file() else contract_log).relative_to(args.output))
    contract = read_json(contract_file)
    schemas = contract.get("checks", [])
    check(results, "schemas", target, code == 0 and len(schemas) == 14 and all(not row["errors"] for row in schemas),
          evidence, command_exit=code, cases=[{"id": row["schema"], "status": "failed" if row["errors"] else "passed"}
                                              for row in schemas])
    for suite in ("api", "browser"):
        directory = root / f"native-{suite}"
        native_file, native_log = directory / "report.json", directory / "command.log"
        try:
            with qa_target(args, ce, env) as (base, qa_env, qa_secrets):
                code = execute([launcher, upstream, base, target, suite, native_file.parent],
                               native_log, qa_env, [*secrets, *qa_secrets])
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            code = 1
            write_log(native_log, f"{error}\n", secrets)
        native = read_json(native_file)
        passed = code == 0 and native.get("exit") == 0 and native.get("mode") == "upstream_qa"
        check(results, f"qa_native_{suite}", target, passed,
              str((native_file if native_file.is_file() else native_log).relative_to(args.output)), command_exit=code,
              examples=native.get("examples", []))

    if args.performance:
        log = root / "performance.json"
        code = execute([sys.executable, HERE.parent / "performance.py", "--label", target, *remote], log, env, secrets)
        performance = read_json(log)
        check(results, "performance", target, code == 0 and bool(performance.get("measurements")),
              str(log.relative_to(args.output)), command_exit=code)
    else:
        check(results, "performance", target, None, None, "Enable with --performance using the same CPU and topology.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ce-base", required=True, help="Disposable stock CE instance")
    parser.add_argument("--ce-actors", required=True, type=Path, help="Actor directory used by paired_fixture.py")
    parser.add_argument("--ce-qa-group", required=True, help="Disposable stock group owned by the auth actor")
    parser.add_argument("--ce-qa-group-visibility", choices=("public", "private"), default="public")
    parser.add_argument("--upstream", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="New directory outside the source tree")
    parser.add_argument("--performance", action="store_true")
    args = parser.parse_args()
    args.output, args.upstream, args.ce_actors = (path.resolve() for path in (args.output, args.upstream, args.ce_actors))
    args.ce_base = args.ce_base.rstrip("/")
    if git(args.upstream, "rev-parse", "HEAD") != PIN:
        parser.error("Expected the pinned FOSS checkout")
    owner = read_json(args.ce_actors / "auth.json")
    if not all(owner.get(key) for key in ("username", "token", "password")):
        parser.error("auth.json requires a test username, token and password")
    status, version = api(args.ce_base, owner["token"], "/version")
    revision = version.get("revision", "") if status == 200 else ""
    if (status != 200 or version.get("version") != "19.6.2" or version.get("enterprise")
            or len(revision) < 7 or not PIN.startswith(revision)):
        parser.error("CE /api/v4/version does not identify the pinned FOSS 19.6.2 build")
    with open(smoke.BINARY, "rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    server_tree = subprocess.check_output(["git", "-C", ROOT, "ls-tree", "-r", "HEAD", "--", *SERVER_SOURCE])
    report = {"forge": {"revision": git(ROOT, "rev-parse", "HEAD"), "binary_sha256": digest,
                        "server_tree_sha256": hashlib.sha256(server_tree).hexdigest(),
                        "source_dirty": bool(git(ROOT, "status", "--porcelain", "--untracked-files=no"))},
              "ce": {"source_revision": PIN, "api_revision": version["revision"], "version": version["version"]},
              "results": []}
    env = os.environ.copy()
    env["FORGE_BIN"] = smoke.BINARY
    secrets = [value for file in args.ce_actors.glob("*.json")
               for name, value in read_json(file).items() if name in {"token", "password"} and value]
    if admin_token := env.get("GITLAB_QA_ADMIN_ACCESS_TOKEN"):
        secrets.append(admin_token)
    username, token, password = (owner[key] for key in ("username", "token", "password"))
    ce_env = env | {"QA_USERNAME": username, "QA_TOKEN": token, "GITLAB_USERNAME": username,
                    "GITLAB_QA_ACCESS_TOKEN": token, "GITLAB_PASSWORD": password,
                    "BENCH_USER": username, "BENCH_TOKEN": token}
    args.output.mkdir(parents=True)
    results = report["results"]
    fixture = args.output / "paired-fixture.json"
    code = execute([sys.executable, HERE / "paired_fixture.py", "--ce-base", args.ce_base, "--ce-actors", args.ce_actors,
                    "--upstream", args.upstream, "--output", fixture],
                   args.output / "paired-fixture.log", env, secrets)
    pair = read_json(fixture)
    check(results, "paired_fixture", "both", code == 0 and bool(pair), fixture.name,
          command_exit=code, differences=pair.get("differences", []))
    target_checks(args, "ce", ce_env, results, secrets)
    target_checks(args, "forge", env, results, secrets)
    report["counts"] = {state: sum(row["status"] == state for row in results)
                        for state in ("passed", "failed", "skipped")}
    (args.output / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return int(report["counts"]["failed"] > 0)


if __name__ == "__main__":
    sys.exit(main())
