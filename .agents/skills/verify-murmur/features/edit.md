# Edit and delete

## Sub-features

Edit a synced note, change spine participation and check automatic deletion retries.

## How to get to it (user POV)

Open 菜单, choose 立即同步 and open 河边有一只白鹭. Edit, save and open 更多操作. Toggle participation twice. Long press the card to delete.

## Driving it with NSH Headless

```bash
cargo test --locked --manifest-path native/Cargo.toml --test library record_metadata_participation_and_confirmed_deletion -- --exact
cargo test --locked --manifest-path native/Cargo.toml --test library edit_conflict_keeps_both_versions_until_choice -- --exact
```

Check the changed title and participation actions. Cancel leaves the note intact. Confirmation hides the note immediately. A transient failure retries automatically. Check the server acknowledgement and SQLite removal even when the empty screen no longer changes.

On a concurrent edit, check that both texts remain visible after reopening. Exercise each choice and confirm that only the selected text remains.

## Gotchas

Wait for the action button to be enabled. The timeline loading label cannot prove detail requests finished.
