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

Contratos OpenAPI removidos: `openapi-admin-resources.yaml`,
`openapi-admin-engineering.yaml`, `openapi-admin-costing.yaml` e
`openapi-admin-production.yaml`.

## Papéis e permissões

- O papel `production_manager` não existe mais. Remova-o de seletores de
  papel, convites e textos. Convidar ou trocar alguém para ele responde `422`.
  Quem tinha esse papel passou a `auditor`.
- As permissões `resources.*`, `engineering.*`, `costing.*` e `production.*`
  não existem mais. Remova verificações de interface baseadas nelas.

## Mudanças por contrato

### Identity (`openapi-admin-identity.yaml` 2.0.0)

- O enum de papéis não tem mais `production_manager`.

### Inventory (`openapi-admin-inventory.yaml` 2.0.0)

- Removida a consulta de disponibilidade por material.
- Movimentos de variante não trazem mais os motivos `production_output` e
  `production_output_reversal`.

### Materials (`openapi-admin-materials.yaml` 2.0.0)

- Movimentos de material não trazem mais os motivos `production_consumption`,
  `production_loss` e `production_return`.

## Próximas mudanças

Os ciclos seguintes vão alterar, nesta ordem: valorização do estoque e custo
unitário do material (R2), produto e variante (R3), estoque na variante (R4),
lista de materiais e custos da variante (R5) e fotos (R6). Cada ciclo atualiza
este documento.
