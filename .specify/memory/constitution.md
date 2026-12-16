# FDC Backend Constitution

## Core Principles

### I. Modular Monolith and Domain Ownership

The backend MUST remain a modular Rust monolith unless an approved decision establishes a concrete operational need for another architecture. Each bounded context owns its rules and data. Domain code MUST protect business invariants without depending on Axum, SQLx, HTTP, DTOs, JWTs, provider SDKs, or infrastructure. Application code coordinates use cases and ports; infrastructure implements persistence and external adapters; presentation translates HTTP contracts and delegates to application use cases. Contexts MUST NOT read or mutate another context's private tables. DDD, Clean Architecture, and SOLID are tools for preserving these boundaries, not reasons to add generic repositories, traits for every type, or abstractions without demonstrated value.

### II. Tenant Isolation and Secure Authorization

Every tenant-owned read and write MUST use a tenant scope authorized by the backend from identity and membership; a client-supplied tenant ID is never authority. Authentication, authorization, and SaaS entitlement are distinct checks. Administrative users and consumer identities remain separate. Public APIs expose only published, purchase-relevant data and MUST NOT reveal internal costs, margins, exact physical stock, credentials, or drafts. Secrets MUST stay out of source control, API responses, and logs. Errors and observability data MUST not disclose credentials, SQL, stack traces, or unnecessary personal data.

### III. Test-First Behavior and Verifiable Quality

Implementations SHOULD follow Red-Green-Refactor: add a focused test for the expected behavior or invariant, observe it fail for the intended reason, implement the smallest change, and rerun it. Domain tests MUST be fast and independent of I/O. Application tests MUST cover relevant authorization, orchestration, transaction, and idempotency behavior using test doubles where suitable. PostgreSQL integration tests MUST cover migrations, constraints, tenant isolation, and concurrency when affected. HTTP and architecture tests MUST protect API behavior and dependency boundaries where applicable. A task is not complete merely because it compiles; report only checks actually run, and never weaken or remove tests to obtain a pass.

### IV. Explicit Contracts and Durable Data Integrity

The REST API MUST be versioned under `/api/v1`; externally observable contract changes MUST update OpenAPI and relevant documentation. Domain, persistence, and HTTP representations remain distinct. Persisted business data MUST preserve its invariants through typed errors, database constraints, foreign keys, indexes, and short transactions as appropriate. Use UUIDs for public identifiers, UTC `timestamptz` for instants, and exact decimal values with explicit currency for money; floating-point types MUST NOT represent money. Repeatable commands MUST define idempotency scope and behavior. Concurrent changes to inventory, checkout, receiving, coupons, payments, and webhooks MUST have an explicit concurrency strategy and tests proportional to risk. Business history uses snapshots where later edits must not rewrite past transactions.

### V. Incremental Delivery and Simplicity

Work MUST stay within the user-requested session and the accepted scope of its delivery part. Prefer the smallest coherent change and reuse established project conventions. Do not introduce microservices, distributed brokers, Kubernetes, new frameworks, or unrelated refactors without an explicit requirement and decision. Do not silently decide unresolved product, security, provider, or state policies; stop at the relevant gate, explain the impact, and request a decision. Preserve existing user changes and do not perform destructive Git operations or create commits unless requested.

## Scope and Technical Constraints

The product is a multi-tenant commerce and management SaaS for stores, initially focused on fashion. The backend is built with Rust, Axum, PostgreSQL, and SQLx as a modular monolith. The MVP backend is delivered sequentially:

1. Part 1 provides administrative APIs and foundations, including identity, permissions, tenant isolation, catalog, inventory and procurement capabilities, customers, coupons, and internal notifications, followed by industrial operations (Cycles 16–22): inventory valuation, productive resources, versioned bills of materials and routings per variant, production orders, and estimated, standard, and actual costing.
2. Part 2 provides storefront APIs and sales without a payment gateway, including published content, consumer identity, cart, coupons, shipping estimates, checkout, orders, and sales indicators.
3. Part 3 adds approved payments and external integrations after the gates for Parts 1 and 2 pass.

The detailed acceptance criteria and session order live in [Part 1](../../docs/backend_parte_1_admin.md), [Part 2](../../docs/backend_parte_2_loja.md), and [Part 3](../../docs/backend_parte_3_integracoes.md); architectural definitions live in [the architecture document](../../docs/arquitetura_plano.md). These plans cover backend/API work only; frontend work is planned separately.

For this MVP, SaaS subscription management and platform payments, platform commission or split, tax-document issuance, and cloud-specific deployment are out of scope. Production/BOM and industrial costing are in scope for Part 1 as defined in Cycles 16–22 of the Part 1 plan; any remaining exclusions within that area are recorded in the Part 1 industrial scope ADR. Shipping carrier integration requires an explicit product decision and an approved provider. Mercado Pago is the first gateway evaluated for Part 3, not an assumption that every capability is available: OAuth, connected accounts, charges, refunds, and webhooks MUST follow current official documentation and explicit approval. If a required capability or account model is unavailable or unapproved, stop that integration and ask for a decision. Parts 1 and 2 MUST remain usable and testable without external payment credentials.

## Delivery Workflow

Before implementation, identify the requested plan session and acceptance criteria; read the architecture, relevant ADRs, neighboring code, tests, and contracts. State a falsifiable behavior hypothesis, the owning context and layers, relevant invariants and tenant scope, and the focused test that could disprove the hypothesis. Check authorization, transaction boundaries, concurrency, idempotency, and external side effects. If a blocking decision is missing, present options instead of inventing policy.

Implement only the authorized session. Keep handlers thin, update tests and API documentation when behavior or contracts change, and add or revise migrations when persistence changes. After editing, run the narrowest relevant test first, then applicable repository gates such as `cargo fmt --check`, `cargo clippy`, and `cargo test` when available and configured. Fix a focused failure before broadening validation. Do not mark plan items complete until their acceptance criteria and applicable checks pass.

At handoff, report the session and bounded contexts changed, relevant files and migrations, validation commands and results, unresolved decisions or external blockers, and the next planned session. Do not claim unrun tests or completed work that has not passed its acceptance criteria.

## Governance

This constitution governs feature specifications, plans, implementation, and review. The architecture and part plans provide the detailed technical and acceptance criteria and MUST be read together with it. If they conflict with a later approved ADR or product decision, pause the affected work and surface the conflict; do not silently select a source of truth. Every task and review MUST assess applicable principles, security, tenant isolation, tests, and scope.

Amendments require an explicit rationale and must update this document and any affected architecture or delivery plans so that guidance remains consistent. Use semantic versioning: MAJOR for incompatible changes to principles or governance, MINOR for new principles or materially expanded obligations, and PATCH for clarifications and non-semantic wording changes. Record the last amendment date in ISO `YYYY-MM-DD` format. The ratification date is the original adoption date and MUST remain unchanged by later amendments.

**Version**: 1.1.0 | **Ratified**: TODO(RATIFICATION_DATE): confirm original adoption date | **Last Amended**: 2026-12-15
