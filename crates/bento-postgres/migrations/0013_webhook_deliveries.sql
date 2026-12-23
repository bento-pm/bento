-- Webhooks (#45).

-- Each event sent to each webhook, queued by the transaction that writes the event (ADR-0010).
CREATE TABLE webhook_deliveries (
    id               UUID PRIMARY KEY,
    webhook_id       UUID NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    event_id         UUID NOT NULL,
    event_name       TEXT NOT NULL,
    -- What is sent, as it was when the event happened.
    body             JSONB NOT NULL,
    status           TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'delivered', 'failed')),
    attempts         SMALLINT NOT NULL DEFAULT 0,
    -- For a pending one: when to try, or when the server that took it lets it go.
    next_attempt_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_attempt_at  TIMESTAMPTZ,
    response_status  SMALLINT,
    error            TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX webhook_deliveries_due ON webhook_deliveries(next_attempt_at) WHERE status = 'pending';
CREATE INDEX webhook_deliveries_webhook_id ON webhook_deliveries(webhook_id, created_at);
