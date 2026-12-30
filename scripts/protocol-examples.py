#!/usr/bin/env python3
"""Print the JSON example for every artifact in docs/protocol/artifacts.md.

Each example is real output of the documented command on a fixture,
trimmed: arrays keep only the elements that add a key path not yet seen,
long strings are shortened. `crates/intent-lang-cli/tests/protocol.rs`
checks that the document and the real output have the same key paths.

    python3 scripts/protocol-examples.py [path/to/intent] > /tmp/examples.json
"""
import json, os, subprocess, sys, tempfile

INTENT = sys.argv[1] if len(sys.argv) > 1 else "target/release/intent"
F = "crates/intent-lang-cli/tests/fixtures/protocol"
ACC = "examples/acceptance/transfer.intent"
CONDITIONAL = "examples/acceptance/retention/retention.intent"

# kind -> argv (after `intent --format json`); must match tests/protocol.rs
COMMANDS = {
    "intent.check_report": ["check", f"{F}/program"],
    "intent.symbols": ["symbols", f"{F}/program"],
    "intent.coverage_report": ["coverage", "examples/requirements/access-control.intent"],
    "intent.testspec": ["testspec", ACC],
    "intent.diff": ["diff", f"{F}/diff-old", f"{F}/diff-new"],
    "intent.impact": ["impact", f"{F}/diff-old", f"{F}/diff-new"],
    "intent.explanation": ["explain", "examples/requirements/billing.intent", "Transfer"],
    "intent.trace_report": ["trace", "examples/plc4x/plc4x.intent"],
    "intent.exploration": ["explore", "examples/explore/estop/estop.intent", "--without", "ApplyControl/newer"],
    "intent.error": ["testspec", f"{F}/broken.intent"],
    "intent.binding_check": ["accept", "check", ACC, "--binding", f"{F}/transfer-dead.bind.toml", "--strict"],
}


def paths(v, prefix=""):
    out = set()
    if isinstance(v, dict):
        for k, x in v.items():
            p = f"{prefix}.{k}" if prefix else k
            out.add(p)
            out |= paths(x, p)
    elif isinstance(v, list):
        for x in v:
            out |= paths(x, prefix + "[]")
    return out


def trim(v, prefix=""):
    if isinstance(v, dict):
        return {k: trim(x, f"{prefix}.{k}" if prefix else k) for k, x in v.items()}
    if isinstance(v, list):
        kept, seen = [], set()
        for x in v:
            p = paths(x, prefix + "[]")
            if not kept or not p <= seen:
                kept.append(trim(x, prefix + "[]"))
                seen |= p
        return kept
    if isinstance(v, str) and len(v) > 140:
        return v[:140] + "…"
    return v


def run(argv):
    r = subprocess.run([INTENT, "--format", "json", *argv], capture_output=True, text=True)
    return json.loads(r.stdout)


def main():
    out = {k: run(a) for k, a in COMMANDS.items()}
    with tempfile.TemporaryDirectory() as d:
        subprocess.run([INTENT, "accept", "gen", CONDITIONAL, "--out", d], capture_output=True, check=True)
        trace = os.path.join(d, "trace.json")
        json.dump(out["intent.exploration"], open(trace, "w"))
        out["intent.replay"] = run(["replay", trace, "--out", d])
        out["intent.acceptance_manifest"] = json.load(open(os.path.join(d, "python", "acceptance_manifest.json")))
        out["intent.acceptance_report"] = run(["accept", "run", CONDITIONAL, "--out", d, "--coverage", f"{F}/coverage.json"])
    print(json.dumps({k: trim(v) for k, v in out.items()}, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
