# ADR-017: Escopo industrial na Parte 1

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** O escopo descrito aqui foi removido do sistema; o texto abaixo fica como histórico.

Accepted. Emenda a seção de escopo da constituição do projeto (versão 1.1.0)
e o plano da Parte 1 (Ciclos 16 a 22).
Papéis e permissões de Resources (incluindo `production_manager` e o acesso
restrito a dados de colaboradores) decididos no
[ADR-019](ADR-019-recursos-produtivos.md) (Ciclo 17).
Ficha técnica e roteiro versionados por variante, incluindo as permissões
`engineering.read` e `engineering.manage`, decididos no
[ADR-021](ADR-021-engenharia-do-produto.md) (Ciclo 18).
Custo estimado, custo padrão, política de overhead e as permissões de custeio
`costing.read` e `costing.manage` decididos no [ADR-022](ADR-022-custeio.md)
(Ciclo 19).
Ordens de produção, reservas de materiais no Inventory, políticas de execução e
conclusão e as permissões de produção `production.read` e `production.manage`
decididas no [ADR-023](ADR-023-producao.md) (Ciclo 20).

## Contexto

O plano original deixava produção, ficha técnica (BOM) e custeio industrial
fora do MVP (arquitetura, Fases 4 e 5). A Parte 1 entregou catálogo, estoque de
produtos acabados, matérias-primas, compras e recebimentos, mas nada vincula
matéria-prima e quantidade a um produto e o estoque não tem valor. Sem isso não
é possível calcular quanto custa cada produto nem controlar a fabricação, que é
o uso pedido para a operação de moda.

As decisões de produto deste ADR foram tomadas pelo usuário na sessão de
clarificação de 2026-12-15 (`specs/001-industrial-scope-valuation/spec.md`).

## Decisões

### Contextos donos e portas

- **Product Engineering** (arquitetura §5.9) é dono da ficha técnica e do
  roteiro por variante, versionados. Lê variantes do Catalog, materiais e
  conversões do Materials e recursos do Resources por portas.
- **Resources** (§5.10) é dono de colaboradores, funções, centros de trabalho,
  máquinas e suas taxas com vigência.
- **Production** (§5.11) é dono das ordens de produção, operações, consumo
  real, apontamentos de mão de obra e máquina, perdas e conclusão. Solicita
  reservas, consumos e entradas ao Inventory por porta; não escreve em tabelas
  de estoque.
- **Costing** (§5.12) é dono do custo estimado, padrão e real, da política de
  overhead e dos snapshots de custo. Lê custo médio do Inventory, taxas do
  Resources e a ficha do Product Engineering por portas; não escreve neles.
- **Inventory** (§5.8) continua dono de saldos e movimentos e passa a ser
  dono também da valorização do estoque (custo médio e valor, ADR-018), das
  reservas de materiais para produção e dos movimentos de consumo e de entrada
  de produção.
- Procurement continua dono do custo de aquisição e o entrega ao Inventory no
  recebimento (ADR-008, alterado pelo ADR-018). Pricing continua dono do preço;
  custo e preço continuam conceitos distintos.

### Ordem dos ciclos

| Ciclo | Entrega |
| ----- | ------- |
| 16 | Decisões de escopo e valorização do estoque (P1-75 a P1-80) |
| 17 | Recursos produtivos (P1-81 a P1-84) |
| 18 | Ficha técnica e roteiro versionados por variante (P1-85 a P1-89) |
| 19 | Custo estimado e custo padrão (P1-90 a P1-94) |
| 20 | Ordens de produção: planejamento e reserva (P1-95 a P1-99) |
| 21 | Execução da produção e apontamentos (P1-100 a P1-104) |
| 22 | Conclusão, custo real e fechamento do escopo industrial (P1-105 a P1-110) |

Cada ciclo depende dos anteriores e só começa depois do gate do ciclo
anterior.

### Permissões e papéis

- Este ciclo cria uma única permissão nova, `inventory.costs.read`, separada
  das permissões de leitura de estoque e de catálogo. Ela é concedida a
  `owner`, `administrator`, `auditor`, `inventory_manager` e
  `procurement_manager`. Regras de uso: ADR-018.
- Papéis e permissões futuros (por exemplo `production_manager`, gestão de
  recursos, acesso restrito a dados de colaboradores e permissões de ficha
  técnica e de custeio) são decididos nos ADRs de cada ciclo: P1-81
  (Resources), P1-85 (Product Engineering), P1-90 (Costing) e P1-95
  (Production). Nenhum papel novo é criado neste ciclo.
- Como no ADR-003, papéis e permissões são definidos no código; o cliente não
  envia permissões.

### O que continua fora da Parte 1

- Sugestão de compra / MRP.
- Agenda de capacidade finita (sequenciamento por capacidade).
- Facção / terceirização de etapas de produção.
- Controle de lote e número de série.
- Contabilidade e fiscal (lançamentos contábeis, custo fiscal, emissão de
  documentos).

### Relação com a Parte 2

A Parte 2 só começa depois dos gates dos Ciclos 16 a 22. As APIs da Parte 1 já
entregues continuam estáveis; mudanças incompatíveis precisam ser
documentadas.

## Consequências

- A Parte 1 cresce sete ciclos e a Parte 2 é adiada até o gate do Ciclo 22.
- Custos ficam disponíveis apenas em rotas administrativas, com permissão
  própria; rotas públicas da Parte 2 não podem expor custo (ADR-018).
- Os ciclos seguintes herdam a valorização do Inventory como fonte do custo
  dos materiais e não precisam recalcular custo a partir de pedidos de compra.

## Alternativas consideradas

- **Manter produção e custeio fora do MVP** (decisão anterior): rejeitada,
  porque o custo por produto e o controle da fabricação são necessários antes
  da venda pública.
- **Começar a Parte 2 em paralelo aos Ciclos 16 a 22**: rejeitada; o usuário
  decidiu que a Parte 2 depende desses gates, o que evita mudar contratos de
  estoque e custo enquanto a loja pública é construída.
- **Contexto Costing dono do custo médio do estoque**: rejeitada; exigiria dois
  donos para a mesma linha de saldo e dois locks (ADR-018, alternativas).
- **Incluir MRP, capacidade finita, facção, lote/série ou contabilidade**:
  rejeitada por ampliar o escopo sem requisito aprovado; ficam para decisão
  futura.
- **Definir agora todos os papéis de produção**: adiada para os ADRs de cada
  ciclo, quando as operações e os dados envolvidos estiverem especificados.
