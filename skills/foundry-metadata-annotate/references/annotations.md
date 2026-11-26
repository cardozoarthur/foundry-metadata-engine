# Descriptions and contracts

Read `foundry-meta get PATH --fields content_sha256,status`, then pass the observed staged digest to `foundry-meta annotate PATH --expected-sha256 SHA --value VALUE`. For a contract, add `--symbol NAME` and pass a JSON object as the value. For an inference, provide `--inferred-by VERSION --confidence NUMBER` between 0 and 1.

A stale record retains its previous digest. If that prevents an authorized clear, obtain the current digest from the staged blob by hashing the unmodified bytes of `git cat-file blob :PATH`. Use a binary-safe pipe or Git object reader. Clear the obsolete field with `annotate PATH --expected-sha256 SHA --clear`, adding `--symbol NAME` for a contract. Run `refresh PATH` after the obsolete semantic fields have been cleared. If the digest changes during the operation, reread the staged source and reassess the annotation.
