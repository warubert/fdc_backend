-- Refresh tokens rotativos das sessões administrativas (ADR-014).
-- Somente o hash SHA-256 do token é persistido; `used_at` marca o token substituído,
-- cujo reuso revoga a sessão.
CREATE TABLE auth_refresh_tokens (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id UUID NOT NULL REFERENCES auth_sessions(id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    used_at TIMESTAMPTZ
);

CREATE INDEX auth_refresh_tokens_session_idx ON auth_refresh_tokens (session_id);

-- No máximo um token vigente por sessão.
CREATE UNIQUE INDEX auth_refresh_tokens_one_current_per_session_idx
    ON auth_refresh_tokens (session_id)
    WHERE used_at IS NULL;
