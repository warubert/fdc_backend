# ADR-006: Estoque de produtos acabados

## Status

Accepted. Alterado pelo [ADR-035](ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md): motivo `sale`, só gerado pela expedição, e
documento de origem no movimento.

## Contexto

O Ciclo 6 da Parte 1 adiciona consulta e movimentação administrativa de estoque
de produtos acabados. O modelo deve registrar cada alteração, impedir saldo
negativo e manter o escopo do tenant, sem antecipar reservas de checkout,
recebimentos de compras ou estoque de matérias-primas.

## Decisões

- O saldo de produto acabado é contado em unidades inteiras. Frações,
  conversões e unidades de embalagem não são suportadas neste ciclo.
- Cada tenant tem exatamente um local de estoque padrão, chamado `Principal`.
  A migration cria esse local para tenants existentes e o cria automaticamente
  quando um novo tenant é inserido. Não há API para administrar locais neste
  ciclo.
- Saldo negativo é proibido. Entradas e saídas usam quantidade inteira positiva;
  ajustes usam uma diferença inteira, não nula, positiva ou negativa. Toda
  operação que deixaria o saldo negativo é rejeitada atomicamente.
- Entrada, saída e ajuste manual são tipos distintos de movimento. Cada
  movimento exige um motivo categorizado entre `opening_stock`,
  `inventory_count`, `damage`, `loss`, `internal_use`, `return` e `other`.
  A observação é opcional, exceto para `other`, quando é obrigatória.
- O movimento é append-only e registra tenant, local, variante, ator,
  diferença de quantidade, motivo, observação opcional, saldo resultante e
  instante UTC. O saldo atual é mantido na mesma transação que grava o
  movimento. Uma sequência persistida ordena o histórico na mesma ordem
  serializada pelo saldo, inclusive quando operações concorrem.
- A criação de movimento exige uma chave UUID de idempotência, única por
  tenant. Repetir a mesma chave e os mesmos dados retorna o movimento original;
  reutilizar a chave com dados diferentes retorna conflito.
- Consultas e mutações sempre recebem o tenant autorizado pelo backend.
  Constraints compostas impedem referências cruzadas entre tenants e índices
  começam pelo tenant para suportar os filtros administrativos.
- Reservas, baixas de checkout, recebimentos de Procurement, transferências,
  múltiplos locais e movimentos de matérias-primas permanecem fora deste ciclo.

## Consequências

- Saldo e histórico podem ser consultados por variante no único local do tenant;
  os movimentos mantêm a evidência do saldo após cada alteração.
- A atualização concorrente do saldo precisa ser serializada no PostgreSQL e
  testada com operações simultâneas.
- Alterar a granularidade ou permitir saldo negativo exigirá decisão e migration
  explícitas. Habilitar múltiplos locais exigirá remover a unicidade por tenant
  e definir políticas de transferência.
- `Inventory` permanece dono de saldo e movimentos; `Catalog` continua dono da
  identidade da variante.

## Alternativas consideradas

- Permitir frações: rejeitado neste ciclo porque produtos acabados são unidades
  comerciais discretas e não há requisito de fracionamento.
- Permitir saldo negativo: rejeitado; entradas/saídas incorretas devem ser
  corrigidas por movimento auditável, não por dívida de estoque.
- Iniciar com múltiplos locais administráveis: adiado para evitar introduzir
  gestão de depósitos sem necessidade do MVP.
- Alterar diretamente o saldo sem movimento: rejeitado por eliminar a
  rastreabilidade exigida pelo plano.
