# Storage and email

## Storage

Uploads (photos, logos, attachments) go to a local folder or an S3-compatible bucket, set by the [`STORAGE_*` and `S3_*` variables](Configuration).

Storage can also be set by an instance admin in **Settings → Storage**; a variable set in the environment wins and is locked there. Saving tests the storage first and copies the files already uploaded, so switching never loses a logo or photo. For a local S3 to try it: `docker compose --profile s3 up -d silo silo-bucket` (endpoint `http://localhost:9000`, bucket `bento`, keys `bento` / `bento-secret`).

## Email

Email is set by the [`SMTP_*` variables](Configuration), or in **Settings → Email**, the same way as storage: saving signs in to the server first. With email, the
login screen offers **Forgot password?**, which sends a link that works once, for 30 minutes; the answer never says
whether an email has an account. Wrong passwords are limited to 10 per account and 50 per address in 15 minutes, and
reset links to 3 per account in an hour. What lands in someone's inbox and stays unread is also mailed to them, as they
choose in **Settings → Preferences**: each notification, an hourly digest (the default), a daily one, or none; each
email has a one-click unsubscribe. Naming someone with `@`, in a comment or the description of an issue, puts it in their
inbox if they may see the issue, and they follow it from then on. What they snooze (`H` in the inbox), or ask to be
reminded of (`⇧ H` on an issue), is mailed only once its time has come. Without email, an instance admin prints such a link on the server and
hands it over:

```bash
docker compose exec app ./bento reset-password ann@example.com
```
