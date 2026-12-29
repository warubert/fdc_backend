# ADR-032: Carrinho, avaliação e resgate de cupons

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 5; P2-21 a P2-25). Altera o
[ADR-010](ADR-010-cupons-notificacoes-internas.md): os usos de cupom passam a ser
contados e existe a operação de resgate.

A revisão de abuso e a limpeza de carrinhos, pendentes aqui, estão no [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md).

## Contexto

Com a vitrine e o catálogo públicos (ADR-028 a ADR-030) e a conta do consumidor
(ADR-031), a loja precisa de um carrinho em que preço, disponibilidade e desconto
sejam sempre calculados no servidor, e de um controle de uso de cupom que resista
a concorrência antes do checkout (Ciclo 7). O carrinho não é pedido: não reserva
estoque, não consome cupom e não tem valor contratual.

## Decisões

### Contexto e fronteiras

- Novo contexto `sales`, dono de `sales_carts` e `sales_cart_items`. Lê Storefront
  e Catalog (variante comprável), Inventory (suficiência), Promotions (cupom) e
  Consumers (sessão) somente por portas implementadas pelos donos.
- O carrinho guarda variante, quantidade e código de cupom; nunca preço,
  desconto ou total. Campos de valor enviados pelo cliente são ignorados.
- `Promotions` é dono de `promotions_coupon_redemptions`.

### Identificação, transporte e expiração

- Convidado: token opaco de 256 bits no cabeçalho `X-Cart-Token`, devolvido só na
  criação; o banco guarda o SHA-256. Nunca vai em URL, log ou erro.
- Consumidor: `Authorization: Bearer` (ADR-031). Com `Authorization` o token de
  carrinho é ignorado (exceto na junção) e sessão inválida é `401`, sem cair para
  convidado. Um carrinho ativo por conta e loja.
- Expiração deslizante de 30 dias, renovada em toda operação bem-sucedida.
  Carrinho expirado é inexistente (`404`).
- Token de outra loja, inexistente, malformado ou expirado: o mesmo `404`.

### Limites e repetição

- 1 a 99 unidades por linha e até 50 linhas; soma acima de 99 é `422`, 51ª linha
  é `409 cart_line_limit_reached`. Corpo de até 16 KiB.
- Adicionar é aditivo (repetição segura: `PUT` com a quantidade absoluta). As
  demais operações são idempotentes ou têm resposta definida.
- Mutações travam a linha do carrinho (`SELECT ... FOR UPDATE`).

### Estado das linhas e prontidão

- `purchasable`: publicada, ativa, com preço e saldo suficiente. Entra no
  subtotal.
- `unavailable`: publicada, mas sem saldo para a quantidade pedida (ou saldo não
  consultável). Mostra nome e preço, não entra no subtotal.
- `not_purchasable`: variante retirada, inativa ou sem preço. Mostra só IDs e
  quantidade.
- `ready_for_checkout` exige ao menos uma linha, todas `purchasable` e
  disponibilidade consultada.

### Disponibilidade e risco de inferência

- O Inventory responde apenas se o saldo cobre a quantidade, com limite de 2 s;
  em falha, todas as linhas ficam `unavailable` e `availability_degraded = true`.
- Comando já gravado nunca responde erro: se depois do commit a leitura do
  catálogo ou do cupom falhar, o resumo sai degradado (linhas `unavailable` sem
  preço, ou cupom `not_applicable`, sempre com `availability_degraded = true`),
  porque o cliente repetiria um `POST /cart/items` e somaria de novo. `GET` pode
  responder `503`. No Admin, a contagem de usos é lida antes de gravar o cupom.
- Pedir mais que o saldo é aceito e a linha é marcada; a API nunca informa o
  saldo.
- Risco aceito: variando a quantidade é possível inferir o saldo até 99. Mitigam
  o teto por linha e o limite por endereço; a verificação que vale é a reserva do
  Ciclo 7.
- `POST /cart` e `PUT /cart/coupon` usam o limitador por endereço das operações
  de credencial (ADR-015/ADR-020, `AUTH_RATE_LIMIT_PER_MINUTE`, padrão 30 por
  minuto), com cotas `cart_create` e `cart_coupon`: impedem criar carrinhos em
  massa e testar códigos de cupom por dicionário. As demais rotas do carrinho não
  são limitadas; a revisão completa de abuso continua no P2-42.

### Cupom

- Um código por carrinho, normalizado como no cadastro. É aplicável se `active`,
  `starts_at <= agora < expires_at`, dentro do limite global e, havendo limite por
  consumidor, com consumidor autenticado abaixo dele.
- Qualquer recusa é `422 coupon_not_applicable`. O motivo vai para o log sem o
  código digitado e sem dado pessoal.
- O cupom é reavaliado em cada leitura; se deixar de valer, aparece como
  `not_applicable` com desconto zero.
- A prioridade numérica do ADR-010 não se aplica aqui: o consumidor informa um
  código, único por loja. Fica reservada para promoções automáticas.

### Dinheiro

- BRL, decimal exato, duas casas. Percentual arredonda meio para cima; fixo é
  limitado ao subtotal; o total nunca é negativo.
- O desconto é distribuído entre as linhas compráveis em centavos, pelo maior
  resto, com empate pela ordem de inclusão. A soma das parcelas é o desconto.
- O preço-base do produto não muda.

### Resgate

- Operação interna de Promotions, sem rota pública; aplicar um cupom ao carrinho
  não consome uso. O checkout do Ciclo 7 a chamará na própria transação.
- Idempotente por `(loja, chave)`: repetir com o mesmo código, cliente e subtotal
  devolve o resgate original, mesmo que o cupom tenha mudado; dados diferentes
  são conflito.
- Concorrência: `FOR UPDATE` na linha do cupom, contagem dos usos sob o lock e
  unicidade da chave.
- O registro guarda cópia do código, tipo, valor, subtotal e desconto.
- O Admin lê `redemption_count` em cada cupom.

### Entrada na conta

- `POST /cart/merge` junta o carrinho de convidado ao da conta: soma por variante
  até 99, linhas novas até 50 (o excedente é informado), cupom do convidado
  prevalece. Sem carrinho ativo na conta, o de convidado passa a ser dela.
- O carrinho de convidado deixa de ser acessível. Repetir pela mesma conta não
  soma de novo; por outra conta é `404`.

### Privacidade

- A anonimização (ADR-031) apaga a conta e, em cascata, o carrinho. Os resgates
  permanecem ligados ao registro do cliente, já sem dados pessoais.
- Cupom ou cliente com resgate não pode ser apagado; só a remoção da loja apaga o
  histórico.

## Consequências

- O Ciclo 7 recalcula o carrinho, reserva estoque e resgata o cupom; nada do que
  o carrinho mostra é promessa de preço ou de saldo.
- Lacunas: não há limpeza periódica de carrinhos expirados ou mesclados; o limite
  por endereço só reduz o volume. A revisão de abuso das demais rotas fica no
  P2-42.

## Alternativas consideradas

- Token na URL ou em cookie: vaza em logs ou não serve a domínio próprio.
- Guardar preço no carrinho: exigiria revalidar e arriscaria cobrar valor antigo.
- Contador de usos no cupom: não cobre o limite por consumidor.
- Informar o motivo da recusa: permite enumerar cupons.
