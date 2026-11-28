# zerohead-memory

A synchronous, git-backed company memory store. `MemoryRepo::open` initializes `<company>/memory` as a `main` git repository, creates `memory-index.sqlite` for rebuildable FTS5 search, and stores pending JSON proposals in `memory-pending/`. Markdown pages live only in `decisions/`, `skills/`, `knowledge/`, and `handoffs/`.

Use `read` and `list` to inspect pages; `write`, `delete`, `undo`, and proposal approval create commits. `changes` and `change_diff` expose history. `search` and `summary_for` use the SQLite index, which `reindex` can rebuild. External edits are captured by `sync_external` (also called by `open`). Callers should run this synchronous API on blocking threads. A repository instance serializes its operations with a mutex.

## Limits

A local process that swaps a directory inside the memory folder for a symlink at exactly the right moment could still redirect a write; anything able to do that already has the user's full file access, so this crate does not defend against it.
