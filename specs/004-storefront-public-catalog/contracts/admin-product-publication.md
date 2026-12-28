# Contrato admin — publicação de produto na vitrine

Base: `/api/v1/admin/storefront`. Todas exigem sessão administrativa (cookie/Bearer conforme Parte 1) e tenant da membership. Erros no formato `ApiError` existente. Documentar em `docs/openapi-admin-storefront.yaml`.

| Método e rota | Permissão | Sucesso | Erros |
|---|---|---|---|
| `GET /products?limit=&offset=` | `storefront.content.read` | `200 {items: [ProductPublicationView], total}` | `401`, `403`, `422 validation_error` (limit e offset com o mesmo padrão e limites das listas admin existentes — padrão 25) |
| `GET /products/{product_id}` | `storefront.content.read` | `200 ProductPublicationState` | `401`, `403`, `404 not_found` (produto inexistente na loja ou de outra loja), UUID malformado no caminho segue o mesmo tratamento das rotas admin existentes com `{id}` (conferir no código e documentar no OpenAPI) |
| `POST /products/{product_id}/publish` | `storefront.content.manage` | `200 ProductPublicationState` (no-op se já publicado) | `401`, `403`, `404`, `409 product_not_publishable` (`draft`/`archived`) |
| `POST /products/{product_id}/unpublish` | `storefront.content.manage` | `200 ProductPublicationState` | `401`, `403`, `404`, `409 invalid_transition` (não publicado) |

```json
// ProductPublicationView
{ "product_id": "uuid", "name": "Camiseta", "slug": "camiseta", "catalog_status": "active",
  "published_at": 1767000000, "visible": true }

// ProductPublicationState
{ "product_id": "uuid", "published": true, "published_at": 1767000000, "catalog_status": "active", "visible": true }
// não publicado: "published": false, "published_at": null, "visible": false
```

Auditoria na mesma transação, só em mudança efetiva: `storefront.product.published`, `storefront.product.unpublished` (alvo = produto, ator = usuário, instante).
