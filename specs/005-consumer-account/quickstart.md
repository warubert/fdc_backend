# Quickstart — validação da conta de consumidor (Parte 2, Ciclo 4)

## Pré-requisitos

- `docker compose up -d postgres mailcatcher` (serviços aprovados do `compose.yaml`).
- `TEST_DATABASE_URL` apontando para a base dedicada de testes (ver README); nunca a base principal.
- Variáveis da aplicação do `.env.example` (`APP_ENV=local`, `JWT_SECRET`, `RATE_LIMIT_SECRET`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_FROM`).
- Ambiente virtual com `scripts/requirements-openapi.txt` para validar OpenAPI.

## Testes focados

```bash
cargo test --locked --lib credentials
cargo test --locked --lib consumers
cargo test --locked --lib customers
cargo test --locked --test consumer_account_api
cargo test --locked --test customer_api
cargo test --locked --test migrations
cargo test --locked --test architecture_boundaries
cargo test --locked --test rate_limit_api
cargo test --locked --test consumer_account_api consumer_password_reset_flows_through_local_mailcatcher -- --ignored
```

## Cenários que provam o aceite

| Cenário | Esperado | Referência |
|---|---|---|
| Registrar em loja aberta | `201`, sessão, cliente criado no CRM com nome e e-mail | US1-1, FR-007 |
| Registrar e-mail repetido (maiúsculas diferentes) | `409 email_already_registered`, nada criado | US1-1a |
| Login com conta inexistente vs senha errada | respostas idênticas `401` | US1-3, SC-002 |
| Logout e reuso do token | `204`, depois `401` | US1-4, SC-004 |
| Token do consumidor em `/api/v1/identity` e JWT admin em `/account` | `401` nos dois | US1-6, SC-001 |
| Token da loja A com slug da loja B | `401`; login com credenciais da A na B → `401` | US1-7 |
| Loja fechada | `404` indistinguível | US1-8 |
| Atualizar perfil e ler o cliente pelo admin | nome/telefone refletidos no CRM | US2-2, FR-027 |
| 11º endereço | `409 address_limit_reached` | FR-017 |
| Endereço de outra conta | `404` | US2-5, FR-018 |
| Marcar padrão concorrentemente | exatamente um padrão | SC-006 |
| Anonimizar o cliente pelo admin | sessão `401`, login `401`, e-mail livre | R7 |
| Recuperação conta existente vs inexistente | `202` idênticos; token só na existente | US3-1/2 |
| Confirmar token, reutilizar, expirado | `204`; depois `401`; expirado `401`; sessões antigas `401` | US3-3/4, SC-003 |
| Logs capturados | sem token, hash ou senha | US3-6 |
| Rajada de login por e-mail | `429` com `Retry-After` | FR-012 |
| E-mail pelo MailCatcher | assunto e token em português | FR-026 |

## Gates completos (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```
