# ADR-041: Páginas no menu da loja

## Status

Accepted em 02/01/2027 (depois da Parte 2, Ciclo 9). Complementa o
[ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md) (páginas de conteúdo) e o
[ADR-029](ADR-029-midia-e-leitura-publica-da-vitrine.md) (leitura pública).

## Contexto

A loja mostrava no menu só as páginas `sobre`, `contato` e `politicas`, endereços fixos no código
dela. Qualquer outra página publicada ia para o rodapé, e o lojista não podia escolher.

## Decisão

- A página tem `show_in_menu`, verdadeiro ou falso. Uma página nova nasce fora do menu.
- A escolha faz parte do conteúdo versionado: muda no rascunho e **só vale na loja depois de
  publicar**, como título e texto.
- Na edição, `show_in_menu` ausente mantém a escolha atual do rascunho.
- A lista pública de páginas traz `show_in_menu` da versão publicada. O detalhe público não muda.
- O backend não define ordem nem limite de itens do menu. A loja mostra Sobre, Contato e Políticas
  primeiro e as demais por título; as que ficam fora do menu aparecem no rodapé.

## Consequências

- Migration `0051_page_menu.sql`: coluna nova, falsa por padrão e verdadeira nas páginas `sobre`,
  `contato` e `politicas` que já existem. O menu de hoje não muda.
- Um painel anterior, que não envia o campo, não desfaz a escolha. Nele, porém, uma página `sobre`
  criada depois da migration fica fora do menu até ser marcada.
- A loja passa a seguir só o campo. Ela precisa deste backend no ar antes de ser atualizada.
- Clientes que validam respostas com schema fechado precisam do contrato novo antes do backend.

## Alternativas consideradas

- Todas as páginas no menu: ele cresceria a cada página publicada.
- Campo fora das versões, com efeito imediato: seria o único dado da página que dispensa publicar.
- Menu editável, com ordem e links próprios: é uma tela e um modelo novos, sem pedido para isso.

Contratos: [`openapi-admin-storefront.yaml`](../openapi-admin-storefront.yaml) e
[`openapi-public-storefront.yaml`](../openapi-public-storefront.yaml).
