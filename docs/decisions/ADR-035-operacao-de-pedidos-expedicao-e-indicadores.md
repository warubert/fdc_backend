# ADR-035: Operação de pedidos, expedição e indicadores de vendas

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 8; P2-36 a P2-40). Altera o ADR-003 (permissões
de pedidos), o ADR-006 (motivo de venda e origem do movimento), o ADR-010 (avisos de
pedido) e o ADR-034 (estado confirmado, reserva sem prazo e baixa física). Alterado pelo
[ADR-042](ADR-042-custo-e-lucro-das-vendas.md): os indicadores passam a ter custo e lucro estimado.

## Contexto

O checkout (ADR-034) cria o pedido e reserva o estoque, mas a loja não o via nem
operava, o pedido vencia em 72 horas e o saldo físico nunca baixava. Não há gateway:
a cobrança é feita fora da plataforma e nenhuma resposta, aviso ou auditoria afirma
pagamento recebido.

## Decisão

### Estados

Pedido, pagamento e expedição são estados separados.

| Objeto | Estados | Transições |
|---|---|---|
| Pedido | `awaiting_payment`, `confirmed`, `cancelled`, `expired` | a loja confirma só antes do prazo; o consumidor cancela só enquanto aguarda; a loja cancela quem aguarda ou está confirmado e não foi expedido |
| Pagamento | `pending`, `cancelled` | `pending` também no pedido confirmado; `cancelled` com o cancelamento ou a expiração |
| Atendimento (projeção em Sales) | `unfulfilled`, `shipped`, `delivered`, `returned` | atualizado na transação da expedição e do acontecimento |
| Expedição (Shipping) | `shipped`, `in_transit`, `out_for_delivery`, `delivery_failed`, `delivered`, `returned` | `delivered` e `returned` são finais |

Confirmar encerra o prazo do pedido e das reservas, que valem até a expedição ou o
cancelamento. Confirmar e cancelar são idempotentes pelo estado: repetir devolve o
pedido atual, com o motivo original, sem efeito. Transição não prevista responde `409`.
A gravação é condicional ao estado e tem um único vencedor.

A loja cancela com `customer_request`, `out_of_stock`, `payment_not_received`,
`suspected_fraud` ou `other` (observação obrigatória, até 500 caracteres). O consumidor
vê sempre `store_cancelled` e nunca a observação.

### Permissões

`sales.orders.read` e `sales.orders.manage`: proprietário, administrador e gestor de
clientes recebem as duas; o auditor, só a leitura; os demais papéis, nenhuma. O Sales
consulta a autorização por uma porta própria, implementada no Identity. Pedido
inexistente e de outra loja respondem o mesmo `404`.

### Expedição e rastreio

Uma expedição por pedido, só de pedido confirmado, pertencente ao Shipping. Numa única
transação: projeção em Sales, conferência e baixa de todos os saldos (um movimento
`outbound` de motivo `sale` por item, com `reference_type = sales_order`), reservas
encerradas como `fulfilled`, expedição, primeiro evento e auditoria. Falta de saldo em
qualquer item desfaz tudo. Item de variante apagada não tem saldo a baixar. O motivo
`sale` não é aceito em movimento manual.

O instante da expedição não é futuro nem anterior à confirmação. Cada acontecimento
(em trânsito, saiu para entrega, tentativa sem sucesso, entregue, devolvido ou correção
de transportadora/código) é um registro novo, com instante não futuro nem anterior ao
último; um trigger recusa `UPDATE`, e a exclusão só ocorre com a loja. Uma expedição tem
no máximo 200 eventos. A devolução ao remetente não devolve saldo automaticamente.

Expedir e acrescentar evento exigem `Idempotency-Key`, única por loja: a mesma chave
com os mesmos dados devolve a expedição (`200`), com outros é `409`. A repetição é
conferida antes das regras de estado.

O consumidor vê, no detalhe do próprio pedido, transportadora, código, situação e
eventos (tipo, instante e descrição), sem autor, chave ou IDs. A descrição é texto
público.

### Auditoria e avisos

Confirmar, cancelar, expedir e registrar evento gravam `sales.order.*` na mesma
transação, sem dados pessoais. Pedido criado e pedido cancelado (por qualquer lado)
gravam um evento de inbox na transação de origem, com chave por pedido, uma cópia por
membro e só o número no texto. A expiração não avisa. Não há envio externo: o e-mail da
Parte 3 parte dos eventos persistidos.

### Indicadores

`GET /api/v1/admin/sales/metrics`, período de datas inclusivas no fuso da loja, até 366
dias, lido num único retrato do banco.

- **Dia do pedido:** o da criação, ainda que a confirmação seja posterior.
- **Venda:** pedido `confirmed`, expedido ou não; inclui o expedido e depois devolvido.
- **Total:** total do pedido, com frete. Subtotal, desconto e frete são as somas dos
  mesmos pedidos.
- **Ticket médio:** total ÷ quantidade, duas casas, metade para longe de zero; ausente
  sem vendas.
- **Por estado:** os quatro estados, com o vencido ainda não gravado contado como
  `expired`.
- **Produtos:** unidades e depois valor das linhas após desconto, sem frete. Produto
  apagado é agrupado pelo nome copiado no pedido.

Nenhum número significa dinheiro recebido. Custo e lucro estimado estão no
[ADR-042](ADR-042-custo-e-lucro-das-vendas.md).

## Consequências

- Um checkout que leia a disponibilidade no mesmo segundo do prazo, antes de a
  confirmação ser gravada, pode reservar a mesma unidade. O saldo físico não fica
  negativo: a segunda expedição recusa por estoque insuficiente.
- O aviso de pedido novo entra na transação do checkout, que já é serializada por loja
  no contador de pedidos, e a alonga um pouco.
- Ficam para depois: pagamento e estorno, e-mail ao consumidor, transportadora,
  expedição parcial e retorno de mercadoria ao estoque.

## Alternativas rejeitadas

- **Marcar o pagamento como manual:** afirmaria recebimento.
- **Estados de expedição dentro do pedido ou join entre contextos na listagem:** mistura
  contextos.
- **Outbox e worker:** sem consumidor externo, o registro do inbox já é durável e
  idempotente.
- **Indicadores pré-agregados:** sem volume que os justifique.
