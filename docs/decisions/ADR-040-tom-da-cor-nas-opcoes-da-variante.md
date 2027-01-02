# ADR-040: Tom da cor nas opções da variante

## Status

Accepted em 02/01/2027 (depois da Parte 2, Ciclo 9). Complementa o
[ADR-027](ADR-027-simplificacao-do-modelo.md) (opções da variante) e o
[ADR-030](ADR-030-catalogo-publico-e-publicacao-de-produto.md) (detalhe público do produto).

## Contexto

A cor de uma peça é uma opção da variante, como `Cor: Azul`. Só o nome era guardado, e a loja não
tinha como desenhar a cor. O lojista quer escolher o tom no painel e o comprador, ver uma bolinha
colorida.

## Decisão

- Cada opção de variante pode ter um tom, `color`, em `#rrggbb`. Maiúsculas são aceitas e guardadas
  em minúsculas; qualquer outro formato responde `422`.
- **O tom pertence ao par opção + valor do produto**, e não à variante: "Azul P" e "Azul M" têm
  sempre o mesmo. Trocá-lo em uma variante troca em todas as do produto. Outro produto com "Azul" não
  é afetado. A comparação ignora maiúsculas, como a da combinação de opções.
- É opcional e aceito em qualquer opção; o backend não interpreta o nome "Cor".
- Na criação e na substituição da variante, `color`:
  - **ausente**, mantém o tom que o produto já tem para o par;
  - **`null`**, apaga;
  - **com valor**, grava.
- A gravação ocorre na transação da variante, com o produto bloqueado: se a variante é recusada, o
  tom não muda.
- As leituras de variantes do Admin e o detalhe público do produto trazem `color`, `null` quando não
  há tom. Carrinho, pedido, listagens, homepage e coleções não mudam.
- O tom é só apresentação: não entra na combinação que identifica a variante nem no snapshot do
  pedido.

## Consequências

- Migration `0050_option_colors.sql`, só uma tabela nova. Produtos existentes seguem sem tom.
- Um painel anterior, que não envia `color`, não apaga os tons.
- O tom de um valor que nenhuma variante usa mais continua guardado e volta se o valor voltar.
- Clientes que validam respostas com schema fechado precisam do contrato novo antes do backend.
- A loja deve manter o nome junto da bolinha: o tom sozinho não serve a quem não distingue cores.
- Estampas não têm representação própria: ficam sem tom, só com o nome.

## Alternativas consideradas

- Lista fixa de cores no código da loja: cada cor nova exigiria uma entrega.
- Coluna na opção da variante: permitiria dois tons para a mesma cor do produto.
- Cadastro de cores da loja inteira: "Azul" teria o mesmo tom em todas as peças e exigiria outra tela.
- `color` ausente apagar o tom, como `package` no produto: um cliente desatualizado o perderia sem
  perceber.

Contratos: [`openapi-admin-catalog.yaml`](../openapi-admin-catalog.yaml) e
[`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml).
