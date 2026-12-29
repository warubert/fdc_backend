# ADR-036: Proteção da loja pública e saída da Parte 2

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 9; P2-41 a P2-45). Altera o
[ADR-012](ADR-012-limitacao-autenticacao.md) e o
[ADR-020](ADR-020-limite-autenticacao-configuravel-local.md) (cotas além das de
credencial), o [ADR-029](ADR-029-midia-e-leitura-publica-da-vitrine.md) e o
[ADR-030](ADR-030-catalogo-publico-e-publicacao-de-produto.md) (limite das rotas
públicas e disponibilidade na vitrine), o
[ADR-031](ADR-031-identidade-e-conta-do-consumidor.md) e o
[ADR-032](ADR-032-carrinho-e-cupons.md) (revisão de abuso e limpeza de
vencidos), o [ADR-033](ADR-033-frete-e-estimativa-de-entrega.md) (limpeza de
cotações) e o [ADR-034](ADR-034-checkout-pedidos-e-reservas.md) (teto de pedidos
abertos).

## Contexto

Ao fim do Ciclo 8 a loja vendia, mas só as rotas de credencial e de escrita cara
tinham limite; um visitante podia criar pedidos sem fim e prender estoque por 72
horas; a vitrine oferecia unidades já reservadas; e carrinhos, cotações, sessões e
tokens vencidos nunca eram apagados.

## Decisão

### Cotas por endereço

Toda rota sob `/api/v1/public/stores/{store_slug}` tem cota por endereço, por
minuto, somando todas as lojas:

| Operações | Cota | Limite |
|---|---|---|
| credenciais do consumidor | próprias (ADR-031) | 30, e 10 por e-mail e loja |
| criar carrinho, cupom, cotação, checkout, pedido com `X-Order-Token` | próprias | 30 |
| demais `GET` e `HEAD` | `store_read` | 600 |
| demais métodos | `store_write` | 120 |

Uma rota com cota própria não consome a geral. A classificação é pelo prefixo,
então uma rota nova nasce limitada; caminho inexistente sob o prefixo também
conta. `HEAD` conta como `GET`. Recusa: `429 rate_limit_exceeded` com
`Retry-After`, sem executar a operação. Sem contador ou sem endereço: `503`.

`STORE_READ_RATE_LIMIT_PER_MINUTE` e `STORE_WRITE_RATE_LIMIT_PER_MINUTE` seguem a
regra do ADR-020: de 1 a 100000, acima do padrão só em `APP_ENV=local`.

### Teto de pedidos aguardando pagamento

Cada comprador, identificado pelo e-mail de contato (sem diferenciar maiúsculas) ou
pela conta, tem no máximo 5 pedidos aguardando pagamento e no prazo em cada loja.
O sexto é recusado com `409 open_order_limit_reached`, sem gravar pedido, reserva,
cupom, aviso ou chave. A conferência acontece dentro da transação do checkout,
depois do número do pedido, cuja trava serializa os checkouts da loja. Repetir um
checkout concluído continua devolvendo o pedido original. O teto não é
configurável.

### Vitrine

A compra oferecida pelo catálogo público desconta as reservas ativas de outros
pedidos, como o carrinho. Os campos não mudam e a quantidade nunca é exposta.

### Limpeza de vencidos

Ao gravar um registro novo, até 20 registros vencidos da mesma loja e do mesmo
tipo são apagados, em comando próprio, fora da transação principal, pulando os
travados. Falha vira aviso no log, sem dados, e não muda a resposta.

| Registro | Carência depois de vencer |
|---|---|
| carrinho (itens e cotações em cascata) | 1 dia |
| cotação | 7 dias (o checkout ainda revalida cotação vencida) |
| sessão do consumidor e token de recuperação | 1 dia |

Pedidos, reservas, movimentos, resgates, expedições, eventos, avisos e auditoria
não são apagados. Não há worker.

## Riscos aceitos

- Cada leitura pública grava no contador do limitador (commit assíncrono). Sob
  carga, isso é custo de banco.
- O limite por endereço não detém tráfego distribuído, e clientes atrás de um mesmo
  NAT dividem a cota.
- O teto por comprador não impede pedidos com e-mails diferentes; a expiração de
  72 horas e as cotas limitam o volume.
- Continua possível inferir o saldo até 99 variando a quantidade do carrinho
  (ADR-032).
- Sem tráfego numa loja, os vencidos permanecem.
- O hostname de domínio próprio é único na plataforma: registrar o de outra loja
  responde `409 domain_taken`, sem identificar a loja.

## Cabe à borda

Terminação TLS, a lista exata de `TRUSTED_PROXIES`, cache das respostas públicas,
mitigação de ataques distribuídos, limite de conexões e de taxa por rede, e
desafios anti-automação, se um dia forem decididos.

## Alternativas consideradas

- Contador em memória: não vale entre instâncias.
- Cota por loja e endereço: varrer lojas multiplicaria a cota.
- Constraint para o teto: não expressa contagem.
- Worker de limpeza: rejeitado no ADR-034.
