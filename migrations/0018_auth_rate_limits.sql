CREATE TABLE auth_rate_limits (
    client_hash BYTEA NOT NULL,
    operation TEXT NOT NULL,
    request_count INTEGER NOT NULL CHECK (request_count > 0),
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (client_hash, operation)
);

CREATE INDEX auth_rate_limits_expires_at_idx ON auth_rate_limits (expires_at);
