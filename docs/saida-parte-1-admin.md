# Relatório de saída — Parte 1: Backend administrativo

**Status:** Ciclo 12 concluído para o escopo da Parte 1; matriz cross-tenant,
validações locais e CI da PR de entrega aprovadas.
**Escopo:** APIs administrativas da Parte 1; não inclui frontend, checkout ou
integrações externas de pagamento.

## APIs disponíveis

As rotas administrativas de negócio usam `/api/v1` e resolvem o tenant ativo
pela sessão autenticada. Login e recuperação de senha são exceções públicas.
Os contratos e exemplos estão nos documentos OpenAPI:

| Contexto | Superfície | Permissões principais | Contrato |
| --- | --- | --- | --- |
| Identity | Login, logout, recuperação de senha, identidade, seleção de tenant, equipe e auditoria | `team.read`, `team.manage`, `audit.read` | [Identidade e auditoria](./openapi-admin-identity.yaml) |
| Catalog e Pricing | Produtos, categorias, variantes e preço | `catalog.products.read`, `catalog.products.write` | [Catálogo](./openapi-admin-catalog.yaml) |
| Inventory | Estoque, movimentos, limiares, consultas de baixo estoque e valorização (custo médio, valorização do saldo existente, reavaliação e histórico valorizado) | `inventory.stock.read`, `inventory.stock.adjust`; valorização também exige `inventory.costs.read` | [Estoque](./openapi-admin-inventory.yaml) |
| Materials | Categorias, matérias-primas, unidades e conversões | `materials.read`, `materials.manage` | [Matérias-primas](./openapi-admin-materials.yaml) |
| Procurement | Fornecedores, compras, aprovações e recebimentos | `procurement.orders.read`, `procurement.orders.manage`; recebimento também exige `inventory.stock.adjust` | [Compras](./openapi-admin-procurement.yaml) |
| Customers | Cadastro, consulta, atualização e anonimização | `customers.read`, `customers.manage` | [Clientes](./openapi-admin-customers.yaml) |
| Promotions | CRUD e arquivamento de cupons | `promotions.read`, `promotions.manage` | [Cupons](./openapi-admin-promotions.yaml) |
| Notifications | Inbox e marcação de leitura | `notifications.read` | [Notificações](./openapi-admin-notifications.yaml) |
| Product Engineering (Ciclo 18) | Versões da ficha técnica e do roteiro por variante: rascunho, edição, revisão, cópia, aprovação, obsolescência, listagem e vigente | `engineering.read`, `engineering.manage` | [Ficha técnica e roteiro](./openapi-admin-engineering.yaml) |
| Costing (Ciclo 19) | Estimativa de custo por variante com composição e pendências, custo padrão imutável com histórico, taxa de overhead por vigência (inclusão, cancelamento, vigente) e resumo por produto com preço e margens; migration `0025_costing.sql` | `costing.read`, `costing.manage` (alterações exigem as duas) | [Custo estimado e padrão](./openapi-admin-costing.yaml) |
| Production (Ciclo 20) | Ordens de produção: criação idempotente com número sequencial por loja, edição do rascunho com revisão, atualização da especificação, planejamento com snapshot imutável da ficha e do roteiro, disponibilidade de materiais, liberação com reserva tudo-ou-nada no Inventory e custo padrão congelado, cancelamento idempotente que libera as reservas e lista paginada; Inventory ganha a disponibilidade por material (saldo − reservas ativas); migration `0026_production.sql` | `production.read`, `production.manage` (alterações exigem as duas); disponibilidade por material exige `inventory.stock.read` | [Ordens de produção](./openapi-admin-production.yaml) e [Estoque](./openapi-admin-inventory.yaml) |
| Production (Ciclo 21) | Execução: iniciar, pausar e retomar ordens e operações; consumo de material (saída valorizada pela porta do Inventory, baixando primeiro a reserva da ordem; excedente e material fora da ficha com motivo e só da disponibilidade livre), perda de material, mão de obra e máquina com snapshot da taxa (só `has_rate` na resposta), refugo e marca de retrabalho; estorno total único com motivo e chave; uso de materiais da ordem; reservas ganham `consumed_quantity` e a disponibilidade desconta só o restante; motivos `production_*` recusados na rota manual; migration `0027_production_execution.sql` | `production.read` (listas e uso de materiais), `production.manage` (transições, apontamentos e estornos; exige também a leitura) | [Ordens de produção](./openapi-admin-production.yaml), [Estoque](./openapi-admin-inventory.yaml) e [Materiais](./openapi-admin-materials.yaml) |
| Production e Costing (Ciclo 22) | Entregas de peças boas com entrada de acabado `production_output` no Inventory pelo custo padrão congelado, estorno único (saída `production_output_reversal` pelo custo médio), conclusão automática ou declarada com motivo, encerramento que libera reservas remanescentes e congela o custo real; custo real provisório/congelado com composição por componente e pendências, variação padrão × real por componente, relatórios de custo por ordem e por variante e relatório de produção por dia e variante; o relatório de estoque valorizado existente reflete o acabado; migration `0028_production_completion_costing.sql` | `production.manage` (entregas, estorno, conclusão, encerramento), `production.read` (lista de entregas e relatório de produção); custo real, variação e relatórios de custo exigem `costing.read` e `production.read` | [Ordens de produção](./openapi-admin-production.yaml), [Custos](./openapi-admin-costing.yaml) e [Estoque](./openapi-admin-inventory.yaml) |
| Inventory, Costing e Production (Ciclo 25) | Identificação das linhas: estoque valorizado (lista e consulta por item), custo por ordem, custo por variante e produção por dia trazem `sku`, `product_id` e `product_name` atuais da variante; linhas de material do estoque valorizado trazem `material_name` e `base_unit` ([ADR-025](./decisions/ADR-025-identificacao-de-variantes-e-materiais-em-listas.md)); contratos inventory 1.4.0, costing 1.2.0 e production 1.3.0, só com campos novos | Inalteradas | [Estoque](./openapi-admin-inventory.yaml), [Custos](./openapi-admin-costing.yaml) e [Ordens de produção](./openapi-admin-production.yaml) |

O mapa de papéis e permissões está definido em
[ADR-003](./decisions/ADR-003-autorizacao-equipe-auditoria.md),
[ADR-007](./decisions/ADR-007-materias-primas-e-unidades.md),
[ADR-008](./decisions/ADR-008-fornecedores-compras-recebimentos.md) e
[ADR-010](./decisions/ADR-010-cupons-notificacoes-internas.md),
[ADR-018](./decisions/ADR-018-valorizacao-estoque.md) (`inventory.costs.read`
para `owner`, `administrator`, `auditor`, `inventory_manager` e
`procurement_manager`) e
[ADR-021](./decisions/ADR-021-engenharia-do-produto.md) (`engineering.read`
para `owner`, `administrator`, `production_manager` e `auditor`;
`engineering.manage` sem o `auditor`) e
[ADR-022](./decisions/ADR-022-custeio.md) (`costing.read` para `owner`,
`administrator`, `production_manager` e `auditor`; `costing.manage` sem o
`auditor`; todo papel com `costing.read` também tem `inventory.costs.read` e
`resources.read`) e
[ADR-023](./decisions/ADR-023-producao.md) (`production.read` para `owner`,
`administrator`, `production_manager` e `auditor`; `production.manage` sem o
`auditor`); o `production_manager` também lê catálogo, materiais e estoque
(`catalog.read`, `materials.read` e `inventory.read`, P1-111) para selecionar
variantes e materiais, sem escrita nesses contextos; o `inventory_manager`
também lê o catálogo (`catalog.products.read`, P1-112) para localizar a
variante cujo saldo opera, sem `catalog.products.write`; o
`procurement_manager` não lê catálogo nem saldos. `owner` tem a
matriz completa; os demais papéis recebem somente as permissões descritas
nessas decisões. Entitlements de plano não substituem autorização.

## Evidência de segurança e isolamento

A suíte HTTP de integração cobre os contextos administrativos com identidades
e recursos de tenants distintos. Ela verifica, entre outros cenários, leitura
isolada de listagens e auditoria, rejeição de referências cruzadas em
catálogo, estoque, compras e clientes, acesso a cupons e inbox, mudança de
papel de equipe, permissões insuficientes e entradas inválidas. As constraints
tenant-scoped também são exercitadas por testes de migrations.

Alvos relevantes:

- `catalog_api`, `inventory_api`, `inventory_valuation_api`, `procurement_api`, `customer_api`,
  `promotions_notifications_api`, `operations_api`, `engineering_api` (Ciclo 18: as oito
  operações de Product Engineering com variante, versão, versão de origem, material, centro
  e máquina de outro tenant respondem `404` idêntico ao de ID inexistente) e `costing_api`
  (Ciclo 19: variante, produto, custo padrão e taxa de overhead de outro tenant respondem
  `404` idêntico ao de ID inexistente; histórico e taxa vigente de outro tenant não vazam;
  a ordem das verificações é autenticação, permissão, formato e existência) e
  `production_api` (Ciclo 20: as nove rotas de Production com ordem ou variante de outro
  tenant e a disponibilidade com material de outro tenant respondem `404` idêntico ao de ID
  inexistente, sem alterar nada; liberações concorrentes nunca reservam mais que o saldo;
  Ciclo 21: transições, apontamentos, estornos e uso de materiais com ordem, operação,
  material, colaborador, máquina ou apontamento de outro tenant respondem `404` idêntico ao
  inexistente; consumos e estornos concorrentes ou repetidos com a mesma chave gravam uma
  única vez e a soma baixada nunca passa do saldo; Ciclo 22: entregas, estorno de entrega,
  conclusão, encerramento, custo real e variação com ordem ou entrega de outro tenant
  respondem `404` idêntico ao inexistente, e os relatórios de outro tenant vêm vazios;
  entregas simultâneas nunca passam do planejado e encerramentos simultâneos gravam um único
  snapshot);
- `team_management` (executado explicitamente no CI, inclusive o fluxo que
  depende de SMTP local);
- `migrations` e `architecture_boundaries`.

Nos cenários cobertos, os testes comparam as respostas para recursos de outro
tenant e identificadores inexistentes. Elas retornam `404` ou `403` conforme
o contrato; algumas listagens aninhadas retornam `200` com lista vazia nos
dois casos. Os fluxos transacionais testados preservam o estado quando uma
operação é rejeitada.

### Mapa da matriz cross-tenant

Os caminhos abaixo usam o prefixo `/api/v1`. `operations_api` testa recursos
estrangeiros e inexistentes, listagens com tenant forjado e criações com
tenant forjado; também compara estados antes e depois das tentativas.
Históricos de movimentos e recebimentos são populados e lidos pelo proprietário
antes da tentativa cruzada. Os demais alvos complementam essa matriz.

| Métodos e caminhos | Evidência |
| --- | --- |
| GET, POST `/admin/catalog/products`; GET, PUT `/admin/catalog/products/{product_id}`; POST `/{product_id}/activate`, `/{product_id}/archive`; GET, PUT `/{product_id}/categories` | `operations_api`, inclusive `403` sem `catalog.products.read` nas leituras do Ciclo 15; `catalog_api` cobre substituição atômica, IDs repetidos, lista vazia e substituição concorrente |
| GET, POST `/admin/catalog/products/{product_id}/variants`; PUT `/{product_id}/variants/{variant_id}` | `operations_api`: recurso e referência aninhada estrangeiros; `catalog_api`: códigos `duplicate_sku` e `duplicate_variant_combination` |
| GET, POST `/admin/catalog/categories`; PUT, DELETE `/admin/catalog/categories/{category_id}` | `operations_api`, inclusive categoria-pai estrangeira |
| POST `/admin/catalog/variants/{variant_id}/archive`; GET, PUT `/admin/catalog/variants/{variant_id}/price` | `operations_api` |
| GET `/admin/inventory/low-stock/variants`, `/admin/inventory/low-stock/materials` | `operations_api` |
| GET `/admin/inventory/variants/{variant_id}/stock`; GET, POST `/{variant_id}/movements`; GET, PUT, DELETE `/{variant_id}/low-stock-threshold` | `operations_api` |
| GET `/admin/inventory/materials/{material_id}/stock`; GET, POST `/{material_id}/movements`; GET, PUT, DELETE `/{material_id}/low-stock-threshold` | `operations_api` |
| GET `/admin/inventory/valuation`; GET `/admin/inventory/variants/{variant_id}/valuation` e `/materials/{material_id}/valuation`, `/valuation/entries`; POST `/opening-valuation`, `/revaluations` dos dois tipos | `operations_api` e `inventory_valuation_api` |
| GET `/admin/materials/units` | `operations_api`: catálogo global igual para dois tenants, com autenticação obrigatória |
| GET, POST `/admin/materials/categories`; PUT, DELETE `/admin/materials/categories/{category_id}` | `operations_api` |
| GET, POST `/admin/materials`; GET, PUT `/admin/materials/{material_id}`; PUT `/{material_id}/status` | `operations_api`, inclusive categoria estrangeira em criação e alteração |
| GET, POST `/admin/materials/{material_id}/conversions`; DELETE `/{material_id}/conversions/{unit_code}` | `operations_api` |
| GET, POST `/admin/procurement/suppliers`; GET, PUT `/admin/procurement/suppliers/{supplier_id}`; PUT `/{supplier_id}/status` | `operations_api` |
| GET, POST `/admin/procurement/orders`; GET `/admin/procurement/orders/pending`, `/admin/procurement/orders/{order_id}` | `operations_api`, inclusive fornecedor e material estrangeiros |
| POST `/admin/procurement/orders/{order_id}/approve`, `/{order_id}/cancel`; GET, POST `/{order_id}/receipts` | `operations_api` |
| GET, POST `/admin/customers`; GET, PUT `/admin/customers/{customer_id}`; POST `/{customer_id}/anonymize` | `customer_api` |
| GET, POST `/admin/coupons`; GET, PUT, DELETE `/admin/coupons/{coupon_id}` | `promotions_notifications_api` |
| GET `/admin/notifications`; PUT `/admin/notifications/{notification_id}/read` | `promotions_notifications_api`, incluindo outro destinatário |
| GET `/admin/audit/events` | `operations_api` |
| GET `/identity`; PUT `/identity/tenant`; GET `/identity/team`; PUT `/identity/team/{user_id}/role` | `team_management` e `operations_api`: memberships, seleção negada e papel estrangeiro |
| GET `/admin/inventory/materials/{material_id}/availability` | `production_api` e `inventory_api` (Ciclo 20) |
| GET, POST `/admin/production/orders`; GET, PUT `/admin/production/orders/{order_id}`; POST `/{order_id}/refresh-specification`, `/{order_id}/plan`, `/{order_id}/release`, `/{order_id}/cancel`; GET `/{order_id}/availability` | `production_api` (Ciclo 20): ordem e variante estrangeiras, lista vazia para outro tenant, permissões e `401` sem sessão |
| POST `/admin/production/orders/{order_id}/start`, `/pause`, `/resume`; POST `/{order_id}/operations/{operation_id}/start`, `/pause`, `/resume`, `/complete`; GET, POST `/{order_id}/material-consumptions`, `/material-losses`, `/labor-entries`, `/machine-entries`, `/scrap-entries`; POST `/{order_id}/{tipo}/{entry_id}/reverse`; GET `/{order_id}/material-usage` | `production_api` (Ciclo 21): ordem, operação, material, recurso e apontamento estrangeiros, permissões do `auditor` (só leitura) e `401` sem sessão |
| GET, POST `/admin/production/orders/{order_id}/outputs`; POST `/{order_id}/outputs/{entry_id}/reverse`, `/{order_id}/complete`, `/{order_id}/close`; GET `/admin/costing/production-orders/{order_id}/actual-cost`, `/variance` | `production_api` (Ciclo 22, `completion::other_tenants_cannot_reach_outputs_costs_or_reports`): ordem em produção e ordem encerrada de outro tenant respondem `404` idêntico ao inexistente, sem alterar nada |
| GET `/admin/production/reports/output`; GET `/admin/costing/reports/production-orders`, `/admin/costing/reports/variants` | `production_api` (Ciclo 22): relatórios de outro tenant vêm vazios; `403` sem `production.read` ou sem `costing.read`; período acima de 366 dias → `422` |
| POST `/identity/invitations`; POST `/identity/invitations/accept` | `team_management`: tenant forjado, destinatário incorreto, token inexistente e aceitação autorizada |

Login, logout e recuperação de senha são operações de identidade ou sessão,
sem recurso administrativo identificado por tenant; healthchecks são públicos.
Suas regras são verificadas pelos testes de identidade, recuperação e
`rate_limit_api`, não por uma comparação de IDs cross-tenant.

### Revisão de autorização e entradas

Os casos de uso administrativos verificam as permissões dos respectivos
contextos; recebimento de compras também exige permissão de ajuste de estoque.
Os testes HTTP exercitam, entre outros, negação de alteração de papéis,
cadastro de cupons e ajustes de estoque por perfis sem permissão. A suíte
verifica rejeição de entradas inválidas e preservação do estado em cenários
como atualização conflitante de cliente, recebimento de compra com falha e
tentativas cross-tenant. Isso documenta os cenários testados, não uma prova
formal para todas as combinações possíveis de entradas.

Revisão do Ciclo 22 (escopo industrial, P1-110): as rotas novas de Production
exigem `production.manage` para entregas, estorno, conclusão e encerramento e
`production.read` para a lista de entregas e o relatório de produção; custo
real, variação e relatórios de custo exigem `costing.read` e `production.read`,
verificados antes da validação. Nenhuma resposta de Production traz custo
(verificado nos testes de entrega, conclusão, encerramento e no fluxo ponta a
ponta). Dados pessoais de colaboradores continuam só nas rotas de Resources: as
linhas de mão de obra do custo real trazem apenas `employee_id`. Nenhum log
novo foi introduzido e nenhum corpo de requisição é registrado. O fluxo compra
→ recebimento → ficha → custo padrão → ordem → liberação → apontamentos →
entregas → encerramento → custo real e variação é coberto por
`production_api::completion::purchase_to_actual_cost_flow_matches_the_hand_calculation`.

## Logs, dados pessoais, segredos e ambientes

- O log HTTP registra método e request ID gerado pelo servidor; não registra
  corpo, cabeçalho `Authorization`, tokens, senhas ou payloads de clientes.
- A configuração representa credenciais como `Secret`, cuja implementação de
  `Debug` as redige. `.env` e arquivos locais de ambiente são ignorados pelo
  Git; `.env.example` contém apenas valores de desenvolvimento.
- Staging e produção recebem configuração por ambiente; o envio SMTP fica
  desabilitado fora do ambiente local até aprovação de provedor.
- Consultas de auditoria omitem motivo livre e payloads que poderiam conter
  PII ou segredos. A leitura é tenant-scoped e requer `audit.read`.
- Migrations e constraints usam escopo de tenant para dados de negócio e
  referências entre entidades.

### Rate limiting

O limite é de 30 requisições por minuto e por IP da conexão direta, com cota
separada para login, solicitação e confirmação de recuperação de senha e
aceitação de convite. Contadores são atômicos e compartilhados no PostgreSQL.
O excesso retorna `429` com `Retry-After`; indisponibilidade do banco ou falta
de endereço da conexão retorna `503`.

Desde o Ciclo 14, o IP original atrás de proxy é reconhecido somente a partir
de `TRUSTED_PROXIES`, e login e pedido de redefinição também têm limite de 10
requisições por minuto por e-mail. A política ainda não substitui mitigação de
ataques distribuídos na borda. Os detalhes estão em
[ADR-012](./decisions/ADR-012-limitacao-autenticacao.md) e
[ADR-015](./decisions/ADR-015-endurecimento-seguranca-admin.md).

## Validações executadas

Após a ampliação da matriz em 14/12/2026, as verificações abaixo foram executadas
localmente com PostgreSQL dedicado e serviços locais SeaweedFS e MailCatcher.
As migrations, incluindo `0018`, também foram aplicadas em uma base dedicada
recém-criada.

| Verificação | Resultado |
| --- | --- |
| `cargo fmt --all -- --check` | Passou |
| `cargo clippy --all-targets --locked -- -D warnings` | Passou |
| `cargo check --locked` | Passou |
| `cargo test --locked` | 112 passaram; 3 cenários opt-in ficaram ignorados nesta execução |
| Fluxo de equipe/tenant via MailCatcher | Passou (1 teste opt-in executado) |
| Recuperação de senha via MailCatcher | Passou (1 teste opt-in executado) |
| Readiness com PostgreSQL e SeaweedFS | Passou (1 teste opt-in executado) |
| `cargo audit` | Passou; sem vulnerabilidades reportadas |
| `bash scripts/test-compose-persistence.sh` | Passou; healthchecks e persistência de PostgreSQL/S3 verificados |
| `cargo test --locked --test rate_limit_api` | Passou em três execuções adicionais, incluindo concorrência entre instâncias |

O workflow [CI da PR #73](https://github.com/warubert/fdc_backend/actions/runs/49308144999),
executado sobre o commit de entrega `1ab94cc` e concluído em 14/12/2026,
passou nos três jobs: **Format and check**, **Tests** e **Security audit**.
O job de testes inclui migrations, smoke test Compose e os três cenários
opt-in. A PR foi integrada a `main` pelo merge `85147d5`. Esta atualização
documental posterior não altera o código testado.

Para repetir, configure `.env` conforme `.env.example`, mantenha os serviços
locais ativos e direcione `DATABASE_URL` e `TEST_DATABASE_URL` para uma base
dedicada vazia. Depois execute os comandos acima; os comandos dos cenários
opt-in e do smoke test Compose estão reproduzidos no [README](../README.md).

### Validações do Ciclo 22 (17/12/2026)

Executadas localmente com PostgreSQL dedicado (`fdc_backend_test`), SeaweedFS e
MailCatcher do Compose, sobre a árvore de trabalho do Ciclo 22 (migration
`0028_production_completion_costing.sql`).

| Verificação | Resultado |
| --- | --- |
| `cargo fmt --all -- --check` | Passou |
| `cargo clippy --all-targets --locked -- -D warnings` | Passou |
| `cargo check --locked` | Passou |
| `cargo test --locked` | 599 passaram, 0 falharam; 4 cenários opt-in ignorados (executados abaixo) |
| `cargo test --locked --test team_management -- --ignored` | 2 passaram |
| `cargo test --locked --lib password_reset_flows_through_local_mailcatcher -- --ignored` | 1 passou |
| `cargo test --locked --lib readiness_returns_ok_with_postgres_and_seaweedfs -- --ignored` | 1 passou |
| `cargo audit` | Passou; sem vulnerabilidades reportadas |
| `python scripts/validate-openapi.py` | Passou; todos os contratos `docs/openapi-*.yaml` válidos |

## Checklist de início do frontend Admin

- [ ] Consumir somente os contratos OpenAPI acima sob o prefixo `/api/v1`.
- [ ] Fazer login administrativo com bearer token e tratar expiração/revogação
  como `401`; não persistir credenciais ou tokens em logs.
- [ ] Desde o Ciclo 13 ([ADR-014](./decisions/ADR-014-sessao-renovavel-refresh-cookie.md)):
  chamar login, refresh e logout com credenciais incluídas, renovar o JWT de
  15 minutos por `POST /api/v1/auth/refresh` de forma serializada entre todas as
  abas (por exemplo, com `navigator.locks`), pois renovações simultâneas do mesmo
  cookie são tratadas como reuso e encerram a sessão, e manter o
  frontend *same-site* com a API para o cookie HttpOnly ser enviado.
- [ ] Selecionar o tenant por `PUT /api/v1/identity/tenant`; não enviar
  `tenant_id` como autoridade em consultas ou mutações de negócio.
- [ ] Usar as permissões dos ADRs para orientar a experiência, mantendo o
  backend como autoridade final; tratar `403` e `404` sem inferir existência
  cross-tenant.
- [ ] Tratar `409`, `422` e `503` conforme o schema de erro comum; não repetir
  mutações sem respeitar as regras de idempotência e `Idempotency-Key` quando
  exigido.
- [ ] Tratar `429` e respeitar `Retry-After` nas operações de autenticação
  sujeitas a rate limiting (por IP e, em login e redefinição, por e-mail).
- [ ] Desde o Ciclo 15 ([ADR-016](./decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md)):
  ler o produto por `GET /api/v1/admin/catalog/products/{product_id}` e as
  categorias associadas por `GET .../products/{product_id}/categories` (lista
  completa, sem paginação) antes de enviar a substituição completa no `PUT`;
  tratar `409` de variantes pelos códigos `duplicate_sku` e
  `duplicate_variant_combination`, com fallback pelo status.
- [ ] Desde o Ciclo 14: oferecer remoção de membro ao proprietário por
  `DELETE /api/v1/identity/team/{user_id}` e não paginar além de `offset`
  10.000.
- [ ] Respeitar paginação, estados e tipos decimais descritos nos contratos;
  valores monetários e quantidades decimais são transmitidos como strings
  exatas quando especificado.
- [ ] Gerar ou validar o cliente HTTP a partir dos OpenAPI e executar testes
  contra ambiente local; não adicionar telas ao escopo deste ciclo.

## Limitações e próximas decisões

- A Parte 2 ainda precisa entregar a loja pública, identidade de consumidor,
  carrinho, checkout e pedidos. O resgate de cupons permanece fora da Parte 1.
- Recuperação de senha e convites usam MailCatcher somente localmente; produção
  permanece sem sender até aprovação de provedor. Desde o Ciclo 26
  ([ADR-026](./decisions/ADR-026-email-de-recuperacao-com-link-em-portugues.md)),
  os e-mails estão em português, e o de recuperação traz o link
  `{ADMIN_APP_URL}/redefinir-senha?token={token}` quando `ADMIN_APP_URL` está
  configurada, além do token em texto.
- Antes da exposição pública, definir terminação TLS, a lista exata de
  `TRUSTED_PROXIES` da borda e a mitigação de ataques distribuídos.
- Transferência de propriedade e desativação global de usuário continuam sem
  política; a remoção de membro do Ciclo 14 é por loja.
- Gateways, webhooks, pagamentos, frete, e-mail/SMS e frontend não fazem parte
  desta entrega.
