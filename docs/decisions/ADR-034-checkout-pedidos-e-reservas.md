# ADR-034: Checkout, pedidos e reservas sem gateway

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 7; P2-31 a P2-35). Altera o ADR-027 (marca
"exige altura" no produto), o ADR-031 (altura no perfil) e o ADR-032 (carrinho
consumido, uso de cupom devolvido e disponibilidade com reservas).

Alterado pelo [ADR-035](ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md): estado `confirmed`,
reserva sem prazo, baixa física na expedição e operações da loja.

Alterado pelo [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md): no máximo 5 pedidos aguardando pagamento por comprador e loja.

Alterado pelo [ADR-037](ADR-037-ajustes-para-o-frontend-da-loja.md): a mesma variante pode ter uma linha por altura.

## Contexto

O carrinho (ADR-032) e a cotação (ADR-033) recalculam tudo no servidor, mas nada é
reservado. O pedido precisa reservar estoque, consumir o cupom e guardar o que foi
comprado sem que mudanças posteriores o reescrevam. Não há gateway: nenhum estado
deste ciclo afirma pagamento recebido.

## Decisão

### Estados e transições

Pedido e pagamento são estados separados.

| Objeto | Estados | Transições e quem dispara |
|---|---|---|
| Pedido | `awaiting_payment`, `cancelled`, `expired` | criação pelo checkout → `awaiting_payment`; → `cancelled` pelo consumidor, só antes do prazo; → `expired` no prazo ou depois, por leitura, cancelamento ou checkout da loja. Estados finais não mudam. |
| Pagamento | `pending`, `cancelled` | `pending` enquanto o pedido aguarda; `cancelled` junto com o cancelamento ou a expiração. |
| Reserva | ativa, liberada (`cancelled` ou `expired`) | criada com o pedido; liberada na mesma transação que o encerra. Vencida já não conta, mesmo antes de gravada. |

Repetir o cancelamento de um pedido cancelado não tem efeito. Cancelar um pedido
vencido é recusado.

### Expiração

O prazo é de 72 horas e é o mesmo do pedido e das reservas. Não há worker: a
expiração é gravada de forma idempotente quando o pedido é lido ou cancelado, e em
lote (até 100 da loja) no início de cada checkout, antes do resgate do cupom, e quando
o carrinho recusaria um cupom, que é então avaliado de novo: o uso preso a um pedido
vencido volta no prazo. A disponibilidade já ignora reservas vencidas.

### Checkout

Uma transação curta, sem rede: expira vencidos, trava o carrinho e confere que o
conteúdo é o precificado, numera o pedido, reserva os itens (linhas de saldo
travadas em ordem), resgata o cupom (chave `order-<uuid sem hífens>`), grava pedido e
itens, consome o carrinho e, para o consumidor, atualiza a altura do perfil. Tudo ou
nada. Cada contexto continua dono das próprias tabelas; `src/order_transactions.rs`
só compõe as operações deles numa conexão e não tem consulta própria.

A cotação escolhida é revalidada antes: se venceu mas a tarifa e a janela não
mudaram, segue com a cotação nova; se mudaram, o checkout é recusado.

### Idempotência

`Idempotency-Key` é obrigatória e única por loja. A impressão da requisição cobre o
dono, contato, destino, cotação, modalidade, alturas e `expected_total`, mas não o
conteúdo do carrinho, que é consumido. Mesma chave, dono e impressão devolvem o
pedido original (`200`); o resto é `409 idempotency_key_conflict`. O convidado repete
com o mesmo `X-Cart-Token` e recebe um token de pedido novo, que invalida o anterior:
só o hash é guardado. Uma recusa não grava a chave, então pode ser repetida.

Os erros são estáticos (ADR-016): o cliente relê o carrinho ou recota.

### Itens e totais

Um pedido tem de 1 a 50 itens. Cada item guarda produto, variante, nome, SKU, opções,
quantidade, preço unitário efetivo, subtotal, desconto, total, se exigia altura e a
altura. `subtotal = Σ preço × quantidade`; o desconto do cupom é distribuído em
centavos pelo maior resto (ADR-032); `total = subtotal − desconto + frete`. Valores
`NUMERIC(12,2)` em BRL com constraints de coerência.

Contato, endereço, frete (modalidade, valor e janela estimada) e cupom são cópias. O
item referencia a variante com `ON DELETE SET NULL`: apagar a variante só remove a
referência. O número é sequencial por loja.

### Foto

O pedido **não** guarda foto. Trocar ou remover a foto apaga o objeto no storage, e
copiar a imagem exigiria armazenamento e limpeza próprios. A loja usa o catálogo
público para mostrar a foto atual, quando existir.

### Altura

O produto tem `requires_height` (padrão `true`; ausente no `PUT` vale `true`). Cada
item de produto que exige altura precisa dela, em centímetros inteiros de 50 a 250: é
a altura de quem vai usar, por isso é do item, não do comprador. Finalidade: ajustar a
peça vendida. O consumidor autenticado tem a altura do primeiro item que a exige
guardada no perfil como sugestão, editável e removível em
`PUT /account/profile`; a anonimização a apaga. A API Admin do CRM não a expõe.

### Acesso e proteção

O consumidor lista, lê e cancela os próprios pedidos da loja. O convidado lê e cancela
com o token de 256 bits em `X-Order-Token`, sem lista; ele não vira cliente no CRM.
Pedido alheio, de outra loja ou credencial errada é o mesmo `404`. Cotas por endereço:
`checkout` e `order_access`. Respostas `no-store`, corpo até 16 KiB, logs sem token,
contato ou endereço.

## Consequências

- Carrinho, cotação e reserva passam a descontar reservas ativas; um ajuste de
  estoque abaixo do reservado é aceito.
- `redemption_count` conta só usos não devolvidos.
- A vitrine pública (`purchase_state` do catálogo) ainda olha só o saldo físico; o
  carrinho e o checkout é que protegem a venda.
- Um pedido vencido e nunca lido continua gravado como aguardando até o próximo
  checkout ou cupom recusado da loja; até lá, `redemption_count` ainda o conta.
- Ficam para depois: baixa física de estoque, consulta e operações Admin de pedidos
  (Ciclo 8) e cobrança (Parte 3).

## Alternativas rejeitadas

- **Worker de expiração:** infraestrutura nova para um efeito que a leitura preguiçosa
  cobre.
- **Unit of Work genérica ou Sales escrevendo em tabelas alheias:** quebra a fronteira
  dos contextos.
- **Baixar o saldo no checkout:** reserva não é baixa física e o pagamento não existe.
- **Devolver no erro os itens indisponíveis ou o resumo novo:** mudaria o formato
  global de erro.
- **Guardar a foto** (acima) ou a altura só no perfil, que reescreveria o histórico.
