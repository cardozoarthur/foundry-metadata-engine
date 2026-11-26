# Snapshots and hooks

Run `foundry-meta init` to enable local drafts. Stage the intended source with Git, then run `foundry-meta refresh PATH` or `foundry-meta scan` to extract staged syntax. Run `foundry-meta sync` to add draft snapshots to the index. Check the cached diff before any requested commit.

Run `foundry-meta hydrate` to project changes since the last hydrated HEAD. Use `foundry-meta reconcile PATH` to recheck a particular working file at the same HEAD and `foundry-meta doctor` to inspect the environment.

Use `foundry-meta hooks install` for opt-in hook setup. Where hooks are already managed, integrate with the existing manager. Preserve argument and stdin forwarding when chaining pre-push commands.
