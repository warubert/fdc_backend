# Data Model: Ficha técnica e roteiro versionados por variante (Ciclo 18)

Contexto dono: **Product Engineering** (`engineering`). Decisões em [research.md](research.md) (R2–R13). Todas as tabelas carregam `tenant_id` com FK para `tenants(id) ON DELETE CASCADE`. Migration nova: `migrations/0023_engineering.sql`.

## Domínio (`src/engineering.rs`, puro)

### Value objects

| Tipo | Regra |
|---|---|
| `SpecificationVersionId(Uuid)` | ID tipado da versão (variante, material, centro e máquina usam os IDs dos contextos donos) |
| `VersionNumber(u32)` | ≥ 1, sequencial por variante, nunca reaproveitado |
| `SpecificationStatus` | `Draft`, `Approved`, `Obsolete`; transições só `Draft→Approved`, `Approved→Obsolete` |
| `DraftRevision(u32)` | ≥ 1; incrementa a cada alteração do rascunho |
| `ItemKind` | `DirectMaterial` (`direct_material`), `Packaging` (`packaging`) |
| `ItemQuantity` | decimal > 0, escala ≤ 6, ≤ 999.999.999.999,999999; sem arredondar |
| `PlannedLossPercent` | decimal 0 ≤ p < 100, escala ≤ 4 |
| `OperationSequence(u16)` | 1–9.999, única na versão |
| `OperationName` | 1–100 caracteres após aparar, sem caracteres de controle |
| `OperationMinutes` | decimal ≥ 0, escala ≤ 6, ≤ 999.999,999999 |
| `VersionNotes` | opcional, ≤ 1.000 caracteres; vazio = ausente |

### Entidades

**SpecificationItem**
- `material_id: MaterialId`, `kind: ItemKind`, `quantity: ItemQuantity`, `unit: UnitOfMeasure` (do domínio Materials), `base_quantity: Decimal` (convertida, escala ≤ 6, > 0), `planned_loss: PlannedLossPercent`.
- Derivado: `gross_base_quantity() = base_quantity × (1 + planned_loss/100)` (sem arredondar).
- Criação recebe o perfil do material (`base_unit`, unidade permitida) e converte por `factor_to_reference`; conversão com mais de 6 casas → `QuantityPrecision`; unidade não permitida → `UnitNotAllowed`.

**RoutingOperation**
- `sequence`, `name`, `work_center_id: WorkCenterId`, `machine_id: Option<MachineId>`, `setup_minutes`, `run_minutes_per_unit`; regra: ao menos um tempo > 0.

**SpecificationContent** (conteúdo editável)
- `notes`, `items: Vec<SpecificationItem>` (≤ 200, material único), `operations: Vec<RoutingOperation>` (≤ 100, sequência única, ordenadas por sequência).

**SpecificationVersion** (raiz da versão)
- `id`, `tenant_id`, `variant_id`, `number` (VersionNumber), `status` (SpecificationStatus), `revision` (DraftRevision), `source_version_id: Option<_>` (nulo se `origin = Empty`), `origin: Empty | Revision | Copy`, `content` (SpecificationContent), `created_by`, `created_at`, `approved_by`, `approved_at` (presentes sse `status ≠ Draft`), `obsoleted_by`, `obsoleted_at` (presentes sse `status = Obsolete`).
- Operações de domínio: `replace_content(expected_revision, content)` (só `Draft`; revisão igual; incrementa); `approve(expected_revision, actor, at)` (só `Draft`; revisão igual; ≥ 1 item e ≥ 1 operação); `make_obsolete(actor, at)` (só `Approved`); `is_deletable()` (só `Draft`). Aprovar uma versão já `Approved` ou tornar obsoleta uma já `Obsolete` não chega ao domínio: a aplicação/repositório detecta o estado de destino e devolve a versão sem gravar nem auditar (FR-028).
- Verificação de prontidão para aprovar recebe um relatório de referências (ativas, unidade permitida, máquina no centro) e devolve o primeiro erro tipado.

### Erros de domínio (`EngineeringError`)

`InvalidQuantity`, `QuantityPrecision`, `InvalidLoss`, `InvalidMinutes`, `InvalidSequence`, `InvalidName`, `InvalidNotes`, `DuplicateMaterial`, `DuplicateSequence`, `TooManyEntries`, `UnitNotAllowed`, `InvalidTransition`, `StaleRevision`, `IncompleteSpecification`, `InactiveReference`, `MachineWorkCenterMismatch`, `ArchivedVariant`.

## Persistência (`migrations/0023_engineering.sql`)

### `engineering_variant_specifications` (cabeçalho, lock da variante)

| Coluna | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | PK parte |
| variant_id | UUID | PK parte; FK `(tenant_id, variant_id)` → `catalog_variants (tenant_id, id)` RESTRICT |
| next_version_number | INTEGER | ≥ 1, default 1 |
| created_at | timestamptz | default now() |

### `engineering_specification_versions`

| Coluna | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | FK `tenants(id)` CASCADE; parte de `UNIQUE (tenant_id, id)` e `UNIQUE (tenant_id, variant_id, id)` |
| id | UUID | PK |
| variant_id | UUID | FK `(tenant_id, variant_id)` → cabeçalho RESTRICT |
| version_number | INTEGER | ≥ 1; `UNIQUE (tenant_id, variant_id, version_number)` |
| status | TEXT | `draft`/`approved`/`obsolete` |
| revision | INTEGER | ≥ 1 |
| origin | TEXT | `empty`/`revision`/`copy`; `CHECK (origin <> 'empty' OR source_version_id IS NULL)` (ver nota) |
| source_version_id | UUID NULL | FK `(tenant_id, source_version_id)` → versões `(tenant_id, id)` `ON DELETE SET NULL (source_version_id)`; obrigatório na criação quando `origin <> 'empty'` (regra da aplicação), pode ficar nulo depois — ver nota |
| notes | TEXT NULL | ≤ 1000 |
| creation_idempotency_key | UUID | `UNIQUE (tenant_id, creation_idempotency_key)` |
| created_by | UUID | NOT NULL; FK `users(id)` RESTRICT |
| approved_by | UUID NULL | FK `users(id)` RESTRICT; presente sse `status <> 'draft'` |
| obsoleted_by | UUID NULL | FK `users(id)` RESTRICT; presente sse `status = 'obsolete'` |
| created_at | timestamptz | NOT NULL, default now() |
| approved_at | timestamptz NULL | presente sse `status <> 'draft'` |
| obsoleted_at | timestamptz NULL | presente sse `status = 'obsolete'` |

Índices: `UNIQUE (tenant_id, variant_id) WHERE status='approved'`; `UNIQUE (tenant_id, variant_id) WHERE status='draft'`; `(tenant_id, variant_id, version_number)` para listagem.

Nota sobre `source_version_id`: a origem pode ser um rascunho (de outra variante) que depois é excluído. Para não bloquear a exclusão do rascunho nem deixar referência órfã, a FK usa `ON DELETE SET NULL (source_version_id)` e o `CHECK` só exige `source_version_id` nulo quando `origin = 'empty'`; a resposta mostra `origin` e `source_version_id: null` quando a origem foi excluída. O gatilho de imutabilidade permite essa única alteração (`source_version_id` para nulo) também em versões aprovadas/obsoletas.

### `engineering_creation_requests` (idempotência da criação, R6)

| Coluna | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | PK parte; FK `tenants(id)` CASCADE |
| idempotency_key | UUID | PK parte |
| variant_id | UUID | variante pedida |
| source_version_id | UUID NULL | origem pedida (sem FK: registro do pedido) |
| notes | TEXT NULL | observação pedida |
| version_id | UUID NULL | versão criada; FK `(tenant_id, version_id)` → versões `ON DELETE SET NULL (version_id)` |
| created_at | timestamptz | |

### `engineering_specification_items`

| Coluna | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | FK `tenants(id)` CASCADE |
| version_id | UUID | FK `(tenant_id, version_id)` → versões CASCADE |
| material_id | UUID | FK `(tenant_id, material_id)` → `materials` RESTRICT (`NO ACTION` desde a migration 0024); PK `(tenant_id, version_id, material_id)` (material único na versão) |
| position | SMALLINT | 1–200, `UNIQUE (tenant_id, version_id, position)` (ordem de apresentação) |
| kind | TEXT | `direct_material`/`packaging` |
| quantity | NUMERIC(18,6) | > 0 |
| unit_code | TEXT | FK `(tenant_id, material_id, unit_code)` → `materials_unit_conversions (tenant_id, material_id, unit_code)` RESTRICT (`NO ACTION` desde a migration 0024) |
| base_unit_code | TEXT | unidade-base do material no momento da gravação (snapshot exibido como `Item.base_unit`); FK `(tenant_id, material_id, base_unit_code)` → `materials_unit_conversions` RESTRICT (decisão D14) |
| base_quantity | NUMERIC(18,6) | > 0 |
| planned_loss_percent | NUMERIC(7,4) | `>= 0 AND < 100` |

Índices: `(tenant_id, material_id)` (FK e uso), `(tenant_id, material_id, unit_code)`.

### `engineering_specification_operations`

| Coluna | Tipo | Regra |
|---|---|---|
| tenant_id | UUID | FK `tenants(id)` CASCADE |
| version_id | UUID | FK `(tenant_id, version_id)` → versões CASCADE |
| sequence | SMALLINT | 1–9999; PK `(tenant_id, version_id, sequence)` |
| name | TEXT | 1–100 caracteres |
| work_center_id | UUID | FK `(tenant_id, work_center_id)` → `resources_work_centers` RESTRICT |
| machine_id | UUID NULL | FK `(tenant_id, machine_id)` → `resources_machines` RESTRICT |
| setup_minutes | NUMERIC(12,6) | ≥ 0 |
| run_minutes_per_unit | NUMERIC(12,6) | ≥ 0; `CHECK (setup_minutes > 0 OR run_minutes_per_unit > 0)` |

Índices: `(tenant_id, work_center_id)`, `(tenant_id, machine_id) WHERE machine_id IS NOT NULL`.

### Gatilhos (R10)

- `engineering_versions_guard`: `BEFORE UPDATE` recusa mudar colunas de identidade/origem/criação/chave; recusa mudar `notes`/`revision` fora de `draft`; só permite transições `draft→approved` e `approved→obsolete`; `BEFORE DELETE` recusa excluir versão fora de `draft` (exceto quando o tenant está sendo removido: o cabeçalho/tenant já não existe).
- `engineering_content_guard` (itens e operações): `BEFORE INSERT OR UPDATE OR DELETE` recusa quando a versão-mãe existe e não está em `draft`.

### Auditoria

Amplia `audit_events_action_check` (lista vigente da `0022` + `engineering.specification_version.{created,revised,copied,updated,deleted,approved,obsoleted}`) e `audit_events_entity_type_check` (+ `specification_version`).

## Transições de estado

```text
          create (vazio | revisão | cópia)
                 │
                 ▼
             ┌───────┐  PUT (revision)  ┌───────┐
             │ draft │ ───────────────▶ │ draft │ (revision+1)
             └───────┘                  └───────┘
               │   │ DELETE
               │   └──────────▶ (excluído; número não reaproveitado)
     approve   │ (revision, ≥1 item, ≥1 operação, refs ativas, variante não arquivada)
               ▼
           ┌──────────┐   approve de outro rascunho / obsolete
           │ approved │ ─────────────────────────────────────▶ ┌──────────┐
           └──────────┘                                         │ obsolete │
                                                                └──────────┘
```

## Portas (aplicação)

- `EngineeringRepository` (Engineering): leitura/listagem de versões, criação (com cabeçalho e lock), substituição de conteúdo, exclusão, aprovação (com obsolescência da vigente) e obsolescência, cada operação em uma transação curta com auditoria. Recebe da aplicação o resultado do domínio.
- Referências de Catalog, Materials e Resources: sem porta de aplicação própria; lidas dentro da transação pelos métodos de `EngineeringRepository` através dos adapters dos contextos donos (`variant_status_on_connection`, `material_unit_profile_on_connection`, `work_center_status_on_connection`, `machine_profile_on_connection`, R8) e entregues ao domínio como `ReferenceReport` (valor puro com estado da variante, perfil de cada material/unidade, estado de cada centro e perfil de cada máquina) avaliado por `ApprovalReadiness` e pela verificação de referências novas/trocadas do `replace_content`.
- `Clock` não é necessário (instantes vêm do banco).
