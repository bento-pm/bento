# Back up and restore an instance

An instance keeps two things: the Postgres database, and the uploaded files (photos, logos, attachments), on the
`fs` volume or in the S3 bucket. Save both, and save them together. Keep `server.instance_key` with them: without
it, the webhooks of the restored database cannot be sent, and the codes of two-factor authentication do not work.

`scripts/backup-e2e` (`task test:backup`, run by CI) does all of this on a test instance: an issue and its
attachment, backed up, wiped, restored, then read back.

## Back up

The database first, then the files. A file uploaded in between is only one file too many. The other way round, an
attachment saved in between would be in the database without its file.

With docker-compose (`-T`: no terminal, so the output is the file):

```bash
docker compose exec -T db pg_dump -U bento -Fc bento > bento.dump
docker compose exec -T app tar -C /data/uploads -cf - . > uploads.tar
```

Dump as the user of `DATABASE_URL`, who owns the tables. Any other user is held by the policies that
[keep workspaces apart](Install#the-database-user): `pg_dump` then stops with an error, unless that user is a superuser or
has `BYPASSRLS`.

The dump holds what `bento-discord` keeps too, in its schema `discord` ([ADR-0033](https://github.com/bento-pm/bento/blob/main/docs/adr/0033-a-service-beside-bento-keeps-its-state-in-a-schema-of-its-own.md)); its members' tokens there are
sealed with its `database.key`, which is backed up with its other secrets.

With S3, copy the bucket with any S3 tool instead of the `tar`, such as
`aws s3 sync s3://bento ./uploads` (add `--endpoint-url` for something other than AWS).

The server may run during the backup. If an issue is purged from the trash between the two steps, its files are
deleted before they are copied: that issue is lost from the backup either way, but its attachments would show as
missing. For a backup with no such gap, stop the server first with `docker compose stop app` and run the `tar` with
`docker compose run --rm --no-deps -T app` instead of `exec -T app`.

## Restore

Stop the server, put the database back, then the files, then move the change log forward:

```bash
docker compose stop app
docker compose exec -T db dropdb -U bento bento
docker compose exec -T db createdb -U bento bento
docker compose exec -T db pg_restore -U bento -d bento --no-owner --no-privileges < bento.dump
docker compose run --rm --no-deps -T app sh -c 'rm -rf /data/uploads/* && tar -C /data/uploads -xf -' < uploads.tar
docker compose exec -T db psql -U bento -c "UPDATE workspaces SET change_seq = change_seq + 1000000"
docker compose start app
```

`--no-privileges`: the dump names the role `bento_tenant`, which another Postgres does not have. Bento makes it and gives
it its rights at start. If the logs then say `Row-Level Security is off`, its user may not make roles there: run
[the two lines](Install#the-database-user) and restart.

With S3, sync the copy back into the bucket instead of the `tar` (`aws s3 sync ./uploads s3://bento`).

With the Helm chart, the same steps: `kubectl scale deploy/bento --replicas 0` instead of `stop`, `pg_dump` and
`pg_restore` against your Postgres, and the `tar` in a pod that mounts the chart's volume.

Restore into the same version of Bento, or a newer one: a newer server applies its migrations at start. An older one
refuses a database migrated past it.

## Open clients after a restore

Every open client, in a browser, on the desktop or on a phone, holds the number of the last change it saw in its
workspace, and asks for what came after it (see `bento-postgres/src/log.rs`). The restored database counts from the
number of the backup, which may be lower: a client that saw changes made after the backup holds a number from the
future.

The server tells such a client to load its workspace again, but only while the log is behind its number. Once new
changes pass it, the same numbers mean other changes, and the client would skip some of them. The `UPDATE` above
moves every workspace's counter a million changes ahead: every client is then behind a gap, and loads its workspace
again the next time it connects.

What was done after the backup is gone: the changes, the people who signed up or were invited, the sessions signed in
since (they sign in again), the API keys made since. Webhook deliveries that were waiting at the time of the backup
are sent again, so a receiver may get one twice.
