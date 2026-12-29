-- Parte 2, Ciclo 9 (ADR-036): só índices, para a contagem de pedidos abertos do comprador e a
-- limpeza oportunista de registros vencidos. Nenhuma tabela ou dado muda.

CREATE INDEX sales_orders_open_buyer_idx
    ON sales_orders (tenant_id, lower(contact_email))
    WHERE status = 'awaiting_payment';

CREATE INDEX sales_orders_open_account_idx
    ON sales_orders (tenant_id, consumer_account_id)
    WHERE status = 'awaiting_payment' AND consumer_account_id IS NOT NULL;

CREATE INDEX sales_carts_expiry_idx ON sales_carts (tenant_id, expires_at);

CREATE INDEX shipping_quotes_expiry_idx ON shipping_quotes (tenant_id, expires_at);

CREATE INDEX consumer_sessions_expiry_idx ON consumer_sessions (tenant_id, expires_at);

CREATE INDEX consumer_password_reset_tokens_expiry_idx
    ON consumer_password_reset_tokens (tenant_id, expires_at);
