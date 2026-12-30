# ADR-037: Ajustes da API para o frontend da loja

## Status

Accepted em 29/12/2026 (depois da Parte 2, Ciclo 9). Altera o
[ADR-034](ADR-034-checkout-pedidos-e-reservas.md) (uma linha por altura) e
complementa o [ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md)
(identificação legal) e o
[ADR-030](ADR-030-catalogo-publico-e-publicacao-de-produto.md) (itens da homepage
e das coleções).

## Contexto

Ao preparar a loja, o frontend encontrou três lacunas: os produtos da homepage e
das coleções vinham só com nome e slug, o que exigiria uma consulta por produto
(até 200 numa coleção); peças iguais no mesmo pedido só podiam ter uma altura; e
não havia onde informar razão social e CNPJ.

## Decisão

### Produtos da homepage e das coleções

- São o mesmo item da listagem `/products`: faixa de preço, foto, estado de compra
  e `requires_height`. Os campos anteriores não mudam.
- Uma leitura do Catalog e uma do Inventory por resposta, qualquer que seja o
  número de produtos e seções.
- Sem disponibilidade confirmada, tudo sai `unavailable` com `no-store`, como no
  ADR-030. Produto sem variante com preço é omitido, como na listagem.
- O cache continua limitado ao próximo início ou fim de agendamento.

### Alturas diferentes para peças iguais

- O carrinho não muda: uma linha por variante, sem altura.
- No checkout, `items` aceita a mesma variante em várias entradas, cada uma com
  `quantity` e `height_cm`. A soma tem de ser a quantidade do carrinho; senão,
  `422`. Entradas de mesma variante e altura são somadas.
- Sem `quantity`, a altura vale para a linha inteira e a variante só aparece uma
  vez: o formato anterior segue válido, com a mesma impressão de idempotência.
- O pedido tem uma linha por altura, até 50 linhas no total. O desconto da linha do
  carrinho é dividido entre elas em centavos, pelo maior resto (ADR-032).
- O estoque não distingue alturas: a reserva e a baixa são uma por variante, com a
  soma das peças.
- O banco garante uma linha por variante e altura e, sem altura, uma por variante.

### Identificação legal da loja

- `legal_name` (até 200) e `cnpj`, opcionais e independentes, seguem o rascunho e a
  publicação das informações da loja. Ambos são públicos depois de publicados.
- O CNPJ aceita o formato numérico e o alfanumérico, com ou sem pontuação. Os
  dígitos verificadores são conferidos; a resposta traz 14 posições sem pontuação.
  A existência na Receita Federal não é consultada.
- O `PUT` substitui as informações inteiras: um cliente que não envie os campos
  novos os apaga do rascunho.

## Consequências

- `variant_id` não identifica mais um item do pedido.
- Os textos legais (privacidade, trocas) são páginas institucionais, já
  disponíveis; o conteúdo é responsabilidade do lojista.
- A API não guarda paleta de cores. O logo já é público nas informações da loja.

## Alternativas consideradas

- Altura na linha do carrinho: mudaria chave, junção e rotas de item, sem ganho
  para o pedido.
- Rota de preços em lote: mais uma chamada e outro contrato para o mesmo dado.
- Exigir razão social e CNPJ para publicar: impediria lojas já publicadas de
  atualizar o conteúdo.
