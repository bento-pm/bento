-- A grant is a list of scopes, no longer only `read` or `read write` (#285). `oauth_grants` has them already.

-- What the client asks for. Before, it was not read: the person picked.
ALTER TABLE oauth_requests ADD COLUMN asked TEXT[] NOT NULL DEFAULT '{read,write}';
-- What the person gave, once allowed.
ALTER TABLE oauth_requests ADD COLUMN scopes TEXT[];
UPDATE oauth_requests SET scopes = CASE WHEN writes THEN '{read,write}'::text[] ELSE '{read}' END WHERE writes IS NOT NULL;
ALTER TABLE oauth_requests DROP COLUMN writes;
