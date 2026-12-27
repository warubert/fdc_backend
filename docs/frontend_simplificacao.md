# Mudanças de API para o frontend Admin: simplificação do modelo

Este documento lista o que o frontend Admin precisa mudar para acompanhar a
simplificação do backend ([ADR-027](decisions/ADR-027-simplificacao-do-modelo.md)).
Ele é atualizado a cada ciclo do [plano](plano_simplificacao.md). Todas as rotas
continuam sob `/api/v1` e com as mesmas regras de sessão, tenant e erros.

## Resumo do novo modelo

- **Produto:** nome, descrição, preço, categorias e variantes.
- **Variante:** nome, opções, SKU, preço próprio opcional, fotos, estoque,
  lista de materiais, custo de mão de obra, custo de máquina e percentual de
  perda. O backend calcula o custo total e a margem.
- **Pedido:** ainda não existe no backend. Ele virá com a loja (Parte 2).

## Telas e funcionalidades a remover

Estas áreas deixaram de existir no backend. As rotas respondem `404`.

| Área | Rotas removidas |
| --- | --- |
| Recursos produtivos (centros, máquinas, funções, colaboradores, taxas) | `/api/v1/admin/resources/**` |
| Ficha técnica e roteiro | `/api/v1/admin/engineering/**` |
| Custos (estimado, padrão, real, overhead, relatórios de custo) | `/api/v1/admin/costing/**` |
| Ordens de produção, apontamentos, entregas e relatório de produção | `/api/v1/admin/production/**` |
| Disponibilidade de material (saldo − reservas) | `GET /api/v1/admin/inventory/materials/{material_id}/availability` |
| Valorização do estoque (lista valorizada, valor e custo médio do item, histórico valorizado, valorização do saldo existente, reavaliação) | `GET /api/v1/admin/inventory/valuation`; `GET /api/v1/admin/inventory/{variants\|materials}/{id}/valuation` e `.../valuation/entries`; `POST /api/v1/admin/inventory/{variants\|materials}/{id}/opening-valuation` e `.../revaluations` |

Contratos OpenAPI removidos: `openapi-admin-resources.yaml`,
`openapi-admin-engineering.yaml`, `openapi-admin-costing.yaml` e
`openapi-admin-production.yaml`.

## Papéis e permissões

- O papel `production_manager` não existe mais. Remova-o de seletores de
  papel, convites e textos. Convidar ou trocar alguém para ele responde `422`.
  Quem tinha esse papel passou a `auditor`.
- As permissões `resources.*`, `engineering.*`, `costing.*`, `production.*` e
  `inventory.costs.read` não existem mais. Remova verificações de interface
  baseadas nelas.

## Mudanças por contrato

### Identity (`openapi-admin-identity.yaml` 2.0.0)

- O enum de papéis não tem mais `production_manager`.

- A auditoria não registra mais ações nem entidades de valorização
  (`inventory.variant_stock.valued`, `inventory.variant_stock.revalued`,
  `inventory.material_stock.valued`, `inventory.material_stock.revalued`);
  filtros e rótulos delas podem sair.

### Inventory (`openapi-admin-inventory.yaml` 3.0.0)

- Removida a consulta de disponibilidade por material (2.0.0).
- Movimentos de variante não trazem mais os motivos `production_output` e
  `production_output_reversal` (2.0.0).
- Removidas todas as rotas de valorização (3.0.0).
- Movimentos de variante e de material **não aceitam** `unit_cost`: o campo é
  recusado com `422`, como qualquer campo desconhecido. Remova o campo de custo
  dos formulários de entrada e ajuste.

### Materials (`openapi-admin-materials.yaml` 3.0.0)

- Movimentos de material não trazem mais os motivos `production_consumption`,
  `production_loss` e `production_return` (2.0.0).
- O material (`Material`, na lista, no detalhe e nas respostas de criação,
  edição e status) ganha dois campos sempre presentes (3.0.0):
  - `unit_cost`: string decimal com seis casas, em BRL por unidade-base do
    material (por exemplo `"24.000000"` por metro), ou `null` sem custo;
  - `unit_cost_updated_at`: data e hora da última mudança, ou `null`.
- Nova rota `PUT /api/v1/admin/materials/{material_id}/unit-cost`, com
  `materials.manage`:
  - corpo `{"unit_cost": "12.50"}` grava o custo; `{"unit_cost": null}` limpa;
  - a chave é obrigatória; valores negativos, com mais de seis casas, numéricos
    (sem aspas) ou campos extras respondem `422`;
  - resposta `204` sem corpo; recarregue o material para exibir o valor.
- O custo é atualizado sozinho a cada recebimento de compra: vira o valor
  rateado da linha (com frete, desconto e outros custos) dividido pela
  quantidade recebida na unidade-base. É o **último preço**, não uma média.
  Uma edição manual vale até o próximo recebimento; vale avisar isso na tela.

### Procurement (`openapi-admin-procurement.yaml` 1.2.0)

- Nenhum campo mudou. Depois de registrar um recebimento, recarregue os
  materiais afetados se a tela exibir o custo unitário.

## Próximas mudanças

Os ciclos seguintes vão alterar, nesta ordem: produto e variante (R3), estoque
na variante (R4), lista de materiais e custos da variante (R5) e fotos (R6).
Cada ciclo atualiza este documento.
