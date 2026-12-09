# Architecture

How PINS is built and how far it scales. Docs only: a change here never builds, ships or
restarts anything.

- [LIMITS.md](LIMITS.md): every rate limit, cap and price PINS runs into, and what PINS uses
  of each.
- [SCALE.md](SCALE.md): what 10 to 1,000,000 users need, worked out from LIMITS.md. When a
  value in LIMITS.md changes, update SCALE.md in the same commit.
- [x-provider-architecture.md](x-provider-architecture.md): the review of X data providers
  (2026-11-27).
- [DMM.md](DMM.md): market making, what the research found and how PINS uses it
  (2026-12-09).
