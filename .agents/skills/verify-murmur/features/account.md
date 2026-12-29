# Guest prompts and sign-out

## Sub-features

Reach login and clear private records on sign-out.

## How to get to it (user POV)

Choose 菜单 then 脉络 as a guest. Press 去登录. In the signed-in fixture open a source, return to 用户菜单, choose 退出登录 and reopen 脉络.

## Driving it with NSH Headless

```bash
cargo test --locked --manifest-path native/Cargo.toml --test spines a_guest_is_asked_to_log_in -- --exact
cargo test --locked --manifest-path native/Cargo.toml --test spines signing_out_drops_what_the_account_left_on_screen -- --exact
```

Login opens settings. After logout the old title and source are absent and the spine request count is unchanged.

## Gotchas

The signed-in fixture supplies an account. These tests do not authenticate with a live provider.
