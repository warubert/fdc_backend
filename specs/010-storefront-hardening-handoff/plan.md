# Implementation Plan: Segurança, contrato e handoff da loja (Parte 2 — Ciclo 9)

**Branch**: `feat/parte-2-ciclo-9-seguranca-handoff` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/010-storefront-hardening-handoff/spec.md`

## Summary

Entregar P2-41 a P2-45. O ciclo é sobretudo de evidência: matriz de isolamento com completude verificada, injeção de falhas em cada etapa gravada, verificação automática dos contratos, jornada por HTTP e relatório de saída. As mudanças de comportamento são cinco: cota geral em todas as rotas públicas da loja; teto de 5 pedidos abertos por comprador; vitrine que desconta reservas; limpeza oportunista de vencidos; e `X-Order-Token` liberado entre origens.

## Technical Context

**Language/Version**: Rust 1.100.1; Python 3.13 na CI para o validador de contratos

**Primary Dependencies**: as existentes. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17; `migrations/0045_storefront_hardening_indexes.sql`, só índices ([data-model.md](data-model.md))

**Testing**: unitários em `tests/unit/` espelhando `src/`; alvos de integração novos `store_isolation_api`, `order_consistency_api` e `store_journey_api`; `unittest` em `tests/scripts/`

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: no máximo uma gravação curta a mais por requisição pública; limpeza de até 20 linhas por criação, com índice

**Constraints**: nenhuma rede em transação; sem gancho de teste em produção; testes de arquitetura existentes não mudam; erros estáticos (ADR-016)

**Scale/Scope**: 38 operações públicas e as administrativas da Parte 2; nenhuma rota nova

## Constitution Check

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Limite em Presentation; teto em Sales; disponibilidade em Inventory por porta; cada contexto limpa só as próprias tabelas | ✅ |
| II. Isolamento e autorização | Matriz com todas as rotas; limpeza e contagem por loja; recusa não identifica pedidos; logs sem e-mail | ✅ |
| III. Test-first | Mudanças de comportamento com teste que falha antes; testes de evidência que já nascem passando são validados por mutação temporária (ver Design Notes) | ✅ |
| IV. Contratos e integridade | Sem quebra de formato; novo `409` documentado; índices em migration; concorrência com estratégia explícita (R4) | ✅ |
| V. Simplicidade | Reusa limitador, contador e portas; sem worker, cache ou dependência | ✅ |

Re-check pós-design: sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/010-storefront-hardening-handoff/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md
├── contracts/public-hardening.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0045_storefront_hardening_indexes.sql
src/
├── config.rs, bootstrap.rs                 # dois limites novos (regra do ADR-020)
├── health.rs                               # CORS: x-order-token
├── presentation/rate_limit.rs              # cotas gerais, HEAD como GET
├── presentation/checkout.rs                # 409 open_order_limit_reached
├── sales/order.rs                          # MAX_OPEN_ORDERS_PER_BUYER e a decisão
├── sales/checkout.rs                       # PlaceError/CheckoutError::TooManyOpenOrders
├── sales/infrastructure/orders.rs          # open_orders_on_connection
├── sales/infrastructure.rs                 # limpeza de carrinhos
├── order_transactions.rs                   # confere o teto depois do número
├── shipping/infrastructure.rs              # limpeza de cotações
├── consumers/infrastructure.rs             # limpeza de sessões e tokens
├── inventory/infrastructure.rs             # purchasable_variants desconta reservas
└── storefront/application/catalog.rs       # now_unix na porta; Clock no serviço
scripts/validate-openapi.py
tests/
├── scripts/test_validate_openapi.py        # NOVO
├── unit/{config,health}.rs, unit/presentation/rate_limit.rs (NOVO), unit/sales/{order,checkout}.rs, unit/storefront/application/catalog.rs
└── integration/
    ├── store_isolation_api.rs              # NOVO (P2-41)
    ├── order_consistency_api.rs            # NOVO (P2-43)
    ├── store_journey_api.rs                # NOVO (P2-45)
    └── {rate_limit_api,checkout_api,storefront_public_api,cart_api,shipping_api,consumer_account_api,order_admin_api,migrations}.rs
.github/workflows/ci.yml, .env.example, Cargo.toml
docs/decisions/ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md   # NOVO
docs/saida-parte-2-loja.md                                              # NOVO
docs/openapi-*.yaml, docs/decisions/ADR-{012,020,029,030,031,032,033,034}-*.md
docs/{backend_parte_2_loja,arquitetura_plano}.md, README.md
```

**Structure Decision**: nenhum módulo novo em `src/`; a evidência fica em três alvos de integração próprios, separados por aceite.

## Design Notes

- **Classificação da cota**: função pura `(método, caminho, tem X-Order-Token) -> cota`, testada sem banco. A ordem é: credenciais administrativas; credenciais do consumidor; cotas próprias da loja; prefixo da loja → geral; fora disso, sem limite. O limite vem da cota (`auth_rate_limit_per_minute`, leitura ou escrita).
- **Endereço ausente**: continua `503`; testes que chamam rotas públicas por `oneshot` precisam informar o `ConnectInfo`.
- **Configuração dos testes**: suítes por HTTP real elevam os dois limites na configuração, como já fazem com `auth_rate_limit_per_minute`; `rate_limit_api` e `store_journey_api` fixam os padrões. A jornada usa um banco dedicado ou endereço próprio para não dividir a cota.
- **Ordem no checkout**: vencidos → carrinho → número → **teto** → reservas → cupom → pedido → itens → carrinho consumido → altura → aviso → commit.
- **Testes existentes que passam de 5 pedidos por comprador**: usar e-mails distintos por pedido onde a quantidade não é o objeto do teste; nunca elevar o teto por configuração.
- **Limpeza**: `DELETE ... WHERE id IN (SELECT id ... WHERE tenant_id = $1 AND expires_at < now() - carência ORDER BY expires_at LIMIT 20 FOR UPDATE SKIP LOCKED)`, também com `tenant_id` no `DELETE`. No registro e no token de recuperação, roda depois do commit. O tempo gasto não pode diferenciar conta existente de inexistente na recuperação, que já entrega fora do caminho da resposta; se a gravação estiver no caminho, a limpeza roda nos dois casos.
- **Mutação temporária**: para um teste de evidência que passa de primeira, quebrar localmente a proteção (por exemplo, retirar um `tenant_id` ou mover uma gravação para fora da transação), ver o teste falhar e desfazer. Registrar em `decisoes-autonomas.md` quais foram verificados.
- **Matriz**: cada linha roda o identificador da loja B e um UUID inexistente e compara status e corpo. Rotas sem identificador (listagens, indicadores, configurações) comparam o conteúdo com o da própria loja. Resumo das tabelas da loja B antes e depois prova que nada mudou. Fotos exigem object storage: a linha usa o identificador estrangeiro (`404` antes do storage) e a leitura bem-sucedida continua nos testes opt-in.
- **Coerência entre estoque e pedidos**: por variante, saldo final = inicial + movimentos; reservas ativas = itens de pedidos aguardando (no prazo) ou confirmados e não expedidos; usos de cupom não devolvidos = pedidos não encerrados com cupom; um aviso por fato e membro.
- **Relatório de saída**: segue a estrutura de `docs/saida-parte-1-admin.md`; resultados preenchidos só com execuções reais.

## Complexity Tracking

Sem violações.
