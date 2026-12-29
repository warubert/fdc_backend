# Data Model — Ciclo 9

Nenhuma tabela ou coluna nova. `migrations/0045_storefront_hardening_indexes.sql` cria apenas índices.

## Índices

| Índice | Tabela (dono) | Definição | Uso |
|---|---|---|---|
| `sales_orders_open_buyer_idx` | `sales_orders` (Sales) | `(tenant_id, lower(contact_email))` onde `status = 'awaiting_payment'` | pedidos abertos por e-mail |
| `sales_orders_open_account_idx` | `sales_orders` (Sales) | `(tenant_id, consumer_account_id)` onde `status = 'awaiting_payment'` e a conta não é nula | pedidos abertos por conta |
| `sales_carts_expiry_idx` | `sales_carts` (Sales) | `(tenant_id, expires_at)` | limpeza |
| `shipping_quotes_expiry_idx` | `shipping_quotes` (Shipping) | `(tenant_id, expires_at)` | limpeza |
| `consumer_sessions_expiry_idx` | `consumer_sessions` (Consumers) | `(tenant_id, expires_at)` | limpeza |
| `consumer_password_reset_tokens_expiry_idx` | `consumer_password_reset_tokens` (Consumers) | `(tenant_id, expires_at)` | limpeza |

## Regras

**Pedidos abertos do comprador** (calculado, não armazenado): pedidos da loja com `status = 'awaiting_payment'` e `expires_at` maior que o instante do checkout, com o mesmo e-mail de contato sem diferenciar maiúsculas ou a mesma conta. Com 5, o próximo é recusado.

**Limpeza**: só registros da loja do pedido em curso.

| Registro | Apagável quando | Lote |
|---|---|---|
| Carrinho (com itens e cotações, em cascata) | venceu há mais de 1 dia | 20 |
| Cotação (com opções) | venceu há mais de 7 dias | 20 |
| Sessão do consumidor, revogada ou não | venceu há mais de 1 dia | 20 |
| Token de recuperação, usado ou não | venceu há mais de 1 dia | 20 |

Pedidos, itens, reservas, movimentos, resgates, expedições, eventos, avisos e auditoria nunca são apagados por esta limpeza.

**Disponível para a vitrine**: soma dos saldos menos reservas não liberadas e sem prazo ou dentro dele; comprável quando maior que zero.

## Cotas (tabela existente `auth_rate_limits`)

| Operação | Chave | Limite por minuto |
|---|---|---|
| `store_read` | endereço | 600 |
| `store_write` | endereço | 120 |
| existentes (`login`, `consumer_*`, `cart_create`, `cart_coupon`, `shipping_quote`, `checkout`, `order_access`, ...) | endereço | 30, sem mudança |
| `*_account` | e-mail e loja | 10, sem mudança |
