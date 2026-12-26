-- The language of someone's app and emails, by id (#250). NULL follows their system.
ALTER TABLE users ADD COLUMN language TEXT;
-- A sign-up's emails, and then its account, speak the language it was made in.
ALTER TABLE sign_ups ADD COLUMN language TEXT;
