-- Instance-wide settings edited by admins (Settings → Storage). Environment variables win over these.
CREATE TABLE instance_settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Profile photo: object key in the file storage and its sniffed type.
ALTER TABLE users ADD COLUMN avatar_key TEXT, ADD COLUMN avatar_type TEXT;
