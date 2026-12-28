# Implementation Plan: Frete e estimativa de entrega (Parte 2 — Ciclo 6)

**Branch**: `feat/parte-2-ciclo-6-frete` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/007-shipping-quotes/spec.md`

## Summary

Entregar P2-26 a P2-30: novo contexto `shipping` (arquitetura §5.18), dono das regras de entrega por loja e das cotações. As regras são um conjunto versionado e substituído por inteiro (`PUT`): prazo de preparo da loja em dias corridos e até 200 regiões por faixa fechada de CEP de 8 dígitos, sem sobreposição (recusa `422 shipping_regions_overlap`), cada uma com 1 a 5 modalidades nomeadas (tarifa BRL, subtotal mínimo opcional para frete grátis, trânsito mínimo/máximo em dias corridos). A cotação pública `POST /cart/shipping-quote` usa o carrinho do ADR-032 (convidado ou conta), o CEP informado ou o de um endereço salvo do consumidor, compara o subtotal comprável após cupom com o mínimo de frete grátis, calcula a janela em datas no fuso da loja (offset fixo por fuso brasileiro, sem dependência nova) e persiste a cotação imutável com snapshot das modalidades, válida por 30 minutos. Uma operação interna `revalidate` (sem rota) serve ao checkout do Ciclo 7. ADR-033 novo; OpenAPI pública e nova OpenAPI administrativa de entrega.

## Technical Context

**Language/Version**: Rust (toolchain do CI)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio, rust_decimal, sha2/rand via `src/credentials.rs`, async-trait, thiserror, uuid, serde, tracing. **Nenhuma dependência nova** (fuso por tabela de offsets fixos — ver [research.md](research.md) R3).

**Storage**: PostgreSQL 17 — `migrations/0042_shipping_rules_quotes.sql` (5 tabelas novas; ver [data-model.md](data-model.md)).

**Testing**: unitários em `tests/unit/` espelhando `src/` (`tests/unit/shipping.rs`, `tests/unit/shipping/application.rs`) via `#[cfg(test)] #[path] mod tests;`; integração com PostgreSQL real (`TEST_DATABASE_URL`) em `tests/integration/shipping_api.rs` (novo alvo `[[test]]` no `Cargo.toml`), mais `migrations`, `architecture_boundaries`, `rate_limit_api`, `team_management` (permissões por papel); `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: cotação = resumo do carrinho (já existente, número fixo de consultas) + 1 leitura do fuso + 1 leitura das regras (região por CEP com índice) + 1 transação curta de inserção; gravação das regras em uma transação com lock da linha de configuração.

**Constraints**: tenant só pelo resolvedor do slug (público) ou pela membership (Admin); `shipping` não lê tabelas `sales_*`, `catalog_*`, `storefront_*`, `inventory_*`, `promotions_*`, `consumer_*` nem `customers*` (FKs no schema permitidas, consultas não); `sales` não lê `shipping_*`; valores do cliente ignorados; faixas de CEP nunca aparecem em resposta pública; token do carrinho, bearer e CEP completo fora de logs; respostas públicas `no-store`; sem transportadora nem serviço de CEP.

**Scale/Scope**: 1 rota pública nova, 2 rotas Admin novas, 2 permissões novas, 5 tabelas; ≤ 200 regiões × 5 modalidades por loja.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | `shipping` dono de regras e cotações; Sales fornece a base da cotação (carrinho recalculado, impressão, subtotal após cupom) por porta `CartQuoteSource`; Storefront fornece o fuso por porta `StoreTimezoneReader`; Consumers/Customers fornecem o CEP do endereço por porta `ConsumerPostalCodeReader`; adapters entre contextos ficam em `shipping/infrastructure.rs` chamando serviços de aplicação dos donos, sem SQL em tabelas alheias; cálculo puro no domínio `shipping`; handlers finos | ✅ |
| II. Isolamento e autorização | Público: loja pelo slug, carrinho pela credencial do ADR-032, endereço só do próprio consumidor; Admin: `shipping.read`/`shipping.manage` + tenant da membership; FKs compostas `(tenant_id, …)`; cotação filtrada por tenant e carrinho; `404` indistinguível; faixas não expostas; CEP não logado | ✅ |
| III. Test-first | Cada tarefa de implementação precedida de teste que falha: domínio (validação, sobreposição, CEP, frete grátis, datas/offset, expiração, motivos de revalidação), aplicação com fakes e relógio controlado, migration, HTTP+PostgreSQL, concorrência de gravação, isolamento, arquitetura | ✅ |
| IV. Contratos e integridade | `/api/v1`; OpenAPI pública + nova `openapi-admin-shipping.yaml`; `NUMERIC(12,2)`/`Decimal`, BRL explícito; `timestamptz` UTC e `DATE` local; cotação imutável (sem `UPDATE` no repositório); versão das regras incrementada sob lock; idempotência: `PUT` é substituição idempotente, cotação é criação não idempotente e barata (documentado); snapshot das modalidades | ✅ |
| V. Entrega incremental e simplicidade | Só P2-26..P2-30; sem checkout/pedido, expedição, transportadora, feriados, peso; sem dependências novas; sem extensão `btree_gist` (sobreposição validada no domínio sob lock) | ✅ |

Re-check pós-design (Fase 1): sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/007-shipping-quotes/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/shipping-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0042_shipping_rules_quotes.sql   # shipping_settings, shipping_regions, shipping_methods, shipping_quotes, shipping_quote_options

src/
├── lib.rs                              # + pub mod shipping;
├── shipping.rs                         # NOVO domínio: PostalCode, ShippingMethodRule, ShippingRegionRule, ShippingRules::validate (sobreposição),
│                                       # utc_offset_minutes(tz), local_date, compute_quote (região, frete grátis, janela), is_expired, revalidation_reason
├── shipping/application.rs             # NOVO: ShippingRulesService (get, replace), ShippingQuoteService (quote, revalidate);
│                                       # portas ShippingRulesRepository, ShippingQuoteRepository, CartQuoteSource, StoreTimezoneReader, ConsumerPostalCodeReader
├── shipping/infrastructure.rs          # NOVO: PgShippingRepository; adapters SalesCartQuoteSource (sales::application::CartService),
│                                       # ConsumerPostalCodeAdapter (consumers::application)
├── sales.rs                            # cart_fingerprint_input(lines, coupon_code) (texto canônico, ordenado; puro)
├── sales/application.rs                # CartService::quote_basis(slug, credential) -> QuoteBasis (tipo de Sales; sem mudar comportamento existente)
├── consumers/application.rs            # reutiliza authenticate() + address(); sem mudança de comportamento
├── storefront/infrastructure.rs        # impl StoreTimezoneReader for PgStorefrontRepository (configuração da própria loja)
├── storefront.rs                       # BRAZILIAN_TIMEZONES passa a pub (para o teste de cobertura dos offsets)
├── identity.rs                         # Permission::ShippingRead/ShippingManage ("shipping.read"/"shipping.manage"): Owner, Administrator; Auditor só leitura
├── bootstrap.rs                        # serviços de Shipping no AppState
├── presentation.rs                     # + mod shipping; router
├── presentation/shipping.rs            # NOVO: rota pública de cotação e rotas Admin, DTOs, no-store, limites de corpo
└── presentation/rate_limit.rs          # cota "shipping_quote" para POST /cart/shipping-quote

tests/
├── unit/shipping.rs                    # NOVO domínio
├── unit/shipping/application.rs        # NOVO: fakes das portas, relógio controlado
├── unit/sales.rs                       # cart_fingerprint_input
├── integration/shipping_api.rs         # NOVO (Cargo.toml [[test]]): Admin, cotação, bordas, expiração, revalidação, isolamento, concorrência de PUT
├── integration/migrations.rs           # tabelas, constraints, FKs compostas, índices, cascata
├── integration/rate_limit_api.rs       # cota shipping_quote
├── integration/team_management.rs      # permissões novas por papel (se o teste enumerar permissões)
└── integration/architecture_boundaries.rs  # shipping ⟂ tabelas/infra de outros contextos; sales ⟂ shipping_

docs/
├── decisions/ADR-033-frete-e-estimativa-de-entrega.md  # NOVO
├── openapi-public-storefront.yaml      # rota de cotação, esquemas e erros
├── openapi-admin-shipping.yaml         # NOVO
├── arquitetura_plano.md                # §5.18 cita ADR-033
└── backend_parte_2_loja.md             # [x] P2-26..P2-30 só após aceite
README.md                               # comando do teste novo
```

**Structure Decision**: contexto próprio `shipping` (arquitetura §5.18 e §"Shipping: gerencia expedição; não é dono do estoque"), consumindo Sales, Storefront e Consumers só por portas; Sales não conhece Shipping.

## Design Notes

- **Cotação pública**: handler → `ShippingQuoteService::quote(slug, credential, destination)` → `CartQuoteSource::quote_basis` (resolve loja `404`, autentica `401`, localiza carrinho `404`, recalcula resumo; devolve `tenant_id`, `cart_id`, `customer_id`, impressão, subtotal após cupom e se há linha comprável) → destino: CEP normalizado (`422 validation`) ou `ConsumerPostalCodeReader` (só com `Authorization`; endereço alheio `404`) → sem linha comprável `422 cart_not_quotable` → `StoreTimezoneReader` → regras vigentes → `compute_quote` (`422 shipping_not_available`) → persistir cotação + opções numa transação → `201`.
- **Revalidação** (Ciclo 7): `ShippingQuoteService::revalidate(tenant_id, basis, postal_code, quote_id, method_code)`; a cotação é buscada por `(tenant_id, cart_id, quote_id)` (ausente → `NotFound`); código inexistente nela → `MethodUnavailable`; motivos por prioridade: `expired` > `postal_code_changed` > `cart_changed` > `rules_changed`; sem motivo → `Current`; com motivo → recotar e persistir nova cotação, localizar a modalidade escolhida por nome; ausente → `MethodUnavailable`.
- **Gravação Admin**: validar no domínio → transação: `INSERT … ON CONFLICT DO NOTHING` + `SELECT … FOR UPDATE` em `shipping_settings` → apagar regiões/modalidades → inserir novas → `version = version + 1` → auditoria → commit.
- **Erros refinados novos** (ADR-016, mensagens estáticas): `422 shipping_regions_overlap`, `422 shipping_not_available`, `422 cart_not_quotable`. Validação Admin usa o `422 validation_error` genérico, sem detalhe de campo.
- **Rate limit**: cota `shipping_quote` no limitador por endereço existente (ADR-015/020/032).
- **Logs**: resultado da cotação registra só tenant, região e motivo; CEP é truncado aos 5 primeiros dígitos.

## Complexity Tracking

Sem violações da constituição.
