-- In bento-discord's own schema (ADR-0033): which team goes to which channel, the OAuth client it registered with
-- Bento, and the Discord accounts linked to Bento members, with their tokens sealed.
CREATE TABLE subscriptions (
    team text PRIMARY KEY,
    channel text NOT NULL
);
CREATE INDEX subscriptions_channel ON subscriptions (channel);

CREATE TABLE client (
    one boolean PRIMARY KEY DEFAULT true CHECK (one),
    client_id text NOT NULL,
    redirect_uri text NOT NULL
);

CREATE TABLE members (
    discord_user text PRIMARY KEY,
    name text NOT NULL,
    tokens bytea NOT NULL
);
