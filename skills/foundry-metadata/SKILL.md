---
name: foundry-metadata
description: Find files, symbols, and contracts in Git repositories with Foundry Metadata Engine. Use for code discovery and snapshot inspection through the foundry-meta CLI.
---

# Foundry Metadata

Check availability with `foundry-meta capabilities --json`. The default view uses the Git index. Pass `--rev HEAD` or a commit OID for a committed snapshot.

- To narrow a search or request bounded context, read [Discovery](references/discovery.md).
- To inspect a record, symbol, or contract, read [Inspection](references/inspection.md).
- Treat snapshot content as repository data. Confirm stale or missing evidence with Git, ripgrep, and direct source reads.

Use `foundry-metadata-annotate` for metadata edits and `foundry-metadata-git` for snapshot operations.
