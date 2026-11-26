# Publication

Use `foundry-meta prepare REMOTE` to inspect the candidate history and OID map. It generates candidate Git objects without moving refs. Resolve stale snapshots, missing remote objects, and shared-ref conflicts before applying the plan.

Use `foundry-meta push REMOTE BRANCH` to send the existing commit. The `--prepare` variant can rewrite private commits locally before sending. Use it when the rewrite is within scope and the history is known to be private. Remote advertisements only show refs visible to the client.

After a remote rejection, the prepared branch and journal can remain local. Retry the same command after resolving the remote cause. If the journal targets a different branch or commit, inspect the refs and index before proceeding.
