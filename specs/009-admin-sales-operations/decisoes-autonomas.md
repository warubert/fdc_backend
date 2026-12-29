# Decisões autônomas — Ciclo 8 da Parte 2

Decisões tomadas sem o usuário depois do clarify.

| ID | Fase | Contexto | Opções | Escolha | Justificativa |
|---|---|---|---|---|---|
| D1 | specify | Branch do ciclo | continuar na do Ciclo 7; criar nova | `feat/parte-2-ciclo-8-admin-vendas`, de `origin/main` | AGENTS.md manda; árvore limpa e PR #107 integrado |
| D2 | plan | Reserva após a confirmação e corrida no segundo exato do prazo | travar saldos na confirmação; aceitar | aceitar, com recusa na expedição | o saldo físico nunca fica negativo; travar e reconferir impediria confirmar pedidos quando o saldo foi ajustado (R2) |
| D3 | plan | Onde fica a expedição | dentro do pedido; Shipping com projeção em Sales | Shipping com projeção | arquitetura §5.18 e §6 (R3) |
| D4 | plan | Outbox | tabela e worker novos; eventos da inbox na transação | eventos da inbox | já é atômico e idempotente; sem consumidor externo ainda (R7) |
| D5 | plan | Motivo do cancelamento pela loja visto pelo consumidor | expor; ocultar | `store_cancelled` | motivo como suspeita de fraude não deve ser exposto (R11) |
| D6 | plan | Conteúdo do aviso | com total; só o número | só o número | todos os papéis recebem, inclusive os sem acesso a pedidos |
| D7 | plan | Autorização em Sales | relaxar o teste de fronteira; porta | porta `StaffAccess` | não enfraquecer testes (R10) |
| D8 | plan | Dia da venda | criação; confirmação | criação | simples e estável; um pedido confirmado depois entra no dia em que foi feito (R8) |
| D9 | plan | Total dos indicadores | com frete; sem frete | com frete, e as parcelas separadas | permite as duas leituras |
| D10 | plan | Correção de rastreio | editar; evento novo | evento `info_corrected` | histórico não é sobrescrito (R6) |
| D11 | plan | Liberar reserva sem cancelar | permitir; não | não | deixaria pedido confirmado sem estoque garantido |
| D12 | analyze | Rodada 1: 1 HIGH e 4 MEDIUM; rodada 2: zero | — | corrigidos nos artefatos | nenhum LOW pendente |
| D13 | implement | Linha de base (`cargo test --locked` antes de qualquer mudança) | — | sem falhas preexistentes | registrado para comparar (T001) |
| D14 | implement | Testes anteriores que fixavam contratos agora ampliados | manter o contrato antigo; atualizar o esperado | atualizar: contagem de permissões por papel, campo `shipment` no pedido público, campo `reference` no movimento | mudanças pedidas pela spec (FR-005, FR-013a, FR-016); nenhum teste removido nem enfraquecido |
| D15 | implement | Novas ações `sales.order.*` no filtro da auditoria | não filtráveis; incluir na lista e no contrato | incluir, com a entidade `order` | ação gravada precisa ser consultável. A lacuna anterior de `shipping.settings.updated` no mesmo filtro ficou como está, fora do escopo |
| D16 | implement | 201º acontecimento de uma expedição | `422`; `409 shipment_closed` | `409 shipment_closed` | a expedição não aceita mais registros; nenhum código novo |
| D17 | implement | Caracteres de controle em observação, descrição e rastreio | aceitar; recusar | recusar, salvo quebra de linha e tabulação | entrada conservadora |
| D18 | implement | Corpo da expedição sem nenhum dado | opcional; JSON obrigatório | JSON obrigatório, `{}` aceito | mesmo tratamento dos demais corpos |
| D19 | implement | Confirmação ou cancelamento que perde a corrida e o pedido relido ainda permitiria a transição | repetir em laço; responder indisponível | uma nova decisão e `503` | sem laço; a repetição é segura |
| D20 | implement | Leitura dos novos avisos (T033) | fixture de pedidos em `promotions_notifications_api`; cobrir em `order_admin_api` | cobrir em `order_admin_api`, com listagem e marcação como lido | o fixture com pedidos está lá |
