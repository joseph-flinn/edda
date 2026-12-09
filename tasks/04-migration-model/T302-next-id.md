# T302 — `next_id` computation and 9999 guard

**Set:** 4 — Migration model
**Depends on:** T301
**Spec:** Req 13, 14, 18; Design 1.d, 3.i, 4.f; Req 37
**Accepted defaults:** A4, A14
**Scope:** `src/migration/id.rs`

## Goal

`next_id` is computed the same way by `init`, `create` and `finalize`, and the
`9999` ceiling fails before any file is written.

## Deliverables

- `pub fn next_id(inv: &Inventory) -> u16` implementing Req 14 (A4):
  `max(index over Inventory::counted_entries()) + 1`, i.e. over the `migrations/` and
  `transition_migrations/` folders only, or `0` when both hold no index. Files still in
  `finalization_migrations/` do **not** contribute (Req 12); once `finalize` moves one
  into `migrations/` it counts like any other migration (Req 25) because grouping is by
  folder (T301).
- `pub fn allocate(inv: &Inventory) -> Result<u16>` — returns `next_id` or
  `Err(E_ID_SPACE_EXHAUSTED)` (6) when `next_id > 9999`.
- `pub fn format_id(id: u16) -> String` — `%04`.
- `pub fn transition_id_for(base: u16) -> Result<u16>` — `base + 1`, exhausted check
  included (Req 14).
- Unit tests.

## Acceptance criteria (deterministic)

1. Test `id::tests::empty_inventory_is_zero`: `next_id == 0`, `format_id(0) == "0000"`.
2. Test `id::tests::max_of_migrations_and_transitions_plus_one` with fixtures:
   - migrations `0000_init_migrator`, `0001_a` → `2`
   - plus transition `0002_transition_0001_a` → `3`
   - migrations up to `0009_a` with transitions `0010_transition_0009_a` → `11`
3. Test `id::tests::finalization_files_do_not_advance_next_id`: adding
   `finalization_migrations/0042_finalize_0001_a.sql` leaves `next_id` unchanged, while
   the same file placed in `migrations/` raises `next_id` to `43` (Req 25).
3b. Test `id::tests::next_id_ignores_gaps`: indexes `0000`, `0005` → `next_id == 6`.
4. Test `id::tests::allocate_at_ceiling`: highest existing index `9999` →
   `allocate` returns `code == E_ID_SPACE_EXHAUSTED` (`as_i32() == 6`).
5. Test `id::tests::allocate_below_ceiling`: highest `9998` → `Ok(9999)`.
6. Test `id::tests::transition_id_for_exhausts_at_9999`
   (`transition_id_for(9999)` → `E_ID_SPACE_EXHAUSTED`) and `transition_id_for(1) == 2`.
7. Test `id::tests::formats_are_zero_padded`: `format_id(7) == "0007"`,
   `format_id(9999) == "9999"`.
8. `cargo test migration::id` passes.

## Out of scope

Writing/renaming files (T400, T403, T405, T410).
