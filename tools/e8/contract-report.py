#!/usr/bin/env python3
"""Check an E8 report against the pinned CE inventory and emit one TSV row per contract."""

import csv
import json
import sys
from collections import Counter
from pathlib import Path


def catalogs(fixtures):
    ids = json.loads((fixtures / "ce-19.6.2-contract-ids.json").read_bytes())
    rest = json.loads((fixtures / "ce-19.6.2-registered-routes.json").read_bytes())
    ids["rest"] = [" ".join(pair) for pair in rest["routes"]]
    with (fixtures / "ce-web-routes.tsv").open(encoding="utf-8", newline="") as web:
        ids["web"] = [f"{r['family']}/{r['state']}" for r in csv.DictReader(web, delimiter="\t")]
    return ids


def description(coverage, name):
    if name in coverage["scenarios"]:
        spec = coverage["scenarios"][name]
        return spec["client"], spec["roles"], spec["expected"], [spec[k] for k in "AB"]
    extra = coverage["supplemental"]
    spec = extra["contracts"][name]
    expected = "HTTP " + ", ".join(map(str, spec["http"]))
    if spec.get("expected"):
        expected += " / " + spec["expected"]
    return extra["client"], spec["roles"], expected, [extra[k][name] for k in "AB"]


def rows(coverage, ids):
    inventory = coverage["inventory"]
    if inventory.keys() != ids.keys():
        raise ValueError("inventory families differ")
    for family, keys in ids.items():
        group = inventory[family]
        links = dict(group["mappings"])
        contracts = group["contracts"]
        if len(set(keys)) != len(keys) or group["total"] != len(keys):
            raise ValueError(f"{family}: inventory size or uniqueness")
        if len(links) != len(group["mappings"]) or not links.keys() <= contracts.keys() <= set(keys):
            raise ValueError(f"{family}: duplicate, missing or unknown contract")
        if group["unmapped"] != len(keys) - len(links):
            raise ValueError(f"{family}: incorrect unmapped count")
        totals = {k: Counter(dict.fromkeys(("covered", "failed", "skipped", "missing"), 0))
                  for k in "AB"}
        for key in keys:
            # Publication may omit unassigned rows. Never infer a result for a mapped row.
            if key not in links:
                client = roles = expected = name = ""
                entry = {"A": "missing", "B": "missing"}
            else:
                name = links[key]
                client, roles, expected, (a, b) = description(coverage, name)
                if not client or not roles or not expected or "missing" in (a, b):
                    raise ValueError(f"{family}/{key}: incomplete scenario")
                entry = {"A": a, "B": b, "scenario": name}
            if contracts.get(key, entry) != entry:
                raise ValueError(f"{family}/{key}: conflicting verdict or scenario")
            for k, counts in totals.items():
                if entry[k] not in counts:
                    raise ValueError(f"{family}/{key}: unknown verdict")
                counts[entry[k]] += 1
            if isinstance(roles, list):
                roles = ", ".join(roles)
            yield family, key, entry["A"], entry["B"], name, roles, expected, client
        for k, counts in totals.items():
            if dict(counts) != group[k]:
                raise ValueError(f"{family}: incorrect totals in {k}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 tools/e8/contract-report.py REPORT.json")
    fixtures = Path(__file__).resolve().parents[2] / "tests/fixtures/ce-19.6.2"
    try:
        report = json.loads(Path(sys.argv[1]).read_bytes())
        # Validate all groups before writing even the first line.
        results = list(rows(report["coverage"], catalogs(fixtures)))
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(f"Invalid exchange inventory: {error}")
    output = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    output.writerow(["family", "contract", "A", "B", "scenario", "roles", "expected", "client"])
    output.writerows(results)
