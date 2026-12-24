# ADR-011: Consultas operacionais e fronteiras entre contextos

## Status

Accepted

## Contexto

O Ciclo 11 entrega consultas administrativas para operação, compras pendentes
e auditoria. As respostas precisam permitir paginação e filtros sem introduzir
um modelo de leitura acoplado a uma tela nem fazer um contexto consultar tabelas
privadas de outro. As operações de estoque, recebimento, notificações e
auditoria também precisam preservar sua atomicidade PostgreSQL existente.

## Decisões

### Contratos de consulta

- As listagens existentes de produtos e matérias-primas permanecem como
  consultas dos contextos `Catalog` e `Materials`. Seus contratos retornam
  somente dados de cadastro, aceitam `limit` (padrão 25, máximo 100), `offset`
  (padrão 0) e o filtro opcional `status` (`draft`, `active` ou `archived` para
  produtos; `active` ou `inactive` para matérias-primas). Usam ordenação
  estável definida pelo contexto.
- `Inventory` expõe `GET /api/v1/admin/inventory/low-stock/variants` e
  `GET /api/v1/admin/inventory/low-stock/materials`. Ambos exigem
  `inventory.stock.read`, retornam somente itens com limiar configurado cujo
  estado atual é baixo, agregam a quantidade no escopo do tenant e paginam por
  ID crescente. A resposta contém o ID do item, limiar e quantidade atual; não
  contém nomes de produto/material pertencentes a outros contextos. Valores de
  matérias-primas são strings decimais exatas na unidade-base.
- `Procurement` expõe `GET /api/v1/admin/procurement/orders/pending`, que exige
  `procurement.orders.read`. “Pendente” significa pedido `approved` ou
  `partially_received` com recebimento ainda em aberto; drafts, pedidos
  recebidos e cancelados não entram. `supplier_id` e `material_id` são filtros
  opcionais, ambos limitados ao tenant autorizado. A ordenação é por criação
  decrescente e ID como desempate estável; a paginação segue o limite padrão de
  25, máximo 100, e offset padrão 0.
- `Identity` expõe `GET /api/v1/admin/audit/events`, limitado ao tenant ativo e
  à permissão `audit.read`. Os filtros opcionais `action` e `entity_type`
  aceitam somente valores registrados no contrato. A listagem é ordenada por
  instante UTC decrescente e ID crescente como desempate, com `limit` de 25
  (máximo 100) e `offset` de 0 por padrão.
- A resposta de auditoria contém somente ID do evento, ID do ator, ação,
  tipo/ID da entidade e instante UTC. Não retorna `reason`, payloads, e-mails,
  tokens, senhas ou outros campos livres que possam conter PII/segredos. A
  trilha continua append-only e não possui endpoint de alteração/exclusão.
- As consultas usam os índices tenant-first existentes de pedidos/itens e de
  auditoria. Índices tenant-first são adicionados para filtrar produtos por
  status e para consultar limiares atualmente baixos de variantes e matérias-
  primas.

### Fronteiras entre contextos

- `Catalog` passa a fornecer a verificação de variante a `Inventory` por um
  adapter interno que recebe a conexão PostgreSQL já aberta. A consulta e a
  mutação de saldo continuam na mesma transação do adapter `Inventory`.
- `Materials` fornece a validação/lock do material por adapter interno
  connection-scoped a `Inventory` e `Procurement`. A leitura de `status` fica
  no contexto dono e a trava compartilhada permanece na transação que protege
  o ajuste de limiar, movimento, criação ou aprovação da compra.
- `Identity` fornece adapters internos para gravar eventos de auditoria na
  transação do contexto de origem e para listar membros do tenant. `Inventory`
  e `Promotions` não escrevem diretamente em `audit_events`; `Notifications`
  não consulta diretamente `memberships`.
- Esses contratos existem somente na infraestrutura interna do monólito.
  `sqlx::PgConnection` não é exposto a domínio, casos de uso nem apresentação;
  a conexão compartilhada serve para preservar atomicidade e locks no
  PostgreSQL. FKs compostas continuam protegendo o tenant em cada referência.
- Um teste arquitetural impede que os adapters de origem voltem a consultar
  diretamente essas tabelas privadas.

## Consequências

- Os endpoints operacionais retornam identificadores e valores do seu contexto
  dono; a composição de nomes/cadastros permanece explícita via APIs de cada
  contexto, sem joins de apresentação que atravessem fronteiras. Exceção
  registrada no [ADR-025](ADR-025-identificacao-de-variantes-e-materiais-em-listas.md):
  as listas de estoque valorizado, custo e produção trazem os rótulos atuais de
  variante e material, lidos em lote pelas portas dos contextos donos.
- A consulta de auditoria não revela motivos livres, mesmo quando registrados
  por ações anteriores.
- Mudanças futuras em status, filtros ou novos tipos de evento precisam
  atualizar o contrato OpenAPI, validação da aplicação e esta decisão.
- Consultas entre contextos que exijam consistência transacional devem usar um
  adapter interno connection-scoped equivalente, e não SQL privado duplicado
  no contexto consumidor.
