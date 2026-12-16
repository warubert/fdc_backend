# ADR-007: Matérias-primas, unidades e estoque

## Status

Accepted. Complementado pela migration `0024_tenant_removal_cascade.sql`
(Ciclo 18): insumos, conversões, estoque de insumos e compras passam a ser
apagados em cascata quando o tenant inteiro é removido; a remoção isolada de
um insumo, categoria ou conversão em uso continua recusada.

## Contexto

O Ciclo 7 da Parte 1 introduz o cadastro administrativo de matérias-primas,
conversões de unidade e seus movimentos de estoque. `Materials` define a
identidade do insumo; `Inventory` permanece responsável por saldo e movimentos.
O modelo não pode alterar o estoque de produtos acabados nem antecipar compras
ou produção.

## Decisões

- `Materials` possui categorias editáveis por tenant, materiais, unidades-base e
  conversões permitidas por material. Nome de categoria é único por tenant sem
  distinção entre maiúsculas/minúsculas; uma categoria em uso não pode ser
  excluída.
- O MVP oferece unidades fixas: `unit` (contagem), `g`/`kg` (massa),
  `cm`/`m` (comprimento) e `ml`/`l` (volume). Cada unidade pertence a uma
  dimensão e tem fator de conversão canônico para sua unidade de referência.
  Novas unidades ou dimensões exigem uma decisão e migration.
- Cada material tem uma unidade-base imutável. A própria unidade-base é sempre
  permitida; outras unidades podem ser habilitadas por material somente dentro
  da mesma dimensão. O fator deriva do catálogo fixo, não pode ser informado
  pelo cliente. Uma conversão usada por movimento não pode ser removida.
- Quantidades e saldos usam `NUMERIC` exato, com no máximo seis casas
  decimais. O backend rejeita entrada ou resultado convertido acima dessa
  precisão; não arredonda. Movimentos e snapshots são armazenados na unidade
  base, mantendo também a quantidade e unidade informadas pelo operador.
- Materiais podem ser ativados/inativados. Material inativo permanece
  consultável, mas não aceita novos movimentos. Alterações de categoria e nome
  não mudam a identidade nem a unidade-base dos movimentos históricos.
- O saldo de matéria-prima não pode ficar negativo. Entrada/saída usa
  quantidade positiva; ajuste usa diferença assinada não nula. Movimentos são
  append-only, transacionais, ordenados e idempotentes por chave UUID única no
  tenant. Toda operação de saldo exige permissão `inventory.stock.read` ou
  `inventory.stock.adjust`, respectivamente.
- Recebimento de Procurement usa o motivo `purchase_receipt` e exige
  `inventory.stock.adjust`; seu movimento é persistido na mesma transação do
  recibo de compra.
- `materials.read` e `materials.manage` são permissões separadas das de
  Inventory. `owner` e `administrator` recebem ambas; `materials_manager`
  recebe apenas leitura/gestão de materiais; `inventory_manager` e `auditor`
  recebem leitura de materiais, sem permissão de gestão. A leitura é necessária
  para conferir unidade-base e conversões ao movimentar saldo. Os demais papéis
  mantêm seu escopo atual.
- Constraints e chaves estrangeiras compostas protegem tenant, categoria,
  unidade e conversão. `Inventory` possui tabelas próprias para saldo e
  movimentos de matérias-primas; não altera tabelas de Catalog nem as tabelas
  de estoque de produtos acabados.

## Consequências

- Tecido, massa, volume e itens discretos podem usar a mesma API sem misturar
  dimensões ou domínios.
- A unidade-base não pode ser reinterpretada após a criação; uma necessidade de
  migração de unidade requer processo explícito.
- A exclusão de conversões já usadas é bloqueada para preservar o rastro
  histórico. Material inativo pode ser reativado sem perder movimentos.
- A integração de recebimentos de Procurement com Inventory permanece no Ciclo
  8 e deve usar a unidade-base e o contrato de movimentos deste ciclo.

## Alternativas consideradas

- Unidades configuráveis por tenant ou fatores informados livremente:
  rejeitados por permitir dimensões/fatores inconsistentes neste MVP.
- Arredondar silenciosamente resultados: rejeitado porque pode alterar saldo
  físico sem o operador informar essa diferença.
- Permitir saldo negativo ou editar o saldo diretamente: rejeitado por quebrar
  a disponibilidade e a trilha auditável.
- Reutilizar tabelas de estoque de variantes: rejeitado porque produto acabado
  e matéria-prima têm identidade e unidades diferentes.
