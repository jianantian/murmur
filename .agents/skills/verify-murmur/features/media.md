# Image lifetime

## Sub-features

Preserve an image on rollback and reclaim it after deletion.

## How to get to it (user POV)

Upload a PNG through POST /api/v1/media/images, attach its ID with POST /api/v1/fragments and delete the note.

## Driving it with Axum

```bash
scripts/verify-murmur.sh full
```

Require tests::media_cleanup::cleanup_follows_commit_and_retries_failed_deletes to pass. A forced rollback keeps the image readable. A failed object deletion is retried. A rejected upload metadata insert leaves no object after cleanup.

## Gotchas

The test advances the retry deadline and runs cleanup directly. It does not measure worker scheduling or contact COS.
