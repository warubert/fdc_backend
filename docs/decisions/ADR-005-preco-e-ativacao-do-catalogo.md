# ADR-005: Preço inicial e ativação do catálogo

## Status

**Alterado pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** Veja ali o que deixa de valer. No ciclo R3 o preço saiu do contexto Pricing e passou a ser do Catalog (preço do produto com preço próprio opcional na variante), e a ativação passou a exigir preço efetivo em todas as variantes ativas. A moeda (BRL), a precisão de duas casas sem arredondamento e as regras de variante e arquivamento abaixo continuam valendo.

Accepted

## Contexto

O Ciclo 5 modela preço por variante e o estado administrativo do produto. A
arquitetura atribui a definição comercial de preços ao contexto Pricing,
separado do cadastro de produtos em Catalog. O MVP precisa de uma regra inicial
de moeda e precisão sem antecipar listas de preço ou agendamento.

## Decisões

- `Pricing` é dono de `ProductPrice`; `Catalog` é dono de produto, variante e
  categoria. Neste ciclo haverá um preço vigente por variante, sem listas de
  preços ou vigência programada.
- O preço inicial usa BRL, precisão máxima de duas casas decimais e valor não
  negativo. O backend rejeita mais casas decimais; não arredonda valores
  silenciosamente. O armazenamento usa decimal exato e persiste a moeda.
- Um produto pode ser salvo em rascunho sem variantes. Para ativá-lo, deve ter
  pelo menos uma variante ativa e identificada por SKU.
- Não se pode arquivar a última variante ativa enquanto o produto estiver
  ativo; o operador deve arquivar o produto primeiro. O backend não muda o
  estado do produto implicitamente.
- Um produto arquivado pode ser reativado pela mesma operação de ativação, desde
  que continue tendo pelo menos uma variante válida.
- Um item sem opções é representado por uma variante com conjunto de opções
  vazio; SKU continua obrigatório.

## Consequências

- Alterações de preço permanecem independentes de mudanças em produto e
  variante; cada variante pode ter seu preço vigente em BRL.
- Conversão cambial, múltiplas moedas, tabelas de preço, descontos e vigência
  programada permanecem fora deste ciclo e exigem decisão própria.
- Produtos incompletos podem ser preparados em rascunho sem aparecer como
  ativos no catálogo.

## Alternativas consideradas

- Armazenar preço como `f32`/`f64` ou arredondar automaticamente: rejeitado por
  perder precisão e tornar o valor persistido diferente do informado.
- Incorporar preço ao agregado Catalog: rejeitado por contrariar a fronteira do
  contexto Pricing descrita na arquitetura.
- Exigir variantes durante a criação do produto: rejeitado para permitir
  cadastros graduais em rascunho.
