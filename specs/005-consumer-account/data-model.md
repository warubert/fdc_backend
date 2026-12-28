# Data Model — Conta e perfil de consumidor (Parte 2, Ciclo 4)

Migration única: `migrations/0040_consumer_accounts.sql`. Todas as tabelas novas são tenant-scoped, com `ON DELETE CASCADE` a partir de `tenants` (padrão da migration `0024`). Nenhuma referência a `users`, `memberships`, `auth_sessions`, papéis ou permissões (FR-006).

## consumer_accounts (contexto `consumers`)

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | gerado pela aplicação |
| `tenant_id` | UUID NOT NULL | FK `tenants(id) ON DELETE CASCADE` |
| `customer_id` | UUID NOT NULL | FK composta `(tenant_id, customer_id) → customers (tenant_id, id) ON DELETE CASCADE` |
| `email` | TEXT NOT NULL | normalizado (aparado, minúsculo), `char_length ≤ 254`, contém `@` |
| `password_hash` | TEXT NOT NULL | Argon2id (PHC string) |
| `created_at`, `updated_at` | TIMESTAMPTZ NOT NULL DEFAULT now() | |

Constraints/índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX consumer_accounts_tenant_email_unique ON (tenant_id, lower(email))`; `UNIQUE (tenant_id, customer_id)` (um cliente do CRM tem no máximo uma conta).

Invariantes de domínio (`src/consumers.rs`): `ConsumerAccountId`, `ConsumerEmail` (normalização igual à do admin), nome de registro 1–160 aparado (validado antes de chamar o Customers).

## consumer_sessions

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | |
| `tenant_id` | UUID NOT NULL | |
| `account_id` | UUID NOT NULL | FK composta `(tenant_id, account_id) → consumer_accounts (tenant_id, id) ON DELETE CASCADE` |
| `token_hash` | BYTEA NOT NULL UNIQUE | `octet_length = 32` (SHA-256) |
| `expires_at` | TIMESTAMPTZ NOT NULL | `created_at + 30 dias` |
| `revoked_at` | TIMESTAMPTZ NULL | |
| `created_at` | TIMESTAMPTZ NOT NULL DEFAULT now() | |

Índices: `consumer_sessions_account_active_idx ON (tenant_id, account_id) WHERE revoked_at IS NULL` (revogação em massa). Busca por `token_hash` usa o índice único.

Estados: ativa → revogada (logout, redefinição de senha) ou expirada (tempo). Sem renovação. Remoção da conta apaga as sessões.

## consumer_password_reset_tokens

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | |
| `tenant_id` | UUID NOT NULL | |
| `account_id` | UUID NOT NULL | FK composta → `consumer_accounts (tenant_id, id) ON DELETE CASCADE` |
| `token_hash` | BYTEA NOT NULL UNIQUE | `octet_length = 32` |
| `expires_at` | TIMESTAMPTZ NOT NULL | `created_at + 1 hora` |
| `used_at` | TIMESTAMPTZ NULL | marca consumo ou invalidação por novo pedido |
| `created_at` | TIMESTAMPTZ NOT NULL DEFAULT now() | |

Índice: `consumer_password_reset_tokens_pending_idx ON (tenant_id, account_id) WHERE used_at IS NULL`.

Estados: pendente → usado (confirmação) | invalidado (novo pedido marca `used_at`) | removido (falha de entrega) | expirado (tempo).

## customers_addresses (contexto `customers`, alteração)

Novas colunas:

| Coluna | Tipo | Regra |
|---|---|---|
| `recipient_name` | TEXT NULL | se presente: aparado não vazio, ≤ 120 |
| `number` | TEXT NULL | se presente: aparado não vazio, ≤ 20 |
| `district` | TEXT NULL | se presente: aparado não vazio, ≤ 120 |
| `is_default` | BOOLEAN NOT NULL DEFAULT false | |

Índice: `UNIQUE INDEX customers_addresses_one_default ON (tenant_id, customer_id) WHERE is_default`.

Domínio (`src/customers.rs`): `CustomerAddress` ganha `recipient_name`, `number`, `district` (opcionais) e `is_default`. Construtor `CustomerAddress::delivery(...)` (usado pelos casos de uso do consumidor) exige:

- rótulo 1–40; destinatário 1–120; logradouro 1–200; número 1–20; complemento opcional ≤ 200; bairro 1–120; cidade 1–120;
- CEP: 8 dígitos, aceitando `NNNNN-NNN`; gravado só com dígitos;
- UF (`region`): uma das 27 siglas (`AC`…`TO`), maiúscula;
- país (`country_code`): `BR`.

Regras dos casos de uso do consumidor no Customers:

- no máximo 10 endereços por cliente (o 11º → `AddressLimitReached`);
- o primeiro endereço criado vira padrão; remover o padrão não promove outro;
- `set_default`: trava o cliente (`FOR UPDATE`), desmarca o atual e marca o escolhido na mesma transação;
- endereço de outro cliente ou loja → `NotFound`; cliente não `active` → `NotFound`.

Regras do `PUT` administrativo: no máximo um `is_default = true` na requisição (`422`); substituição completa como antes.

## Perfil (visão do consumidor, sem tabela nova)

`ConsumerProfile` = `account_id`, `email` (da conta), `name` (cliente do CRM), `phone` (contato de telefone principal do CRM, opcional), `session_expires_at`. Telefone: 1–50 caracteres sem controle; `null` remove o telefone principal.

## Anonimização (fluxo entre contextos)

`CustomersRepository::anonymize_customer` (transação existente) → `consumers::infrastructure::delete_account_for_customer_on_connection(tx, tenant, customer)` → `DELETE FROM consumer_accounts WHERE tenant_id = $1 AND customer_id = $2` → cascata em sessões e tokens.
