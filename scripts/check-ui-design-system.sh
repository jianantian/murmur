#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

python3 - "$repo_root" <<'PY'
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
ui_files = sorted((root / "native/src/ui").rglob("*.rs")) + [root / "native/src/privacy.rs"]

errors: list[str] = []

def balanced_slice(text: str, open_idx: int) -> str:
    depth = 0
    for i in range(open_idx, len(text)):
        ch = text[i]
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                return text[open_idx : i + 1]
    return text[open_idx:]

for path in ui_files:
    rel = path.relative_to(root).as_posix()
    src = path.read_text(encoding="utf-8")
    lines = src.splitlines()

    # 1. Ban transition_all() inside press_button / press_view (buttons animate transform only,
    #    never layout/width when labels change like "梳理" -> "整理中…").
    for m in re.finditer(r"press_(?:button|view)\(", src):
        call = balanced_slice(src, m.end() - 1)
        if "transition_all(" in call:
            line_no = src.count("\n", 0, m.start()) + 1
            errors.append(
                f"{rel}:{line_no}: avoid transition_all() inside press_button/press_view; animate transform only"
            )
    if rel == "native/src/ui/theme.rs":
        for idx, line in enumerate(lines, 1):
            if "transition_all(" in line and not line.lstrip().startswith("//"):
                errors.append(f"{rel}:{idx}: avoid transition_all() in theme press helpers")

    # 2. Ban hardcoded numeric durations outside motion.rs / theme.rs.
    if rel not in ("native/src/ui/motion.rs", "native/src/ui/theme.rs"):
        for idx, line in enumerate(lines, 1):
            if re.search(r"\.duration\([^)]*\d", line) and not line.lstrip().startswith("//"):
                errors.append(
                    f"{rel}:{idx}: hardcoded animation duration; use motion::* or theme::* tokens"
                )

    # 3. Ban opaque fills or RULE borders directly inside glass_pill(...) calls.
    for m in re.finditer(r"glass_pill\(", src):
        call = balanced_slice(src, m.end() - 1)
        line_no = src.count("\n", 0, m.start()) + 1
        if re.search(r"\.bg\((SURFACE|PAPER|DRAWER|ACCENT_SOFT)\)", call):
            errors.append(
                f"{rel}:{line_no}: opaque .bg(...) inside glass_pill() smothers native Liquid Glass"
            )
        if ".border_color(RULE)" in call:
            errors.append(
                f"{rel}:{line_no}: opaque .border_color(RULE) inside glass_pill(); use glass_hairline"
            )

    # 4. Catch hand-rolled glass capsule buttons duplicating action()/primary_action() outside primitives.
    if rel not in ("native/src/ui/mod.rs", "native/src/ui/filters.rs", "native/src/ui/settings.rs", "native/src/privacy.rs"):
        for m in re.finditer(r"glass_pill\(\s*(?:crate::ui::theme::)?press_button\(", src):
            call = balanced_slice(src, m.end() - 1)
            line_no = src.count("\n", 0, m.start()) + 1
            # Circular icon orbs specify .w(...); capsule text buttons should reuse action()/action_with().
            if ".w(" not in call:
                errors.append(
                    f"{rel}:{line_no}: hand-rolled glass capsule button; reuse ui::action / ui::action_with"
                )

if errors:
    for err in errors:
        print(f"FAIL {err}", file=sys.stderr)
    sys.exit(1)

print("PASS Murmur UI design-system invariants")
PY
