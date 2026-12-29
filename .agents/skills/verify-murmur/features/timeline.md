# Guest timeline

## Sub-features

Save, search and recover notes after restart.

## How to get to it (user POV)

Open 写一条记录. Save 午后去散步🌿 with 保存记录 and 记得带书 with Mod+Enter. Search for 散步, then cancel.

## Driving it with NSH Headless

```bash
cargo test --locked --manifest-path native/Cargo.toml --test startup save_search_and_reopen_guest_timeline -- --exact
```

Only the walk matches. Cancel restores the book note. Both reappear after reopening the same SQLite directory.

## Gotchas

Whitespace alone must leave the empty state visible.
