# Data Model: Frete e estimativa de entrega (Parte 2 — Ciclo 6)

Migration: `migrations/0042_shipping_rules_quotes.sql`. Todas as tabelas são do contexto `shipping`, carregam `tenant_id` com `REFERENCES tenants(id) ON DELETE CASCADE` e usam FKs compostas `(tenant_id, …)`.

## Domínio (`src/shipping.rs`)

| Tipo | Regra |
|---|---|
| `PostalCode` | 8 dígitos ASCII; `parse` aceita `NNNNN-NNN` ou `NNNNNNNN` (com trim); qualquer outro formato é `ShippingError::Validation`. Ordenável (comparação lexicográfica = numérica). |
| `ShippingMethodRule` | `name` 1..60 caracteres após trim; `fee: Decimal` ≥ 0 com ≤ 2 casas e ≤ 9.999.999,99; `free_shipping_min_subtotal: Option<Decimal>` mesmas regras; `transit_min_days`, `transit_max_days`: 0 ≤ mín ≤ máx ≤ 60. |
| `ShippingRegionRule` | `name` 1..80 após trim; `postal_code_start ≤ postal_code_end`; 1..5 modalidades com nomes únicos na região (comparação exata após trim). |
| `ShippingRules` | `preparation_days` 0..30; 0..200 regiões com nomes únicos na loja; `validate()` recusa sobreposição (`ShippingError::Overlap { first, second }`) — faixas fechadas, compartilhar um CEP de borda é sobreposição. |
| `QuoteComputation` | entrada: regras, `version`, CEP, `subtotal_after_discount`, `timezone`, `now_unix`; saída: região aplicada + opções (`code` "1".."5", nome, tarifa configurada, mínimo grátis, `fee`, `free_shipping_applied`, trânsito, `min_days`, `max_days`, `earliest_date`, `latest_date`), `utc_offset_minutes`, `issued_at`, `expires_at` (= `issued_at + 1800`); `None` → não atendido. |
| `RevalidationReason` | `Expired`, `PostalCodeChanged`, `CartChanged`, `RulesChanged` — prioridade nessa ordem. |

Constantes: `MAX_REGIONS = 200`, `MAX_METHODS_PER_REGION = 5`, `MAX_PREPARATION_DAYS = 30`, `MAX_TRANSIT_DAYS = 60`, `QUOTE_TTL_SECONDS = 1800`, `CURRENCY = "BRL"`.

## Tabelas

### `shipping_settings`

| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id` | UUID PK | FK `tenants` cascade |
| `version` | BIGINT NOT NULL | ≥ 1; incrementada a cada gravação |
| `preparation_days` | SMALLINT NOT NULL | CHECK 0..30 |
| `updated_at` | TIMESTAMPTZ NOT NULL | |
| `updated_by_user_id` | UUID NOT NULL | FK `users(id)` ON DELETE RESTRICT (padrão de `storefront_settings`) |

Ausência de linha = loja sem regras (toda cotação → `shipping_not_available`; leitura Admin devolve `version: 0`, `preparation_days: 0`, regiões vazias).

### `shipping_regions`

| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id` | UUID | FK `shipping_settings(tenant_id)` cascade |
| `id` | UUID | PK `(tenant_id, id)` |
| `position` | SMALLINT | 0..199; UNIQUE `(tenant_id, position)` |
| `name` | TEXT | CHECK 1..80 e sem espaços nas pontas; UNIQUE `(tenant_id, name)` |
| `postal_code_start` | CHAR(8) | CHECK `~ '^[0-9]{8}$'` |
| `postal_code_end` | CHAR(8) | CHECK `~ '^[0-9]{8}$'`, CHECK `start <= end` |

Índice `(tenant_id, postal_code_start, postal_code_end)` para localizar a região do CEP.

### `shipping_methods`

| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id`, `region_id` | UUID | FK `(tenant_id, region_id)` → `shipping_regions` cascade |
| `position` | SMALLINT | 1..5; PK `(tenant_id, region_id, position)` |
| `name` | TEXT | CHECK 1..60 e sem espaços nas pontas; UNIQUE `(tenant_id, region_id, name)` |
| `fee` | NUMERIC(12,2) | CHECK ≥ 0 |
| `free_shipping_min_subtotal` | NUMERIC(12,2) NULL | CHECK ≥ 0 |
| `transit_min_days`, `transit_max_days` | SMALLINT | CHECK 0 ≤ mín ≤ máx ≤ 60 |

### `shipping_quotes` (imutável)

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK; UNIQUE `(tenant_id, id)` |
| `tenant_id` | UUID | FK `tenants` cascade |
| `cart_id` | UUID | FK `(tenant_id, cart_id)` → `sales_carts(tenant_id, id)` ON DELETE CASCADE |
| `postal_code` | CHAR(8) | CHECK 8 dígitos |
| `region_name` | TEXT | snapshot |
| `region_postal_code_start`, `region_postal_code_end` | CHAR(8) | snapshot (não exposto publicamente) |
| `preparation_days` | SMALLINT | snapshot |
| `rules_version` | BIGINT | versão usada |
| `timezone` | TEXT | fuso da loja na emissão |
| `utc_offset_minutes` | SMALLINT | offset usado |
| `subtotal_after_discount` | NUMERIC(12,2) | CHECK ≥ 0 |
| `cart_fingerprint` | BYTEA | CHECK `octet_length = 32` |
| `issued_at` | TIMESTAMPTZ | |
| `expires_at` | TIMESTAMPTZ | CHECK `expires_at > issued_at` |

Índice `(tenant_id, cart_id, issued_at DESC)`.

### `shipping_quote_options` (imutável)

| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id`, `quote_id` | UUID | FK `(tenant_id, quote_id)` → `shipping_quotes` cascade |
| `code` | SMALLINT | 1..5; PK `(tenant_id, quote_id, code)` |
| `name` | TEXT | snapshot |
| `configured_fee` | NUMERIC(12,2) | ≥ 0 |
| `free_shipping_min_subtotal` | NUMERIC(12,2) NULL | ≥ 0 |
| `fee` | NUMERIC(12,2) | ≥ 0; CHECK `fee = 0 OR NOT free_shipping_applied` |
| `free_shipping_applied` | BOOLEAN | |
| `transit_min_days`, `transit_max_days` | SMALLINT | 0..60, mín ≤ máx |
| `min_days`, `max_days` | SMALLINT | 0..90, mín ≤ máx |
| `earliest_date`, `latest_date` | DATE | data local da loja; `earliest <= latest` |

## Transições

- Regras: `ausente → versão 1 → versão n+1` a cada `PUT` válido que muda o conteúdo (prazo de preparo, regiões ou modalidades, comparados após normalização e na ordem enviada). `PUT` com conteúdo igual ao vigente é idempotente: não cria versão nem registro de auditoria e devolve a configuração atual (padrão de "auditar só a mudança efetiva" do Storefront).
- Cotação: `válida` (now < expires_at) → `expirada` pelo tempo. Nenhuma outra transição; substituição gera outra linha.
