# Relatório de saída — Parte 1: Backend administrativo

**Status:** Ciclo 12 concluído para o escopo da Parte 1; matriz cross-tenant,
validações locais e CI da PR de entrega aprovadas. Em 26/12/2026 a
[simplificação do modelo](./plano_simplificacao.md)
([ADR-027](./decisions/ADR-027-simplificacao-do-modelo.md)) removeu recursos
produtivos, ficha técnica, custeio, produção e valorização do estoque e
redefiniu produto e variante. Os ciclos R1 a R8 estão refletidos neste
relatório.
**Escopo:** APIs administrativas da Parte 1; não inclui frontend, checkout ou
integrações externas de pagamento.

## APIs disponíveis

As rotas administrativas de negócio usam `/api/v1` e resolvem o tenant ativo
pela sessão autenticada. Login e recuperação de senha são exceções públicas.
Os contratos e exemplos estão nos documentos OpenAPI:

| Contexto | Superfície | Permissões principais | Contrato |
| --- | --- | --- | --- |
| Identity | Login, logout, recuperação de senha, identidade, seleção de tenant, equipe e auditoria | `team.read`, `team.manage`, `audit.read` | [Identidade e auditoria](./openapi-admin-identity.yaml) |
| Catalog | Produtos (com descrição e preço), categorias e variantes (com nome, preço próprio opcional e estoque atual); preço efetivo nas respostas; materiais, custos, custo calculado e margem da variante; fotos da variante e foto opcional do produto no object storage | `catalog.products.read`, `catalog.products.write` | [Catálogo](./openapi-admin-catalog.yaml) |
| Inventory | Estoque, movimentos, estoque da variante pela quantidade desejada, limiares e consultas de baixo estoque (sem valorização desde o ciclo R2, ADR-027) | `inventory.stock.read`, `inventory.stock.adjust` | [Estoque](./openapi-admin-inventory.yaml) |
| Materials | Categorias, matérias-primas, unidades, conversões, custo unitário (último recebimento ou edição manual) e foto opcional no object storage | `materials.read`, `materials.manage` | [Matérias-primas](./openapi-admin-materials.yaml) |
| Procurement | Fornecedores, compras, aprovações e recebimentos | `procurement.orders.read`, `procurement.orders.manage`; recebimento também exige `inventory.stock.adjust` | [Compras](./openapi-admin-procurement.yaml) |
| Customers | Cadastro, consulta, atualização e anonimização | `customers.read`, `customers.manage` | [Clientes](./openapi-admin-customers.yaml) |
| Promotions | CRUD e arquivamento de cupons | `promotions.read`, `promotions.manage` | [Cupons](./openapi-admin-promotions.yaml) |
| Notifications | Inbox e marcação de leitura | `notifications.read` | [Notificações](./openapi-admin-notifications.yaml) |

O mapa de papéis e permissões está definido em
[ADR-003](./decisions/ADR-003-autorizacao-equipe-auditoria.md),
[ADR-007](./decisions/ADR-007-materias-primas-e-unidades.md),
[ADR-008](./decisions/ADR-008-fornecedores-compras-recebimentos.md),
[ADR-010](./decisions/ADR-010-cupons-notificacoes-internas.md) e
[ADR-027](./decisions/ADR-027-simplificacao-do-modelo.md) (remoção do papel
`production_manager` e das permissões `resources.*`, `engineering.*`,
`costing.*`, `production.*` e `inventory.costs.read`). O `inventory_manager` também lê o catálogo
(`catalog.products.read`, P1-112) para localizar a variante cujo saldo opera,
sem `catalog.products.write`; o `procurement_manager` não lê catálogo nem
saldos. `owner` tem a matriz completa; os demais papéis recebem somente as
permissões descritas nessas decisões. Entitlements de plano não substituem
autorização.

## Evidência de segurança e isolamento

A suíte HTTP de integração cobre os contextos administrativos com identidades
e recursos de tenants distintos. Ela verifica, entre outros cenários, leitura
isolada de listagens e auditoria, rejeição de referências cruzadas em
catálogo, estoque, compras e clientes, acesso a cupons e inbox, mudança de
papel de equipe, permissões insuficientes e entradas inválidas. As constraints
tenant-scoped também são exercitadas por testes de migrations.

Alvos relevantes:

- `catalog_api`, `inventory_api`, `procurement_api`, `customer_api`,
  `promotions_notifications_api` e `operations_api`;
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
| POST `/admin/catalog/variants/{variant_id}/archive` | `operations_api`; `catalog_api` cobre a edição cruzada de variante com preço (`404` sem alterar o preço estrangeiro) |
| GET `/admin/inventory/low-stock/variants`, `/admin/inventory/low-stock/materials` | `operations_api` |
| GET `/admin/inventory/variants/{variant_id}/stock`; GET, POST `/{variant_id}/movements`; GET, PUT, DELETE `/{variant_id}/low-stock-threshold` | `operations_api` |
| GET, PUT `/admin/catalog/variants/{variant_id}/costs` (materiais e custos, ciclo R5) | `catalog_api::variant_costs_are_calculated_from_material_costs`: variante estrangeira responde `404` na leitura e na edição, e material estrangeiro na ficha responde `404` |
| GET, POST, PUT `/admin/catalog/variants/{variant_id}/photos`; GET, DELETE `/{variant_id}/photos/{photo_id}` (fotos, ciclo R6) | `catalog_api::variant_photos_are_stored_in_object_storage` (opt-in com SeaweedFS, na CI): variante estrangeira responde `404` na listagem, no envio e na reordenação sem gravar objeto; foto acessada ou removida por outra variante responde `404` |
| PUT `/admin/inventory/variants/{variant_id}/stock` (estoque desejado, ciclo R4) | `inventory_api::variant_stock_is_set_to_a_desired_quantity`: variante estrangeira responde `404` sem alterar saldo; repetição idempotente, conflito de chave e pedidos concorrentes |
| GET `/admin/inventory/materials/{material_id}/stock`; GET, POST `/{material_id}/movements`; GET, PUT, DELETE `/{material_id}/low-stock-threshold` | `operations_api` |
| GET `/admin/materials/units` | `operations_api`: catálogo global igual para dois tenants, com autenticação obrigatória |
| GET, POST `/admin/materials/categories`; PUT, DELETE `/admin/materials/categories/{category_id}` | `operations_api` |
| GET, POST `/admin/materials`; GET, PUT `/admin/materials/{material_id}`; PUT `/{material_id}/status`, `/{material_id}/unit-cost` | `operations_api`, inclusive categoria estrangeira em criação e alteração; `procurement_api`: custo de material estrangeiro responde `404` |
| GET, POST `/admin/materials/{material_id}/conversions`; DELETE `/{material_id}/conversions/{unit_code}` | `operations_api` |
| GET, PUT, DELETE `/admin/catalog/products/{product_id}/photo` (foto do produto, ciclo R8) | `catalog_api::product_photo_is_stored_in_object_storage` (opt-in com SeaweedFS, na CI): produto estrangeiro responde `404` no envio, na leitura e na remoção sem gravar objeto; quem só lê o catálogo recebe `403` ao trocar ou remover |
| GET, PUT, DELETE `/admin/materials/{material_id}/photo` (foto, ciclo R8) | `materials_api::material_photo_is_stored_in_object_storage` (opt-in com SeaweedFS, na CI): material estrangeiro responde `404` no envio, na leitura e na remoção sem gravar objeto; quem só lê materiais recebe `403` ao trocar ou remover |
| GET, POST `/admin/procurement/suppliers`; GET, PUT `/admin/procurement/suppliers/{supplier_id}`; PUT `/{supplier_id}/status` | `operations_api` |
| GET, POST `/admin/procurement/orders`; GET `/admin/procurement/orders/pending`, `/admin/procurement/orders/{order_id}` | `operations_api`, inclusive fornecedor e material estrangeiros |
| POST `/admin/procurement/orders/{order_id}/approve`, `/{order_id}/cancel`; GET, POST `/{order_id}/receipts` | `operations_api` |
| GET, POST `/admin/customers`; GET, PUT `/admin/customers/{customer_id}`; POST `/{customer_id}/anonymize` | `customer_api` |
| GET, POST `/admin/coupons`; GET, PUT, DELETE `/admin/coupons/{coupon_id}` | `promotions_notifications_api` |
| GET `/admin/notifications`; PUT `/admin/notifications/{notification_id}/read` | `promotions_notifications_api`, incluindo outro destinatário |
| GET `/admin/audit/events` | `operations_api` |
| GET `/identity`; PUT `/identity/tenant`; GET `/identity/team`; PUT `/identity/team/{user_id}/role` | `team_management` e `operations_api`: memberships, seleção negada e papel estrangeiro |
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

### Validações da simplificação

As validações de cada ciclo da simplificação ficam no
[plano de simplificação](./plano_simplificacao.md). Desde o ciclo R6 há um
quarto cenário opt-in na CI: as fotos da variante com PostgreSQL e SeaweedFS
(`catalog_api::variant_photos_are_stored_in_object_storage`). Desde o ciclo R8
há mais dois: a foto do produto
(`catalog_api::product_photo_is_stored_in_object_storage`) e a foto do material
(`materials_api::material_photo_is_stored_in_object_storage`).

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
- [ ] Desde a simplificação ([ADR-027](./decisions/ADR-027-simplificacao-do-modelo.md)):
  aplicar as mudanças de [frontend_simplificacao.md](./frontend_simplificacao.md).

## Limitações e próximas decisões

- A Parte 2 ainda precisa entregar a loja pública, identidade de consumidor,
  carrinho, checkout e pedidos. O resgate de cupons permanece fora da Parte 1.
  O plano da Parte 2 já descreve o pedido com vários itens (produto,
  variante, quantidade e snapshot do preço), conforme o ADR-027.
- As fotos da variante e as fotos do produto e do material são servidas só por
  rotas administrativas autenticadas.
  A forma pública de servi-las (rota pública ou URL assinada) será decidida na
  Parte 2 (P2-12).
- O custo da variante é uma estimativa calculada na leitura com o custo atual
  dos materiais. Não há histórico de custo nem custo real de produção
  (ADR-027).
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
