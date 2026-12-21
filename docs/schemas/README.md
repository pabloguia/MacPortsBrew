# JSON schemas

Every read command supports `--json`, and every payload carries a
`schemaVersion`. Human-readable output may change freely; **`--json` output is
a compatibility surface.**

| Command | Schema | Version |
|---|---|---|
| `macportsbrew analyze --json`, `status --json`, `list --json` | [`analysis.v1.md`](analysis.v1.md) | 1 |
| `macportsbrew explain <pkg> --json` | [`explain.v1.md`](explain.v1.md) | 1 |
| `macportsbrew plan <pkg> --to <provider> --json` | [`plan.v3.md`](plan.v3.md) (version 2, [superseded](plan.v2.md); version 1, [superseded](plan.v1.md)) | 3 |
| `macportsbrew migrate <pkg> --to <provider> [--yes] [--dry-run] --json` | [`migrate.v3.md`](migrate.v3.md) (version 2, [superseded](migrate.v2.md); version 1, [superseded](migrate.v1.md)) | 3 |
| `macportsbrew doctor --json` | [`doctor.v1.md`](doctor.v1.md) | 1 |
| `macportsbrew history --json` | [`history-list.v1.md`](history-list.v1.md) | 1 |
| `macportsbrew history show <id> --json` | [`history-show.v1.md`](history-show.v1.md) | 1 |
| `macportsbrew restore --plan --run <id> --json` | [`restore.v3.md`](restore.v3.md) (version 2, [superseded](restore.v2.md); version 1, [superseded](restore.v1.md)) | 3 |
| `macportsbrew history acknowledge <id> [--yes] --json` | [`history-acknowledge.v1.md`](history-acknowledge.v1.md) | 1 |
| `macportsbrew snapshot` (the file it writes) | [`snapshot.v1.md`](snapshot.v1.md) | 1 |
| A mutating run's record in the state directory, `history/run-<id>.json` | [`history.v4.md`](history.v4.md) (version 3, [still read](history.v3.md); version 2, [still read](history.v2.md); version 1, [superseded](history.v1.md), was never written) | 4 |
| The interrupted-run marker in the state directory, `interrupted-run.json` | [`run-marker.v2.md`](run-marker.v2.md) (version 1, [superseded](run-marker.v1.md), was never written) | 2 |

## The compatibility rule

**Backward-compatible** — no version bump, but note it in
[`../../CHANGELOG.md`](../../CHANGELOG.md):

- adding an optional field;
- adding a value to an enumeration whose consumers already handle an unknown
  value (`UNKNOWN` exists in most of them precisely so that they can).

**Breaking** — requires bumping `schemaVersion`, adding the next `*.vN.md`
document beside the previous one, and an entry in
[`../spec-evolution.md`](../spec-evolution.md) written in the same change:

- removing or renaming a field;
- changing a field's type or its cardinality;
- removing an enumeration value, or changing what an existing one means;
- changing the shape of a tagged union, including its tag name.

The previous document is not deleted when the next version arrives. A consumer pinned to the earlier version needs to be able to read what it agreed to.

## Conventions across all of them

- **Field names are `camelCase`.** Enumeration values are
  `SCREAMING_SNAKE_CASE`, except `machine.architecture`, which is `snake_case`
  because that is how both providers spell it (`x86_64`, `arm64`).
- **Tagged unions carry their tag inside the object.** The tag field is named
  per union — `state`, `kind`, `owner`, `elevation`, `check` — and is
  documented with the union.
- **Optional fields are omitted, not null**, except where a table says
  otherwise. Empty collections are usually omitted too.
- **Maps are ordered by key** and arrays are sorted where the domain has an
  order, so the same input produces the same bytes (INV-15).
- **JSON goes to stdout and nothing else does.** Progress, warnings and prompts
  go to stderr.
- **Nothing here is localised.** Identifiers, reason ids, error ids and rule
  ids are stable English regardless of `--language`; the locale affects human
  output only.
- **`reason` objects carry no text.** A `Reason` is
  `{ id, params?, rule? }` — a stable identifier, its named string parameters,
  and the rule that emitted it where one did. The consumer renders it, or
  displays the identifier. The `confidence` and `threshold` parameters of
  `reason.mapping_confidence_below_threshold` are `Confidence` identifiers
  (`NONE` … `EXACT`), whichever rule or planner guard emitted the reason; a
  `class` parameter is a class identifier (`GUI_APP`, …), and a `state`
  parameter a withdrawal state (`DISABLED`, `DEPRECATED`, `REPLACED`), by the
  same rule (SE-064).

## Exit codes

Documented once, in
[`../spec/06-cli-and-ux.md`](../spec/06-cli-and-ux.md), and implemented in
`crates/domain/src/error.rs`:

| Code | Meaning | `ErrorId` |
|---|---|---|
| 0 | success | — |
| 1 | generic failure | `PACKAGE_NOT_FOUND`, `NOT_IMPLEMENTED_IN_THIS_PASS`, `IO`, `INTERNAL` |
| 2 | usage error | `USAGE`, `NO_SCRIPT_ROUTE` (work order 16 part K-5: `migrate --yes --plan-digest` for an `ADVANCED_REMOVAL` plan, which only a person at a terminal can confirm; refused before any digest is compared, in every build, stdout empty) |
| 3 | partial success | — (execution only; not reachable in this build) |
| 4 | blocked by a safety check | `SAFETY_BLOCKED`, `PLAN_NOT_SHOWN` (the plan to run is not the one confirmed: under `migrate --yes --plan-digest`, a digest that is not the plan's, in every build; otherwise execution only, not reachable in this build), `SAFETY_UNVERIFIABLE`, `PROVIDER_LOCKS_NOT_DETERMINED` (whether a provider's own lock was held could not be determined under the run lock; DP-030 (b); execution only, not reachable in this build), `PROVIDER_PRESENCE_UNPROVEN` (reserved; no longer raised since DP-026), `RUN_INTERRUPTED` (a marker names a run never accounted for; raised only by a mutating run, not reachable in this build), `PRIMARY_NEEDS_SHIM` (work order 16 part F-3: only a shim could make the destination's executables win; the identifier the gate's `PRIMARY_NEEDS_SHIM` refusal stands for. The gate's report still exits 4 for every refusal; the identifier is reserved for the part that offers a consented shim), `SHIM_NAME_NOT_ADMITTED` (work order 16 part I-2: a shim name outside the admitted class; defined, and raised when a later slice plans a shim) |
| 5 | provider unavailable or unhealthy | `PROVIDER_NOT_FOUND`, `PROVIDER_UNHEALTHY`, `PROVIDER_OUTPUT_CHANGED`, `PROVIDER_TIMEOUT`, `CAPABILITY_MISSING` |
| 6 | user aborted | `USER_ABORTED` (a declined plan question, or a declined elevation question, which part E-3 wired and part J makes reachable; interactive only, not reachable in this build) |
| 7 | lock held by another instance, or by a provider | `RUN_LOCK_HELD`, `PROVIDER_LOCK_HELD` (a provider's own lock was held under the run lock; DP-030 (b)) (execution only; neither reachable in this build) |
| 8 | stale or unusable input | `SNAPSHOT_UNUSABLE`, `RECORDING_UNUSABLE`, `INPUT_UNUSABLE`, `POLICY_DATA_INVALID`, `HISTORY_UNUSABLE`, `RUN_NOT_FOUND` (a valid run id with no record, `history show`; pass 08 slice 5) |

`plan` exits **4** when the plan it produced contains a `MANUAL_REVIEW` step,
and prints the plan anyway. That is the normal outcome for anything the policy
engine will not act on unattended, not an error in the tool.

`migrate` exits as `plan` does when it only shows the plan. With `--yes` (and
without `--dry-run`) it exits with the run's outcome — **4** when the execution
gate refuses, which in this build it does for every plan — and prints the
document either way. Whenever a plan was built, stdout carries it, so an exit 4
with a document is a refusal or a manual review, and an exit 4 with empty stdout
is the planner's own refusal (`SAFETY_BLOCKED` or `SAFETY_UNVERIFIABLE`, on
stderr) or, under `--yes --plan-digest`, a digest that is not the plan's
(`PLAN_NOT_SHOWN`), in every build. Under a mutation allowance, a refusal about the plan's confirmation
also leaves stdout empty, and its identifier tells it apart: `USER_ABORTED`
(6), `USAGE` (2, no terminal) or `PLAN_NOT_SHOWN` (4). So does a stop at the
elevation question (E-3): `USER_ABORTED` (6) for a person's refusal,
`INTERNAL` (1) for an answer the prompt never gives, and `SAFETY_BLOCKED` (4)
when nobody could see the question, no code could be drawn, or the plan's
command is not the table's — the one case whose identifier is the planner's
own, told apart only by its message on stderr. A missing code at the plan
question is the same (`SAFETY_BLOCKED`). `migrate --yes --from-snapshot` exits **2** before any output. *Nothing
to move* exits **0** (INV-16).
