-- Whether whoever holds the account showed that its email is theirs: by a link sent to it, or by a provider. An
-- invitation's link is also given to who invites, so it shows nothing. Of the accounts there are, only those a provider
-- signed in already are known to be.
ALTER TABLE users ADD COLUMN email_confirmed BOOLEAN NOT NULL DEFAULT FALSE;
UPDATE users u SET email_confirmed = TRUE
    WHERE EXISTS (SELECT 1 FROM linked_identities l WHERE l.user_id = u.id);

-- The password is chosen by who opens the link, no longer by who asked for it.
ALTER TABLE sign_ups DROP COLUMN password_hash;
