# Discovery

Use `foundry-meta search "session validation" --limit 8 --json` to identify candidates. Add `--tag KEY=VALUE`, `--language python`, or `--prefix src/` when relevant. For a bounded response use `foundry-meta context --query "session validation" --budget 2000 --json`. The token estimate is approximate. Add `--bytes` for a separate byte ceiling. If the response has a next cursor, pass it as `--cursor` with the same query and filters.

Search coverage depends on existing snapshots. An empty result is a reason to search the source directly.
