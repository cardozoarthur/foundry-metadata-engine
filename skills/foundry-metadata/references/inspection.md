# Inspecting records

- Read selected fields with `foundry-meta get PATH --fields content_sha256,description,contracts,status`.
- Locate declarations with `foundry-meta symbol PATH --name NAME`. Add `--snippet` when an excerpt is needed.
- Read a recorded contract with `foundry-meta contract PATH --symbol NAME`. A fresh record matches the selected blob. Verify behavior in the code or tests before relying on a recorded contract.
- Use `foundry-meta history PATH --rev COMMIT` to inspect historical metadata. The same revision can be passed to `get`, `symbol`, and `contract`.
