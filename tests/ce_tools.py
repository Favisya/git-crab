"""Resolve optional GitLab CE helpers from a GitCrab checkout."""
import json
import os
from pathlib import Path
import subprocess

SCHEMA_VALIDATOR = "api/schemas.rb"


def require(name):
    path = Path(__file__).resolve().parents[1] / "tools/ce" / name
    if not path.is_file():
        raise SystemExit(f"Missing {path.name}. Run 'git submodule update --init tools/ce' from the GitCrab root.")
    return path


def schema_checkout(value):
    """Check the validator before a comparison creates any test data."""
    require(SCHEMA_VALIDATOR)
    return Path(value)


def validate_schemas(root, cases, env=None):
    if env is None:
        env = os.environ
    result = subprocess.run(
        [env.get("RUBY", "ruby"), require(SCHEMA_VALIDATOR), root],
        input=json.dumps(cases), env=env, text=True, capture_output=True, check=True,
    )
    return json.loads(result.stdout)
