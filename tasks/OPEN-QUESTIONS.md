# Open questions — all accepted (record)

All nine questions were accepted with their proposed defaults on 2026-12-08; Q10–Q11 (set 8, D1) were answered on 2026-12-31. They now
live as binding decisions **A16–A24 in [`README.md`](README.md)** (§"Spec ambiguities and
the decisions used by these tasks"), which is the single source of truth. Nothing in the
task set is blocked.

This file is kept only as the record of what was asked and what was chosen.

| Q | Question (abridged) | Accepted answer | Now | Blocks tasks |
|---|---------------------|-----------------|-----|--------------|
| Q1 | Brownfield `init` "imports" migrations while Req 17 forbids `init` applying anything — seed via the generated `init_migrator` file? | Yes: `{next_id}_init_migrator.sql` carries `INSERT OR IGNORE` seed rows; `init` writes no DB state | A16 | T401, T603 |
| Q2 | Non-`.sql` file inside a migrations folder (Req 21)? | Fail, exit 8 (`E_IO`), naming the file; dotfiles ignored | A17 | T301, T411, T604 |
| Q3 | `edda create -d postgres` / `-d d1` while Req 5/6 are `[future]`? | Refuse with exit 9 (`E_BACKEND`), write no file; `-d sqlite` is the only value that generates files | A18 | T003, T102, T403 |
| Q4 | Does `init` overwrite `edda.yaml`? | Never overwrite; valid file kept, invalid file exits 3 | A15 | T103, T400, T402 |
| Q5 | Are migration contents (checksums) compared to the DB? | Name-only; an edited applied file is not drift | A19 | T304, T412 |
| Q6 | Confirm check-order precedence | A8 as written is binding (2 → 3 → 4 → 9 → 6 → 8 → 5/7/1) | A20 | T102, T412, T502 |
| Q7 | `--json` on `version`? | Yes: `{"ok":true,"version":"..."}`, `--json` is global | A21 | T003, T501 |
| Q8 | `edda apply` when drift exists? | Exit 0; only `status` detects drift | A22 | T604 |
| Q9 | `list` with a missing migrations folder, given Design 5.c lists only 2/3/8? | Exit 4; Design 5.c read as "never 5, 7 or 9" | A23 | T411 |
| Q10 | How is a separate (e.g. dev) environment selected? (asked 2026-12-31) | Global `--env <ENV>` reads `<ENV>.edda.yaml`, for any backend; `dev_suffix` and `--dev` removed | A26 | T703, T704 |
| Q11 | Can edda use wrangler's `d1_migrations` table? (asked 2026-12-31) | Import once at `init` (`--import-wrangler`); runtime sharing is `[future]` | A29 | T707 |
| — | Test-only env hooks used to make Req 34/37/38/40 deterministic | Accepted, env-gated and commented as test-only | A24 | T005, T402, T407, T408, T410, T604 |

If any of these is later overridden, edit the `A` row in `README.md` first and then the
tasks listed in the last column — never the other way round.
