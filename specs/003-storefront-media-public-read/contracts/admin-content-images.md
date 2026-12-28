# Contrato — Imagens de conteúdo na API administrativa

Fonte publicada: `docs/openapi-admin-storefront.yaml` (atualizada na implementação). Prefixo `/api/v1`, `Authorization: Bearer <JWT>`, tenant da sessão, erro comum `{"error":{"code","message"}}`. **R** = `storefront.content.read`, **C** = `storefront.content.manage`.

Upload: corpo binário cru (como as fotos do catálogo/material), limite de transporte `PHOTO_MAX_BYTES` (5 MiB); o tipo é reconhecido pela assinatura do arquivo, o `Content-Type` declarado é ignorado.

| Método | Caminho | Perm. | Sucesso | Erros específicos |
|---|---|---|---|---|
| PUT | `/admin/storefront/banners/{banner_id}/image` | C | 200 `ContentImage` | 422 `photo_too_large`, 422 `unsupported_photo_type`, 422 `validation_error` (vazio), 404, 503 |
| GET | `/admin/storefront/banners/{banner_id}/image` | R | 200 binário (imagem do **rascunho**), `Cache-Control: private, no-cache` | 404 (sem imagem/inexistente/outro tenant), 503 |
| DELETE | `/admin/storefront/banners/{banner_id}/image` | C | 204 | 404 (sem imagem) |
| PUT | `/admin/storefront/store-information/logo` | C | 200 `ContentImage` | mesmos de cima + 409 `store_information_draft_missing` |
| GET | `/admin/storefront/store-information/logo` | R | 200 binário (logo do rascunho) | 404, 503 |
| DELETE | `/admin/storefront/store-information/logo` | C | 204 | 404 (sem logo) |

`ContentImage`: `{ id: uuid, content_type: "image/jpeg"|"image/png"|"image/webp", size_bytes: int, uploaded_at: int (Unix s) }`. Nunca contém a chave de storage.

## Mudanças nas visões existentes

- `Banner` (rascunho e publicado, nas visões `GET/PUT /admin/storefront/banners[/{id}]`): novo campo `image: ContentImage | null`.
- `StoreInformation` (rascunho e publicado): novo campo `logo: ContentImage | null`.
- O PUT de banner e de informações **não** aceita nem altera imagem/logo (campos extras são ignorados pelo DTO de entrada); imagem só pelas rotas acima.
- `POST /banners/{id}/publish` e `/schedule`: `409 banner_image_required` só quando o **rascunho** não tem imagem; com imagem, seguem a máquina de estados do ADR-028.
- Remover a imagem do rascunho não altera a versão publicada.

## Idempotência

- `PUT` de imagem não deduplica por conteúdo: cada envio gera uma imagem nova (novo `id`), mas o estado final é sempre "uma imagem no rascunho"; repetir o envio é seguro e a imagem anterior não referenciada é removida.
- `DELETE` repetido responde `404` na segunda vez (o item já não tem imagem); o estado final é o mesmo.

## Regras de consistência

- Falha do storage no envio → `503 service_unavailable`, nada gravado.
- Objeto antigo é apagado do storage só depois do commit e só se nenhuma versão o referencia.
