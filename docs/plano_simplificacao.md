# Plano de simplificação do backend

> **Decisão:** [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md).
> **Saída para o frontend:** [frontend_simplificacao.md](frontend_simplificacao.md).
> **Ritmo:** um ciclo por branch, criado a partir do ciclo anterior. Cada ciclo
> segue TDD e só é marcado como concluído quando os gates do CI passam.

## Objetivo

Reduzir o backend ao modelo pedido pelo produto: produto com nome, descrição,
preço, categorias e variantes; variante com nome, fotos, estoque, lista de
materiais, custo de mão de obra, custo de máquina e percentual de perda. O
pedido com vários produtos e variantes entra no plano da Parte 2. Recursos,
custos e produção saem do sistema.

## Ciclos

### R1 — Remover recursos, ficha técnica, custeio e produção

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Migration `0029_remove_industrial_contexts.sql`: apaga tabelas e funções dos contextos, reservas de material, motivos de movimento de produção, papel `production_manager` e eventos de auditoria desses contextos. | `migrations::simplification_removes_industrial_contexts` |
| [x] | Remover módulos, rotas, portas entre contextos e testes de Resources, Engineering, Costing e Production, a disponibilidade por material e as permissões removidas. | `catalog_api::removed_industrial_routes_are_not_served` (404 para as rotas removidas); `architecture_boundaries::no_source_references_removed_industrial_tables` |
| [x] | Contratos: OpenAPI de Resources, Engineering, Costing e Production removidos; Identity 2.0.0 (sem `production_manager`); Inventory 2.0.0 (sem disponibilidade nem motivos de produção); Materials 2.0.0 (sem motivos de produção). | `python scripts/validate-openapi.py` |

**Validação (26/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 227 passaram, 0 falharam, 4
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha e readiness: 1 cada); `cargo audit` sem vulnerabilidades; OpenAPI válido.

### R2 — Remover a valorização e criar o custo unitário do material

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Migration `0030_remove_stock_valuation_add_material_unit_cost.sql`: remove tabelas e colunas de valorização, `unit_cost` dos movimentos e eventos de auditoria de valorização; cria `materials.unit_cost` (até 6 casas, não negativo) e `unit_cost_updated_at`. | `migrations::simplification_removes_stock_valuation_and_adds_material_unit_cost` |
| [x] | Remover rotas, domínio e portas de valorização e a permissão `inventory.costs.read`. | `catalog_api::removed_industrial_routes_are_not_served` (404 também para as rotas de valorização); `inventory_api::movements_reject_unit_cost_and_keep_the_response_contract` (422 para `unit_cost`) |
| [x] | Custo unitário do material: leitura no material, edição em `PUT /admin/materials/{material_id}/unit-cost` (`materials.manage`, chave obrigatória, `null` limpa) e substituição pelo último recebimento de compra (valor rateado ÷ quantidade na unidade-base), com bloqueio ordenado dos materiais contra deadlock. | Testes de domínio (`materials`) e de aplicação (`inventory::application`); `procurement_api::purchase_receipts_update_the_material_unit_cost` com recebimento real |
| [x] | Contratos: Inventory 3.0.0, Materials 3.0.0, Procurement 1.2.0. | `python scripts/validate-openapi.py` |

**Validação (26/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 186 passaram, 0 falharam, 4
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha e readiness: 1 cada); `cargo audit` sem vulnerabilidades; OpenAPI válido. Os 41
testes a menos que no R1 eram todos de valorização.

### R3 — Produto com descrição e preço; variante com nome e preço próprio

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Migration `0031_product_price_description_variant_name.sql`: `description` e `price` no produto, `name` e `price` na variante, preços antigos do Pricing levados à variante, produtos ativos sem preço de volta a rascunho, `pricing_product_prices` removida. | `migrations::simplification_moves_prices_into_the_catalog` (aplica 0001–0030, insere dados antigos e aplica 0031); constraints em `migrations::catalog_constraints_enforce_tenant_scope_and_uniqueness` |
| [x] | Produto ganha `description` e `price`; o contexto Pricing e a rota `/catalog/variants/{variant_id}/price` saem. | Testes de domínio (`catalog`) e de aplicação (`catalog::application`); a rota removida responde 404 |
| [x] | Variante ganha `name` e `price` opcional; respostas trazem `effective_price`. | `catalog_api::catalog_http_endpoints_enforce_tenant_scope_and_manage_catalog` |
| [x] | Ativação exige preço efetivo em todas as variantes ativas (422 `product_needs_price`); produto ativo não perde preço de variante ativa (409 `active_variant_needs_price`). | Testes de domínio e HTTP |
| [x] | Contrato: Catalog 2.0.0. | `python scripts/validate-openapi.py` |

**Validação (26/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 190 passaram, 0 falharam, 4
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha e readiness: 1 cada); `cargo audit` sem vulnerabilidades; OpenAPI válido.

### R4 — Estoque editável na variante

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Listagem de variantes traz `stock_quantity`, lida por uma porta do Catalog implementada pelo Inventory. | `catalog::application::variant_listing_carries_the_stock_quantity_from_inventory`; HTTP em `inventory_api::variant_stock_is_set_to_a_desired_quantity` |
| [x] | `PUT /admin/inventory/variants/{variant_id}/stock` leva o saldo à quantidade desejada com um ajuste `inventory_count`, de forma idempotente (migration `0032_inventory_stock_set_requests.sql`) e segura sob concorrência. | Domínio (`inventory::setting_the_stock_to_a_desired_quantity_yields_an_inventory_count_adjustment`), aplicação (permissão e validação) e HTTP com 10 pedidos concorrentes |
| [x] | Contratos: Inventory 3.1.0, Catalog 2.1.0. | `python scripts/validate-openapi.py` |

**Validação (26/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 195 passaram, 0 falharam, 4
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha e readiness: 1 cada); `cargo audit` sem vulnerabilidades; OpenAPI válido.

### R5 — Lista de materiais e custos da variante

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Lista de materiais da variante (material e quantidade na unidade-base), custo de mão de obra, custo de máquina e percentual de perda, em `GET`/`PUT /admin/catalog/variants/{variant_id}/costs` (migration `0033_variant_materials_and_costs.sql`). O custo unitário chega por uma porta do Catalog (`MaterialCostReader`) implementada pelo Materials. | Domínio (`catalog::costs`), aplicação (permissões e validação) e HTTP `catalog_api::variant_costs_are_calculated_from_material_costs`, com variante e material de outro tenant respondendo `404` |
| [x] | Custo calculado (materiais, perda, mão de obra, máquina, total) e margem sobre o preço efetivo, com pendência para material sem custo. | `catalog::costs::breakdown_matches_the_hand_calculated_example` e testes de arredondamento; o HTTP confere o mesmo exemplo (total 49,27, margem 40,63, 45,19%) |
| [x] | Contrato: Catalog 2.2.0. | `python scripts/validate-openapi.py` |

**Validação (26/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 206 passaram, 0 falharam, 4
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha e readiness: 1 cada); `cargo audit` sem vulnerabilidades; OpenAPI válido.

### R6 — Fotos da variante

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Upload validado (tipo e tamanho), listagem, conteúdo, reordenação e remoção de fotos no object storage (migration `0034_catalog_variant_photos.sql`). | Domínio (`catalog::photos`), aplicação (permissões, validação antes do storage, limite e remoção do objeto quando o registro falha) e HTTP opt-in `catalog_api::variant_photos_are_stored_in_object_storage` com o SeaweedFS local, isolamento entre tenants e 22 envios concorrentes; incluído na CI |
| [x] | Contrato: Catalog 2.3.0. | `python scripts/validate-openapi.py` |

**Validação (27/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 215 passaram, 0 falharam, 5
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha, readiness e fotos com SeaweedFS: 1 cada); `cargo audit` sem vulnerabilidades;
OpenAPI válido.

### R7 — Documentação final e plano da Parte 2

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Atualizar arquitetura (aviso de simplificação, seções 5.2, 5.8 a 5.13 e 5.15, limites entre contextos, estrutura e fases), planos das Partes 1 e 3 e relatório de saída da Parte 1. | Verificação de links relativos em 34 documentos sem quebras; busca sem referências ativas a contextos removidos. |
| [x] | Reescrever o pedido da Parte 2: vários itens com produto, variante, quantidade e snapshot de preço (seção "Modelo do pedido" e P2-12, P2-22, P2-31, P2-33, P2-34). | Plano da Parte 2 coerente com o ADR-027. |
| [x] | Consolidar o documento para o frontend: status completo, tabela de versões dos contratos e telas a criar ou ajustar. | Versões conferidas com os arquivos OpenAPI. |

**Validação (27/12/2026):** ciclo apenas documental; links relativos verificados por
script, versões dos contratos conferidas e `python scripts/validate-openapi.py`
válido. Os gates de código foram executados no ciclo R6 sem mudanças de código depois.

### R8 — Foto opcional do material e do produto

Pedido do produto depois do R7: os materiais e os produtos também podem ter uma
foto, não obrigatória.

| Status | Entrega | Aceite |
| --- | --- | --- |
| [x] | Extrair formato, tamanho, porta do storage e adapter S3 das fotos para o módulo `media`, compartilhado por Catalog e Materials, sem mudar o comportamento das fotos da variante. | Testes de `media` e `catalog::photos`; `catalog_api::variant_photos_are_stored_in_object_storage` sem mudança; `architecture_boundaries::photo_media_is_shared_without_coupling_contexts` |
| [x] | Migration `0035_material_photo.sql`: chave, formato, tamanho e instante da foto no material, todos ou nenhum, com chave única. | `migrations::material_photo_columns_are_complete_validated_and_unique` |
| [x] | Enviar ou substituir (`PUT`), ler (`GET`) e remover (`DELETE`) a foto em `/admin/materials/{material_id}/photo`; `photo` no material. | Aplicação (`materials::application`: permissões, validação antes do storage, troca que apaga o objeto anterior, remoção do objeto quando o registro falha) e HTTP opt-in `materials_api::material_photo_is_stored_in_object_storage` com o SeaweedFS local, isolamento entre tenants e 8 envios concorrentes; incluído na CI |
| [x] | Migration `0036_catalog_product_photo.sql`: as mesmas colunas e regras no produto. | `migrations::product_photo_columns_are_complete_validated_and_unique` |
| [x] | Enviar ou substituir, ler e remover a foto em `/admin/catalog/products/{product_id}/photo`; `photo` no produto. | Aplicação (`catalog::application`: permissões, validação antes do storage, troca, falha do registro) e HTTP opt-in `catalog_api::product_photo_is_stored_in_object_storage` com o SeaweedFS local, isolamento entre tenants, leitor sem escrita e 8 envios concorrentes; incluído na CI |
| [x] | Contratos: Materials 3.1.0 e Catalog 2.4.0. | `python scripts/validate-openapi.py` |

**Validação (27/12/2026, PostgreSQL, SeaweedFS e MailCatcher do Compose, base dedicada):**
`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` e
`cargo check --locked` passaram; `cargo test --locked`: 226 passaram, 0 falharam, 7
opt-in ignorados, executados à parte (`team_management -- --ignored`: 2; recuperação de
senha, readiness, fotos da variante, foto do produto e foto do material com SeaweedFS:
1 cada);
`cargo audit` sem vulnerabilidades; OpenAPI válido.
