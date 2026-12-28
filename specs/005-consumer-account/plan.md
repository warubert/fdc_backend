# Implementation Plan: Conta e perfil de consumidor (Parte 2 — Ciclo 4)

**Branch**: `feat/parte-2-ciclo-4-conta-consumidor` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/005-consumer-account/spec.md`

## Summary

Entregar P2-16 a P2-20: novo contexto `consumers` com conta de consumidor por loja (e-mail único por tenant, Argon2id), sessão por token opaco bearer de 30 dias guardado como hash e revogável, rotas `/api/v1/public/stores/{store_slug}/account/…` resolvidas pelo `StorefrontResolver`; registro que cria atomicamente o cliente no CRM e a conta vinculada (`409 email_already_registered` mitigado por limite por IP/e-mail); perfil (nome, telefone) e endereços de entrega brasileiros gravados **no CRM** por novos casos de uso do Customers, com `customers_addresses` estendido (destinatário, número, bairro, padrão único); recuperação por token de uso único de 1 h com porta `ConsumerAccountNotifier` e adapter SMTP só local; anonimização do CRM apaga a conta. Primitivas de credencial extraídas para `src/credentials.rs`. ADR-031 novo, ADR-009 alterado, OpenAPI pública e de clientes atualizadas.

## Technical Context

**Language/Version**: Rust (toolchain do CI)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio, argon2, sha2, rand (`SysRng`), lettre (adapter SMTP existente), async-trait, thiserror, uuid, serde. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17 — `migrations/0040_consumer_accounts.sql` (3 tabelas novas + 4 colunas e 1 índice em `customers_addresses`).

**Testing**: unitários em `tests/unit/` via `#[path]`; integração em `tests/integration/consumer_account_api.rs` (novo alvo em `Cargo.toml`) com PostgreSQL real (`TEST_DATABASE_URL`); MailCatcher em teste `#[ignore]` rodado explicitamente na CI; `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: autenticação do consumidor = 1 consulta por requisição (hash do token, índice único); Argon2id fora de transações; registro em uma transação curta.

**Constraints**: tenant só pelo resolvedor; sessão vinculada ao tenant resolvido; `consumers` não importa `identity::application`/papéis/permissões nem lê tabelas `customers_*`/`users`/`memberships`/`auth_*`; Customers chama `consumers` só pelo adapter de anonimização; token/senha/hash nunca em log/erro/resposta (exceto emissão); nenhuma chamada SMTP dentro de transação.

**Scale/Scope**: 11 rotas públicas novas; 3 tabelas novas; até 10 endereços por consumidor.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | `consumers` é dono de conta/sessão/token; Customers continua dono de perfil e endereços (novos casos de uso no `CustomersService`, consumidos pela porta `CustomerProfilePort` do `consumers`); registro e anonimização usam adapters `*_on_connection` explícitos (padrão ADR-028); domínio sem SQLx/Axum; handlers finos | ✅ |
| II. Isolamento e autorização | Conta e sessão por tenant com FKs compostas; sessão conferida contra o tenant resolvido; `customer_id` vem da sessão; 404 para recurso de outra conta/loja; nenhuma ligação a permissões administrativas (teste de migration e arquitetural); credenciais cruzadas recusadas (testes HTTP nos dois sentidos); segredos redigidos | ✅ |
| III. Test-first | Cada tarefa de implementação precedida de teste que falha: credenciais, domínio (e-mail, endereço de entrega, UF/CEP), aplicação com fakes (login sem enumeração, registro, recuperação, autorização do perfil), migration, HTTP com PostgreSQL, concorrência, MailCatcher, arquitetura, captura de logs | ✅ |
| IV. Contratos e integridade | `/api/v1`; OpenAPI pública e de clientes; UUIDs; `timestamptz`; unicidade de e-mail e de padrão no banco; registro atômico; confirmação de token com `FOR UPDATE`; idempotência: `set_default` e logout repetidos são no-op/`401` definidos; registro não idempotente (repetir → `409`) | ✅ |
| V. Entrega incremental e simplicidade | Só P2-16..P2-20; sem carrinho, pedido, provedor de e-mail, verificação de e-mail, exclusão de conta; sem dependências novas; `credentials.rs` justificado (R2) | ✅ |

Re-check pós-design (Fase 1): sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/005-consumer-account/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/consumer-account-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0040_consumer_accounts.sql          # consumer_accounts, consumer_sessions, consumer_password_reset_tokens; colunas em customers_addresses

src/
├── lib.rs                                     # + pub mod credentials; pub mod consumers;
├── credentials.rs                             # NOVO: hash/verify/dummy/validate_password, random_token_hex, token_hash
├── identity/application.rs, identity/recovery.rs, identity/session_refresh.rs, identity/team.rs  # passam a usar credentials (sem mudança de comportamento)
├── consumers.rs                               # NOVO domínio: ConsumerAccountId, ConsumerSessionId, ConsumerEmail, nome de registro, erros
├── consumers/application.rs                   # NOVO: ConsumerAccountService (register, login, authenticate, logout, profile, endereços),
│                                              # portas ConsumerAccountRepository e CustomerProfilePort, StoreResolver (reuso do resolvedor)
├── consumers/recovery.rs                      # NOVO: ConsumerPasswordRecoveryService, porta ConsumerAccountNotifier, entrega redigida
├── consumers/recovery/smtp.rs                 # NOVO: SmtpConsumerAccountNotifier + consumer_password_reset_email (pura)
├── consumers/infrastructure.rs                # NOVO: PgConsumerAccountRepository (registro atômico, sessões, tokens);
│                                              # delete_account_for_customer_on_connection; CustomersProfileAdapter (impl CustomerProfilePort → CustomersService)
├── customers.rs                               # CustomerAddress: recipient_name, number, district, is_default; CustomerAddress::delivery; UF/CEP
├── customers/application.rs                   # casos de uso do consumidor (profile, update_profile, add/update/remove/set_default address; limite 10);
│                                              # PUT admin valida um padrão
├── customers/infrastructure.rs                # novas colunas; create_customer_for_consumer_on_connection; anonimização chama consumers
├── bootstrap.rs                               # ConsumerAccountService, ConsumerPasswordRecoveryService, notifier opcional no AppState
├── presentation.rs                            # + mod consumer_account; router
├── presentation/consumer_account.rs           # NOVO: rotas públicas de conta, extractor do bearer do consumidor, DTOs
├── presentation/customers.rs                  # DTOs de endereço com campos novos
└── presentation/rate_limit.rs                 # casamento das rotas de conta do consumidor por segmentos

tests/
├── unit/credentials.rs                        # NOVO
├── unit/consumers.rs                          # NOVO domínio
├── unit/consumers/application.rs              # NOVO: fakes (login sem enumeração, sessão de outra loja, registro, perfil)
├── unit/consumers/recovery.rs                 # NOVO: recuperação com fakes, Debug redigido, texto do e-mail
├── unit/customers.rs                          # endereço de entrega, UF, CEP
├── integration/consumer_account_api.rs        # NOVO (Cargo.toml [[test]])
├── integration/customer_api.rs                # campos novos, um padrão, anonimização apaga conta
├── integration/rate_limit_api.rs              # limites das rotas de consumidor
├── integration/migrations.rs                  # tabelas, FKs compostas, índices, ausência de vínculo administrativo
└── integration/architecture_boundaries.rs     # consumers ⟂ identity::application/permissões; tabelas proibidas

docs/
├── decisions/ADR-031-identidade-e-conta-do-consumidor.md   # NOVO
├── decisions/ADR-009-clientes-administrativos.md           # status: alterado pelo ADR-031
├── decisions/ADR-012-limitacao-autenticacao.md / ADR-015   # nota das novas operações de limite
├── openapi-public-storefront.yaml                          # rotas de conta + consumerBearer
├── openapi-admin-customers.yaml                            # campos novos de endereço
├── arquitetura_plano.md                                    # §5.1/§5.14 citam ADR-031
└── backend_parte_2_loja.md                                 # [x] P2-16..P2-20 só após aceite
README.md                                                   # comandos dos testes novos
.github/workflows/ci.yml                                    # roda o teste #[ignore] do MailCatcher do consumidor
```

**Structure Decision**: contexto próprio `consumers` para a identidade do consumidor, sem dependência da identidade administrativa; perfil e endereços continuam no Customers (escolha do clarify), expostos ao consumidor por casos de uso do próprio Customers.

## Design Notes

- **Fluxo autenticado**: handler → `ConsumerAccountService::authenticate(store_slug, bearer)` → resolver loja (`None` → 404) → hash do token → sessão ativa do tenant → `ConsumerPrincipal { tenant_id, account_id, customer_id, session_id, expires_at }` → caso de uso.
- **Ordem**: a loja é resolvida antes da autenticação, para que loja fechada responda 404 mesmo com token válido.
- **Registro**: validação → Argon2 fora da transação → transação (cliente CRM, conta, sessão) → `201`.
- **Recuperação**: entrega em `tokio::spawn` com `ResetDelivery` redigido; falha remove o token.
- **Erros refinados novos**: `409 email_already_registered`, `409 address_limit_reached` (via `ApiError::refined`).
- **Rate limit**: só as quatro rotas de credencial do consumidor.

## Complexity Tracking

Sem violações da constituição.
