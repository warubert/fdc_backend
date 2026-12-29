# Research — Ciclo 8

## R1. Estado "confirmado"
- **Decision**: `OrderStatus::Confirmed` (`confirmed`); pagamento `pending`; `confirmed_at` gravado. A coluna `expires_at` fica como histórico, mas o contrato devolve `null` para pedido confirmado.
- **Rationale**: clarify 1; pagamento e pedido seguem separados.
- **Alternatives**: marcar pagamento "manual" (afirmaria recebimento); estender o prazo (o pedido ainda expiraria).

## R2. Reserva após a confirmação
- **Decision**: `inventory_stock_reservations.expires_at` passa a aceitar `NULL` (sem prazo). As duas consultas de disponibilidade usam `expires_at IS NULL OR expires_at > $now`.
- **Rationale**: menor mudança; mantém a reserva no Inventory.
- **Risco aceito**: um checkout que leia a disponibilidade no mesmo segundo do prazo, enquanto a confirmação ainda não foi gravada, pode reservar a mesma unidade. A baixa física nunca fica negativa: a expedição recusa por estoque insuficiente. Registrado no ADR.

## R3. Expedição no Shipping, projeção em Sales
- **Decision**: `shipping_shipments` e `shipping_tracking_events` pertencem ao Shipping; `sales_orders.fulfillment_status` (`unfulfilled|shipped|delivered|returned`) é projeção de Sales, atualizada na mesma transação.
- **Rationale**: arquitetura §5.18 e §6; permite filtrar sem join entre contextos.
- **Alternatives**: join na listagem (proibido); estados de expedição dentro do pedido (mistura contextos).

## R4. Baixa física
- **Decision**: um movimento `outbound` com motivo `sale` e `reference_type='sales_order'`/`reference_id` por item, na expedição. Saldos travados em ordem de variante e conferidos todos antes de gravar. Chave do movimento: UUID novo; a unicidade `(tenant, referência, variante)` impede baixa dupla. O estado de estoque baixo é atualizado pela função existente.
- **Rationale**: ADR-034 previu a baixa na expedição; toda mudança de saldo tem movimento.
- **Item sem variante** (apagada do catálogo): não há saldo; o item é ignorado na baixa.

## R5. Idempotência
- **Decision**: confirmar e cancelar são idempotentes pelo estado. Expedir e acrescentar evento exigem `Idempotency-Key` (mesmo formato do checkout), única por loja em `shipping_tracking_events`, porque a expedição também cria um evento. A repetição compara os campos do evento gravado; `occurred_at` omitido na expedição não entra na comparação.

## R6. Histórico imutável
- **Decision**: trigger que recusa `UPDATE` em `shipping_tracking_events`; `DELETE` só por cascata do tenant. Correção de transportadora ou código é um evento novo (`info_corrected`).

## R7. Avisos
- **Decision**: usar `record_event_on_connection` (ADR-010) dentro da transação, com chaves `sales.order_placed:<id>` e `sales.order_cancelled:<id>`. `admin_notification_events` é o registro durável do qual a Parte 3 parte.
- **Rationale**: o aceite pede não duplicar; o padrão já é atômico e idempotente. Uma tabela de outbox e um worker sem consumidor externo seriam infraestrutura sem uso.
- **Texto**: em inglês, como os avisos existentes; só o número do pedido.

## R8. Indicadores
- **Decision**: consultas diretas em Sales. Venda = `confirmed`. Dia = criação no fuso da loja. Ranking por produto; apagados agrupados pelo nome do snapshot. Ticket médio no domínio, `MidpointAwayFromZero`, duas casas.
- **Consequência documentada**: um pedido criado ontem e confirmado hoje entra em ontem.

## R9. Formatos
- **Decision**: instantes de entrada em segundos Unix (convenção de cupons e conteúdo); saída em RFC 3339; datas de período `AAAA-MM-DD`, validadas no domínio; listas em `{ items, limit, offset }`, como os pedidos públicos.

## R10. Autorização em Sales
- **Decision**: porta `StaffAccess` em `sales::admin`, implementada em `identity/staff_access.rs`.
- **Rationale**: o teste de arquitetura proíbe `identity::application` em Sales e não deve ser enfraquecido.

## R11. Motivos de cancelamento
- **Decision**: a loja escolhe entre `customer_request`, `out_of_stock`, `payment_not_received`, `suspected_fraud` e `other` (exige observação). O consumidor vê `store_cancelled` em todos.
- **Rationale**: expor `suspected_fraud` ao consumidor seria indevido.
