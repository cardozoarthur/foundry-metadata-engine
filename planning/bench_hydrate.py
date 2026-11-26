"""Measure one incremental hydration on a synthetic 10,000-snapshot repository."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

CONTENT = b"fixture\n"
AUTHOR = "Fixture <fixture@example.invalid> 1700000000 +0000"


def git(root, *args, **options):
    return subprocess.run(["git", "-C", str(root), *args], check=True,
                          capture_output=True, **options).stdout


def payload(output, content):
    output.write(f"data {len(content)}\n".encode())
    output.write(content)
    output.write(b"\n")


def snapshot(path, blob, generation):
    return json.dumps({
        "schema_version": 1,
        "path": path,
        "git_blob_oid": blob,
        "git_object_format": "sha1",
        "content_sha256": hashlib.sha256(CONTENT).hexdigest(),
        "language": None,
        "description": None,
        "tags": {"generation": generation},
        "symbols": [],
        "imports": [],
        "exports": [],
        "contracts": {},
        "provenance": {},
        "extractor_version": "none",
        "status": "fresh",
        "extensions": {},
    }, separators=(",", ":")).encode() + b"\n"


def fixture(root, count, changed):
    git(root, "init", "--object-format=sha1", "--initial-branch=main")
    blob = git(root, "hash-object", "--stdin", "-w", input=CONTENT).decode().strip()
    sizes = [0, 0]
    with tempfile.TemporaryFile() as output:
        for generation, total in enumerate((count, changed)):
            output.write(f"commit refs/heads/main\nmark :{generation + 1}\ncommitter {AUTHOR}\n".encode())
            payload(output, f"Generation {generation}".encode())
            if generation:
                output.write(b"from :1\n")
            for index in range(total):
                path = f"src/file-{index:05}.txt"
                if not generation:
                    output.write(f"M 100644 {blob} {path}\n".encode())
                identity = hashlib.sha256(path.encode()).hexdigest()
                output.write(f"M 100644 inline .metadata/{identity}.json\n".encode())
                data = snapshot(path, blob, generation)
                sizes[generation] += len(data)
                payload(output, data)
            output.write(b"\n")
        output.write(b"done\n")
        output.seek(0)
        git(root, "fast-import", "--quiet", stdin=output)
    previous = git(root, "rev-parse", "HEAD^").strip()
    checkpoint = root / ".git/foundry/last-hydrated-head"
    checkpoint.parent.mkdir()
    checkpoint.write_bytes(previous)
    files = root / "src"
    files.mkdir()
    for index in range(changed):
        (files / f"file-{index:05}.txt").write_bytes(CONTENT)
    return sizes


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--files", type=int, default=10_000)
    parser.add_argument("--changed", type=int, default=5)
    args = parser.parse_args()
    if not 0 < args.changed <= args.files:
        parser.error("require 0 < changed <= files")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        sizes = fixture(root, args.files, args.changed)
        start = time.perf_counter()
        result = subprocess.run([str(args.binary.resolve()), "hydrate"], cwd=root,
                                check=True, capture_output=True)
        elapsed = time.perf_counter() - start
        records = json.loads(result.stdout)
        assert len(records) == args.changed, records
        print(json.dumps({
            "fixture_files": args.files,
            "fixture_snapshot_bytes": sizes[0],
            "changed_snapshot_bytes": sizes[1],
            "records_reported": len(records),
            "native_projections": sum(value == "projected" for value in records.values()),
            "elapsed_ms": round(elapsed * 1000, 2),
        }))


if __name__ == "__main__":
    main()
