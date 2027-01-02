#!/usr/bin/env python3
"""
Resumable, strictly idempotent flomo ZIP exporter -> Murmur API importer.

Usage:
  # 1. Dry-run to inspect parsed memo count, date range, images, and skipped items:
  python3 tools/import-flomo.py /Users/emile/Downloads/flomo@emile-20270102.zip --dry-run

  # 2. Test-import the oldest 3 memos first:
  MURMUR_TOKEN="<bearer-access-token>" python3 tools/import-flomo.py \\
      /Users/emile/Downloads/flomo@emile-20270102.zip --limit 3

  # 3. Import all memos (safe to re-run; deterministic Idempotency-Key + local state cache):
  MURMUR_TOKEN="<bearer-access-token>" python3 tools/import-flomo.py \\
      /Users/emile/Downloads/flomo@emile-20270102.zip
"""

from __future__ import annotations

import argparse
import hashlib
import json
import mimetypes
import os
import re
import sys
import time
import urllib.error
import urllib.request
import uuid
import zipfile
from dataclasses import dataclass
from datetime import datetime
from html.parser import HTMLParser
from pathlib import Path
from typing import Dict, List, Optional, Tuple

IMAGE_EXTS = {".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic"}
MAX_IMAGES_PER_FRAGMENT = 9


@dataclass
class FlomoMemo:
    raw_time: str
    iso_time: str
    text: str
    image_entries: List[str]
    skipped_files: List[str]
    idempotency_key: str


class FlomoHtmlParser(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.raw_memos: List[Dict[str, object]] = []
        self._in_memo = False
        self._memo_depth = 0
        self._section: Optional[str] = None
        self._sec_depth = 0
        self._cur: Optional[Dict[str, object]] = None
        self._parts: List[str] = []
        self._list_stack: List[Tuple[str, int]] = []

    def handle_starttag(self, tag: str, attrs: List[Tuple[str, Optional[str]]]) -> None:
        attr_map = dict(attrs)
        cls = (attr_map.get("class") or "").strip()
        if tag == "div" and cls == "memo":
            self._in_memo = True
            self._memo_depth = 1
            self._cur = {"time": "", "text": "", "files": []}
            return
        if not self._in_memo:
            return
        if tag == "div":
            self._memo_depth += 1
            if self._section is None and cls in ("time", "content", "files"):
                self._section = cls
                self._sec_depth = 1
                self._parts = []
                self._list_stack = []
                return
            if self._section is not None:
                self._sec_depth += 1
        if self._section == "content":
            if tag == "br":
                self._parts.append("\n")
            elif tag == "ul":
                self._list_stack.append(("ul", 0))
            elif tag == "ol":
                self._list_stack.append(("ol", 0))
            elif tag == "li":
                if self._parts and not self._parts[-1].endswith("\n"):
                    self._parts.append("\n")
                indent = "  " * max(0, len(self._list_stack) - 1)
                if self._list_stack and self._list_stack[-1][0] == "ol":
                    kind, n = self._list_stack[-1]
                    self._list_stack[-1] = (kind, n + 1)
                    self._parts.append(f"{indent}{n + 1}. ")
                else:
                    self._parts.append(f"{indent}- ")
            elif tag == "p":
                if self._parts and not self._parts[-1].endswith("\n"):
                    self._parts.append("\n")
        elif self._section == "files" and tag in ("img", "audio", "source"):
            src = (attr_map.get("src") or "").strip()
            if src and self._cur is not None:
                files = self._cur["files"]
                assert isinstance(files, list)
                files.append(src)

    def handle_endtag(self, tag: str) -> None:
        if not self._in_memo:
            return
        if self._section == "content":
            if tag in ("p", "li"):
                self._parts.append("\n")
            elif tag in ("ul", "ol") and self._list_stack:
                self._list_stack.pop()
        if tag == "div":
            if self._section is not None:
                self._sec_depth -= 1
                if self._sec_depth == 0 and self._cur is not None:
                    if self._section == "time":
                        self._cur["time"] = "".join(self._parts).strip()
                    elif self._section == "content":
                        raw = "".join(self._parts)
                        raw = re.sub(r"\n{3,}", "\n\n", raw).strip()
                        self._cur["text"] = raw
                    self._section = None
            self._memo_depth -= 1
            if self._memo_depth == 0 and self._cur is not None:
                self.raw_memos.append(self._cur)
                self._cur = None
                self._in_memo = False

    def handle_data(self, data: str) -> None:
        if self._section in ("time", "content"):
            self._parts.append(data)


def deterministic_uuidv4(seed: str) -> str:
    """Derive a canonical RFC 4122 version-4 UUID string from a deterministic SHA-256 seed."""
    digest = bytearray(hashlib.sha256(seed.encode("utf-8")).digest()[:16])
    digest[6] = (digest[6] & 0x0F) | 0x40  # version 4
    digest[8] = (digest[8] & 0x3F) | 0x80  # RFC 4122 variant
    return str(uuid.UUID(bytes=bytes(digest)))


def to_rfc3339(raw_time: str, tz_offset: str) -> str:
    dt = datetime.strptime(raw_time.strip(), "%Y-%m-%d %H:%M:%S")
    return dt.strftime("%Y-%m-%dT%H:%M:%S") + tz_offset


def parse_flomo_zip(zip_path: Path, tz_offset: str) -> Tuple[List[FlomoMemo], int, List[str]]:
    with zipfile.ZipFile(zip_path, "r") as zf:
        names = set(zf.namelist())
        html_files = [n for n in zf.namelist() if n.lower().endswith(".html")]
        if not html_files:
            raise RuntimeError(f"No .html export file found inside {zip_path}")
        html_name = html_files[0]
        prefix = os.path.dirname(html_name)
        parser = FlomoHtmlParser()
        parser.feed(zf.read(html_name).decode("utf-8"))

    memos: List[FlomoMemo] = []
    empty_skipped = 0
    all_skipped_files: List[str] = []

    for idx, item in enumerate(parser.raw_memos):
        raw_time = str(item["time"])
        text = str(item["text"])
        raw_files = list(item["files"])  # type: ignore[arg-type]

        images: List[str] = []
        skipped: List[str] = []
        for rel in raw_files:
            full = f"{prefix}/{rel}" if prefix else rel
            if full not in names:
                skipped.append(f"missing:{rel}")
                continue
            ext = os.path.splitext(rel)[1].lower()
            if ext in IMAGE_EXTS:
                if len(images) < MAX_IMAGES_PER_FRAGMENT:
                    images.append(full)
                else:
                    skipped.append(f"overflow:{rel}")
            else:
                skipped.append(rel)

        all_skipped_files.extend(skipped)
        if not text and not images:
            empty_skipped += 1
            continue

        iso_time = to_rfc3339(raw_time, tz_offset)
        seed = f"flomo-import-v1|{iso_time}|{text}|{'|'.join(images)}"
        # Disambiguate rare identical-timestamp identical-text duplicates deterministically
        key = deterministic_uuidv4(seed)
        if any(m.idempotency_key == key for m in memos):
            key = deterministic_uuidv4(f"{seed}|dup:{idx}")

        memos.append(
            FlomoMemo(
                raw_time=raw_time,
                iso_time=iso_time,
                text=text,
                image_entries=images,
                skipped_files=skipped,
                idempotency_key=key,
            )
        )

    # Import oldest -> newest so timeline & background enrichment follow natural chronology
    memos.sort(key=lambda m: (m.iso_time, m.idempotency_key))
    return memos, empty_skipped, all_skipped_files


def encode_multipart_file(field_name: str, filename: str, content_type: str, data: bytes) -> Tuple[bytes, str]:
    boundary = f"----MurmurFlomoImport{uuid.uuid4().hex}"
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="{field_name}"; filename="{filename}"\r\n'
        f"Content-Type: {content_type}\r\n\r\n"
    ).encode("utf-8") + data + f"\r\n--{boundary}--\r\n".encode("utf-8")
    return body, f"multipart/form-data; boundary={boundary}"


def http_request_with_retry(
    url: str,
    method: str,
    headers: Dict[str, str],
    body: bytes,
    timeout: float = 30.0,
    max_attempts: int = 4,
) -> Tuple[int, Dict[str, str], bytes]:
    for attempt in range(1, max_attempts + 1):
        req = urllib.request.Request(url, data=body, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                resp_headers = {k.lower(): v for k, v in resp.headers.items()}
                return resp.status, resp_headers, resp.read()
        except urllib.error.HTTPError as err:
            raw = err.read()
            if err.code in (429, 500, 502, 503, 504) and attempt < max_attempts:
                wait = min(8.0, 1.5 * attempt)
                time.sleep(wait)
                continue
            return err.code, {k.lower(): v for k, v in err.headers.items()}, raw
        except (urllib.error.URLError, TimeoutError) as err:
            if attempt < max_attempts:
                time.sleep(min(8.0, 1.5 * attempt))
                continue
            raise RuntimeError(f"Network error calling {url}: {err}") from err
    raise RuntimeError(f"Exhausted retries calling {url}")


def upload_image(api_origin: str, token: str, filename: str, data: bytes) -> str:
    content_type = mimetypes.guess_type(filename)[0] or "application/octet-stream"
    body, mp_ct = encode_multipart_file("file", os.path.basename(filename), content_type, data)
    status, _, raw = http_request_with_retry(
        f"{api_origin.rstrip('/')}/api/v1/media/images",
        "POST",
        {
            "Authorization": f"Bearer {token}",
            "Content-Type": mp_ct,
        },
        body,
        timeout=60.0,
    )
    if status not in (200, 201):
        raise RuntimeError(f"Image upload failed ({status}): {raw.decode('utf-8', 'replace')}")
    parsed = json.loads(raw.decode("utf-8"))
    media_id = parsed.get("id")
    if not isinstance(media_id, str) or not media_id:
        raise RuntimeError(f"Unexpected image upload response: {parsed}")
    return media_id


def create_fragment(api_origin: str, token: str, memo: FlomoMemo, media_ids: List[str]) -> Tuple[bool, str]:
    payload: Dict[str, object] = {
        "content": memo.text,
        "input_type": "image" if (not memo.text and media_ids) else "text",
        "created_at": memo.iso_time,
    }
    if media_ids:
        payload["media_ids"] = media_ids
    body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    status, headers, raw = http_request_with_retry(
        f"{api_origin.rstrip('/')}/api/v1/fragments",
        "POST",
        {
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Idempotency-Key": memo.idempotency_key,
        },
        body,
    )
    if status not in (200, 201):
        raise RuntimeError(
            f"Create fragment failed ({status}) for {memo.raw_time}: {raw.decode('utf-8', 'replace')}"
        )
    parsed = json.loads(raw.decode("utf-8"))
    replayed = headers.get("idempotency-replayed", "").lower() == "true"
    return replayed, str(parsed.get("id", memo.idempotency_key))


def main() -> int:
    ap = argparse.ArgumentParser(description="Import flomo ZIP export into Murmur.")
    ap.add_argument("zip_path", type=Path, help="Path to flomo export .zip file")
    ap.add_argument(
        "--api-origin",
        default=os.environ.get("MURMUR_API_ORIGIN", "https://murmur.seek4deer.com"),
        help="Murmur API origin (default: https://murmur.seek4deer.com)",
    )
    ap.add_argument(
        "--token",
        default=os.environ.get("MURMUR_TOKEN", ""),
        help="Bearer access token (or set MURMUR_TOKEN env var)",
    )
    ap.add_argument("--tz-offset", default="+08:00", help="Timezone offset for flomo timestamps (default: +08:00)")
    ap.add_argument("--dry-run", action="store_true", help="Parse and summarize without making API calls")
    ap.add_argument("--offset", type=int, default=0, help="Skip the first N chronological memos")
    ap.add_argument("--limit", type=int, default=0, help="Import at most N memos (0 = all)")
    ap.add_argument("--delay", type=float, default=0.12, help="Seconds to pause between requests (default: 0.12)")
    ap.add_argument(
        "--state-file",
        type=Path,
        default=None,
        help="Optional local JSON state file to skip already-imported memos without re-uploading images",
    )
    args = ap.parse_args()

    if not args.zip_path.is_file():
        print(f"Error: file not found: {args.zip_path}", file=sys.stderr)
        return 2

    memos, empty_skipped, skipped_files = parse_flomo_zip(args.zip_path, args.tz_offset)
    total_images = sum(len(m.image_entries) for m in memos)
    image_only = sum(1 for m in memos if not m.text and m.image_entries)

    print(f"Parsed flomo export: {args.zip_path.name}")
    print(f"  Importable memos : {len(memos)} (image-only: {image_only}, skipped empty: {empty_skipped})")
    print(f"  Images to upload : {total_images} (skipped non-image/overflow: {len(skipped_files)})")
    if memos:
        print(f"  Date span        : {memos[0].iso_time} -> {memos[-1].iso_time}")
    if skipped_files:
        print(f"  Skipped files    : {skipped_files}")

    selected = memos[args.offset :]
    if args.limit > 0:
        selected = selected[: args.limit]

    if args.dry_run:
        print(f"\n[DRY-RUN] Would import {len(selected)} memos into {args.api_origin}")
        return 0

    if not args.token.strip():
        print("Error: missing bearer token. Pass --token or set MURMUR_TOKEN.", file=sys.stderr)
        return 2

    state_path = args.state_file or args.zip_path.with_suffix(".murmur-import-state.json")
    done_keys: Dict[str, str] = {}
    if state_path.is_file():
        try:
            done_keys = json.loads(state_path.read_text(encoding="utf-8"))
        except Exception:
            done_keys = {}

    imported = 0
    replayed = 0
    skipped_cached = 0
    uploaded_imgs = 0

    with zipfile.ZipFile(args.zip_path, "r") as zf:
        for i, memo in enumerate(selected, start=1):
            if memo.idempotency_key in done_keys:
                skipped_cached += 1
                continue

            media_ids: List[str] = []
            for entry in memo.image_entries:
                img_bytes = zf.read(entry)
                mid = upload_image(args.api_origin, args.token.strip(), entry, img_bytes)
                media_ids.append(mid)
                uploaded_imgs += 1

            was_replayed, frag_id = create_fragment(args.api_origin, args.token.strip(), memo, media_ids)
            done_keys[memo.idempotency_key] = frag_id
            state_path.write_text(json.dumps(done_keys, indent=2), encoding="utf-8")

            if was_replayed:
                replayed += 1
            else:
                imported += 1

            if (imported + replayed) % 25 == 0 or i == len(selected):
                print(
                    f"[{i}/{len(selected)}] imported={imported} replayed={replayed} "
                    f"cached={skipped_cached} images={uploaded_imgs} latest={memo.raw_time}",
                    flush=True,
                )
            if args.delay > 0 and i < len(selected):
                time.sleep(args.delay)

    print(
        f"\nDone! imported={imported}, replayed={replayed}, skipped_cached={skipped_cached}, "
        f"uploaded_images={uploaded_imgs}"
    )
    print(f"Resume state saved to: {state_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
