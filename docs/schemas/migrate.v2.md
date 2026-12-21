# `migrate` schema, version 2

**Superseded on 2026-12-19 by [`migrate.v3.md`](migrate.v3.md)** (work order 16 part I-2). Kept as written for a document an earlier development build printed; no build writes this version any more, and nothing was released under it.

**What changed from version 1 (2026-11-04, work order 16 part H-1).** A new outcome, `COMPLETED_WITH_UNCHECKED`; `unchecked` on `PARTIAL_SUCCESS`; the dispositions `VERIFIED_WITH_UNCHECKED` and `SOURCE_KEPT_UNCHECKED`; the halt `DESTINATION_CHECK_FAILED`. `RunOutcome` has no `UNKNOWN`, so these are not additive. The `plan` it carries is `plan.v2`. Part H-2 adds `checkBases`.

Emitted by `macportsbrew migrate <package> --to <provider> [--remove-source]
[--yes] [--dry-run] --json` (`--retain-source` is accepted and ignored; SE-114). Built in `crates/cli/src/app/migrate.rs`; the run's
types are in `crates/application/src/executor.rs` and
`crates/cli/src/executor/mod.rs`. The compatibility rule is in
[`README.md`](README.md).

**In this build nothing executes a plan.** `migrate --yes` reaches a refusal
gate (`crates/application/src/execution_gate.rs`) that refuses every plan this
build produces, before any read site is built; the read steps behind it exist,
are tested against recordings, and are unreachable from the binary. So every
`execution` this build writes is `REFUSED` with `steps` absent, and exits 4. The fields below that
only a run past the gate fills — `steps`, `siteRefusal`, the other outcomes —
are documented because the type writes them, not because this build reaches
them.

## Modes

| Flags | `mode` | What happens |
|---|---|---|
| none, or `--dry-run`, or `--yes --dry-run` | `RENDER` | The plan is shown; nothing is run. `--dry-run` wins over `--yes` |
| `--yes` without `--dry-run` | `EXECUTE` | The plan is put to the execution gate — only a plan the gate passes would reach the read-step loop — and then shown with the outcome; everything is decided before anything is written |
| `--yes --plan-digest <d>` without `--dry-run` | `EXECUTE` | As `--yes`, after checking that `<d>` is the digest of the plan about to be put to the gate (work order 16 part E-4, DP-049 (a)): any other digest stops with `PLAN_NOT_SHOWN` (exit 4) and stdout empty, in every build. `<d>` is written as `planDigest` is; anything else is `USAGE` (exit 2) before any output, and so is `--plan-digest` without `--yes`. With `--yes --dry-run` it is checked for form and otherwise unused — whether it still matches is not reported. With nothing to run (*nothing to move*, or a retained run already done) it is not consulted: nothing runs either way, and the answer is that exit 0 (INV-16). The digest certifies that this exact plan was printed, not that a person read it |
| `--yes --plan-digest <d> --removal-digest <r>` without `--dry-run` | `EXECUTE` | As `--yes --plan-digest`, for a plan that removes the source (work order 16 part K, D5; SE-114). A plan at the `REMOVAL` level needs `<r>`, its own `removalDigest`: missing, or any other value (the plan digest included), it stops with `PLAN_NOT_SHOWN` (exit 4) and stdout empty, in every build, so a script that echoes `planDigest` alone can never remove anything. A plan at the `ADVANCED_REMOVAL` level has no script route: `--plan-digest` for one is `NO_SCRIPT_ROUTE` (exit 2) with stdout empty, asked before any digest is compared, so the answer is the same with its own digests, a stale one, or with or without `<r>`. `--removal-digest` needs `--yes`, `--plan-digest` and `--remove-source`; without them, or malformed, it is `USAGE` (exit 2) before any output. Like the plan digest it certifies printing, not reading |

`--yes` with `--from-snapshot` exits **2** (`USAGE`) before any output: a
snapshot file has no runner and records no provenance an execution could
check. Rendering from a snapshot file is allowed, and every answer it gives —
*nothing to move* included — is about the input, not the machine.

## Root

| Field | Type | Notes |
|---|---|---|
| `schemaVersion` | integer | `2` |
| `mode` | string | `RENDER` or `EXECUTE` |
| `nothingToMove` | object, optional | `{ "package": string, "provider": string, "notDetected": [string] }`. Present exactly when there is nothing to move, and then `plan` and `execution` are absent. Exit 0 (INV-16). `notDetected` is always written: the other providers that were not detected, in identifier order; empty when every other provider was detected and read (DP-026) |
| `retainedRunDone` | object, optional | `{ "package": string, "provider": string, "runId": string }`. Present exactly when a live re-run that keeps the source is one this machine's history and a fresh capture both show done; then `plan` and `execution` are absent and nothing is written. Exit 0 (INV-16). Additive (pass 08). **Not reachable in this build**: nothing writes a record (the switch is off). Since work order 16 part F-3 a record is recognised only when every one of its `primaryExecutables` resolves, authoritatively, to the destination package ([`history.v4.md`](history.v4.md), Recognition) |
| `retainedRunNotRecognised` | object, optional | `{ "reason": string, "runId"?: string }` beside a `plan`, when a live re-run that keeps the source consulted history and history had something to say: a record for the migration that was not enough to call it done, or any record stamped after this run (`RECORD_FROM_THE_FUTURE`, which carries no `runId`). `reason` is one of `RECORD_NOT_CONFIRMED` (pass 08 slice 5, additive: the interrupted-run marker names the record, or could not be read), `LATEST_RUN_NOT_SUCCESS`, `LATEST_RUN_REMOVED_SOURCE`, `TIE`, `RECORD_FROM_THE_FUTURE`, `DESTINATION_NOT_ACTIVE`, `PRIMARY_IS_SHIM`, `PRIMARY_NOT_CONFIRMED`, and `EXECUTABLES_UNKNOWN` (work order 16 part F-3, additive: the fresh capture does not know the source package's executable list). Additive (pass 08) |
| `plan` | `MigrationPlan`, optional | The plan, exactly as [`plan.v2.md`](plan.v2.md) documents it, less the `plan` command's root `concurrentProviderActivity`: the flag is written once, at this document's root. Present whenever a plan was built |
| `planDigest` | string, optional | Present whenever `plan` is: `sha256:` and 64 lowercase hexadecimal digits, the digest `--yes --plan-digest` takes back to run exactly this plan (for an `ADVANCED_REMOVAL` plan it is written, but no script route accepts it, and the human rendering prints no hint to pass it back). Taken over the same plan this document carries (home redaction happens at capture, not here), with a domain-separated prefix that carries the build's version: a digest is valid only for builds with the same version string and plan serialisation. **A fingerprint**: someone holding it can test a guess at the plan's content, so remove it before publishing a document, and remove it with any hand edit to `plan`; `doctor --report` never contains it. Additive (work order 16 part E-4) |
| `removalDigest` | string, optional | Present only when `plan` is and its `confirmation` is `REMOVAL`: the digest `--removal-digest` takes back, written as `planDigest` is, over the same plan bytes with a second domain-separated prefix, so it never equals `planDigest`. Absent for a plan that keeps the source and for an `ADVANCED_REMOVAL` plan, which has no script route. A fingerprint, as `planDigest` is. Since 2026-11-20, additive (work order 16 part K, D5) |
| `warnings` | array, optional | As in [`plan.v2.md`](plan.v2.md): `["advanced.warning"]` when the plan's `enteredBy` is `ADVANCED` or `NAMED`, at this document's root, derived and never stored on the plan. Since 2026-10-27, additive (DP-037) |
| `confirmation` | `"PLAN"` \| `"REMOVAL"` \| `"ADVANCED_REMOVAL"`, optional | As in [`plan.v2.md`](plan.v2.md): present whenever `plan` is, derived from it when the document is written and never stored on it; absent with *nothing to move* and a retained run already done, and in every document from before the field. Since 2026-11-20, additive (work order 16 part K, D5) |
| `execution` | `Execution`, optional | Present in `EXECUTE` mode when a plan was built |
| `concurrentProviderActivity` | `ConcurrentProviderActivity` | Whether a provider's own lock was held right after the input was read. Always written by this build, in every shape above, *nothing to move* included. It describes the first capture only: the samples a mutating run takes later are not this field. |

## `ConcurrentProviderActivity`

`04-migration-and-safety.md` lets read-only analysis proceed while a provider
runs, *flagged as possibly inconsistent*; this is that flag (`plan.v2.md`,
obligation 5). Its rule is that it never claims a check that was not made.
The same object, written by the same type (the domain's `ConcurrencyFlag`), is
the root `concurrentProviderActivity` of [`plan.v2.md`](plan.v2.md) and of
[`analysis.v1.md`](analysis.v1.md) — so of `status --json` and `list --json`
as well — and those documents point here for its definition. There it was
added after those schemas were first documented, without a `schemaVersion`
bump, which the compatibility rule allows for an additive field; every
document this build writes carries it, and a consumer reads its absence — a
document from an earlier development build — as *possibly inconsistent*,
never as a check that saw nothing.

| Field | Type | Notes |
|---|---|---|
| `activity` | string | The tag, below |
| `providers` | array of string, only with `OBSERVED` | The providers whose lock was held, sorted |
| `undetermined` | object, provider id to cause, with `NOT_DETERMINED` and on `OBSERVED` when not empty | Who could not be answered for, and why, sorted. Causes are a closed set: `UNRESOLVED`, `UNEXPECTED_SHAPE`, `OVER_BOUND`, `UNREADABLE`, `CHANGED`, `PROVIDER_BROKEN`. Never a path |
| `possiblyInconsistent` | boolean | `false` only for `NONE_OBSERVED`; an unchecked answer is never a "no". `false` means this one sample gave no evidence of inconsistency, not that the read was consistent (false negatives: [`04-migration-and-safety.md`](../spec/04-migration-and-safety.md), "Concurrency and locking") |

| `activity` | Meaning | Written by this build |
|---|---|---|
| `NOT_CHECKED` | Nobody looked | Never by a command of this build; a consumer can meet it in an older document |
| `UNKNOWABLE` | Nothing could have looked | `--replay` and `--from-snapshot`: a recording or a snapshot file carries no provider locks, and a replay must not sample this host's (INV-15) |
| `NONE_OBSERVED` | A check ran and no held provider lock was observed at that instant. Never "idle" or "safe": a provider can work without one of these locks (R-17) | A live run |
| `OBSERVED` | A check ran and a lock on `providers`' lock files was held at that instant | A live run |
| `NOT_DETERMINED` | A check ran and could not answer for the providers in `undetermined` | A live run |

An external consumer treats an `activity` it does not recognise as possibly
inconsistent; this project's own type has no catch-all, and nothing in this build
reads the flag back.
Part G added `NOT_DETERMINED`, narrowed two meanings, and changed what a live document
says, all without a version bump, which deviates from the
[compatibility rule](README.md) on purpose: `possiblyInconsistent` flips to `false`
for a live `NONE_OBSERVED`, where earlier it was always `true`. No earlier build wrote
`NONE_OBSERVED` or `OBSERVED`: before part G, `migrate.v1.md` and `analysis.v1.md`
listed both as "Never", and `possiblyInconsistent` is carried beside the tag (SE-015).

A mutating run samples again around each capture and before each command. Those
answers are not in this flag. A sample that halts a command shows as the
`PRECONDITION_FAILED` reason, `PROVIDER_LOCK_HELD` or
`PROVIDER_LOCKS_NOT_DETERMINED`, and `execution.providerLocksAtHalt` says what it
answered, in this same shape.

**What *nothing to move* establishes, and what it does not.** It is answered
when the destination is the package's only holder in the input; every other
provider this build knows was either **detected** and its inventory read, or
**not detected** and named in `notDetected`; and no
package another provider holds has a mapping toward the destination that names
this package as a candidate without selecting it. That is all it claims: no
other provider *in the input* holds the package, nor anything the mappings name
as possibly the same package. A copy under a name no mapping connects is not
seen. With a provider in `notDetected` the answer is only as strong as
detection, which looks where a provider is documented to live; a copy under a
provider installed elsewhere is not seen either, and a script that needs the
stronger claim checks that the array is empty (DP-026, ruled 2026-10-03). A
provider that is broken (`PROVIDER_UNHEALTHY`, exit 5), missing from the input
or unread (`SAFETY_UNVERIFIABLE`, exit 4), and a package that may be this one
under another name (`SAFETY_BLOCKED`, exit 4) are refusals on stderr with empty
stdout — never *nothing to move* (SE-092, S6 addendum).
`PROVIDER_PRESENCE_UNPROVEN` is reserved: no longer raised since DP-026.

## `Execution`

| Field | Type | Notes |
|---|---|---|
| `outcome` | `RunOutcome` | How the run ended. Tagged by `outcome` |
| `steps` | array of `StepRecord`, optional | One per plan step, in plan order, when the gate passed the plan; absent when it refused |
| `gateRefusals` | array of `ExecutionRefusal`, optional | The gate's refusals in its own order (step index, then kind), each tagged by `refusal` with its fields. Every string in them has the home redacted and control and format characters and the line and paragraph separators escaped: a check's fields are plan text. A refusal that could not be serialised — not reachable for the derived types today — is kept as `{ "refusal": "UNSERIALISABLE" }` so the list keeps one entry per refusal |
| `siteRefusal` | object, optional | `{ "step": integer, "refusal": string, "values"?: object }` when a read site refused a command before it ran. `refusal` is one of `NOT_A_PROVIDER_COMMAND`, `UNSAFE_PREFIX`, `PROGRAM_DISAGREES`, `NOT_A_PERMITTED_READ`; `values` holds the quoted values by name, cleaned like `gateRefusals` |
| `historyError` | string, optional | Present only when a run under a mutation allowance could not finish its own history (pass 08 slice 4): `IO` when its record is not known to have been written durably — it may exist, and its marker then stays as possibly the only trace — and `HISTORY_UNUSABLE` when its interrupted-run marker could not be confirmed cleared (after a record was written, or when nothing mutating ran and no record was needed). A run whose outcome would exit 0 exits with this error's code instead. As of pass 08 slice 4 (2026-10-17) no shipped build reaches this: no shipped build dispatches a mutating step |
| `runId` | string, optional | Pass 08 slice 5 (additive). The run's identifier, present when it handed a mutating step over (and so has a record, or a marker standing for one). `macportsbrew history show <id>` is how to look at it |
| `snapshotFile` | string, optional | The **file name** (never a path) of the snapshot the run took first, inside the state directory's `snapshots/`; present when one was taken |
| `recordReadBack` | string, optional | `FAILED` or `DISAGREED`, present when the published record could not be read back or read back as something other than what was written. Beside `historyError: IO`; the marker stays and the exit is non-zero |
| `providerLocksAtHalt` | `ConcurrentProviderActivity`, optional | What the providers' own locks answered at the sample that halted this run: provider ids and cause tokens, never a path |
| `checkBases` | array of string, optional | Work order 16 part H-2. What a check that held rests on, each at most once, in this order: `RECORDED_FILE_LIST` (a list the provider stored at installation, so a missing file can be found), `GENERATED_FILE_LIST` (a list made from the disk when asked, so **a file absent from it is not detected**), `REFERENCES_EXAMINED`, `NO_LOAD_COMMANDS` (nothing loadable to examine, DP-057's declared reading). Absent when neither integrity nor linkage held |
| `markerLeft` | string, optional | Beside `historyError`: the run id whose interrupted-run marker may still be in place — it was kept, or its clear could not be confirmed. The next command that changes packages refuses until it is dealt with ([`run-marker.v2.md`](run-marker.v2.md)) |

### `RunOutcome` (tag `outcome`)

| `outcome` | Fields | Exit |
|---|---|---|
| `COMPLETED` | — | 0 |
| `COMPLETED_WITH_UNCHECKED` | `unchecked`: array of `UncheckedEntry`, never empty; `sourceKept`: boolean, whether a removal was passed over because of it | 3: a kind of partial success, so a script testing for 0 does not read it as plain success. History records it `PARTIAL` when a mutation was dispatched and `NO_CHANGE` otherwise, **never `SUCCESS`** |
| `REFUSED` | `refusals`: integer, the length of `gateRefusals` | 4 |
| `HALTED` | `step`: integer (0 for the run as a whole), `reason`: `HaltReason` | the reason's error code: 4 for a safety or unverifiable stop, 1 for records that do not match the plan, the runner's own for a transport failure |
| `PARTIAL_SUCCESS` | `step`, `reason`, as `HALTED`; `unchecked` when a `VERIFY_DESTINATION` left anything unchecked before the run stopped | 3 (INV-03). **Not a partial migration**: no run of this build dispatches a mutating step |

`UncheckedEntry` is `{ "check": string, "executable"?: string, "cause": string }`. `check` is one of `PROVIDER_INTEGRITY_CHECK`, `EXECUTABLES_OWNED_BY_DESTINATION`, `NO_CROSS_PROVIDER_LINKAGE`, `LIVENESS_PROBE`. (`UNEVALUABLE`'s `check` is a kind, which may also be `LIVENESS_PROBE_SKIPPED`.) `cause` is one of `NOT_OBSERVED` (nothing observed it: a replayed run, a run from a snapshot file, or a build with no observer for the check; this one observes all four since work order 16 part H-5, and the probe's admission answers it too, at its condition 1, for a runner that may not start a probe), `NO_CURATED_PROBE`, `NO_EXECUTABLE_TO_PROBE`, `OWNERSHIP_NOT_TOLD` (the entry's ownership could not be told, so the probe was not run), `MALFORMED_FILE` (a file of the package could not be read as an object: malformed, over a cap, or a Java class, so nothing of it was run), `READ_FAILED` (a provider read failed, timed out, or answered in a shape not recognised), `FILE_LIST_NOT_KNOWN` (no allowed read lists the package's files), `LISTS_OUTSIDE_PREFIX` (a listed path outside the prefix, not tested), `LIST_OVER_CAP`, `STAT_FAILED` (an errno that proves nothing about the file), `DEPENDENCIES_NOT_TOLD`, `ENTRY_LEAVES_OWNER` (the entry is the package's and its final file lies outside the place that package installs into, on either provider), `OWNER_NOT_NAMED` (the provider's owner query answered with no name, which means several things), `HELD_VERSION_NOT_TOLD` (the package was held before the run only as an inactive image, or at no version that can be compared, so no version can be pinned), `UNDER_UNDETECTED_PREFIX` (a reference under a documented prefix where no provider was detected), `RPATH_UNRESOLVED` (an `@rpath` name none of whose candidates, across every rpath the walk saw, is a file a read showed dyld could take, a dylib for this build's architecture on macOS: `man dyld` builds the run path list "from the LC_RPATH load commands in the dependency chain that lead to the current dylib load", the walk holds no load graph, so the union over-approximates, and a name a sibling's rpath finds is not this cause; the cost is that a real load through a chain is not told from one that would have failed, unless one lies under the system's own roots; a path over the system's limit; an `@executable_path` outside an executable, or a relative install name), `INTERPRETER_RESOLVED_AT_RUN_TIME` (on the executable list: an `env` shebang, a relative one, or a word on the line that is no flag and does not start with `/`), `UNREADABLE_FILE`, `DYLD_ENVIRONMENT_NOT_MODELLED` (a file carries `LC_DYLD_ENVIRONMENT`, and the search rules it changes are not modelled), `FILE_NOT_EXAMINED` (something the package lists, loads or searches: a listed or reached file that is not a regular file; a real file at a fallback location that no known prefix holds; a real file or rpath directory in no known prefix and outside the system's own `/usr/lib`, `/System/Library/Frameworks` and `/System/Library/PrivateFrameworks`, by where it really is; or a real interpreter or path in a `#!` line in no known prefix and outside those and the system `PATH`), `FALLBACK_UNDER_OTHER_PREFIX` (a name resolved to nothing dyld could take, or some file's own rpaths do not find such a file whatever a sibling's found, and a file of that name lies under another prefix where dyld's default fallback looks: which loads cannot be told. The second half over-approximates, since a name found through a real ancestor's rpath also looks there; the cost is an `UNCHECKED` that a load graph would have spared), `SPELLINGS_DISAGREE` (a path with `..` that resolves differently from its collapsed text), `WALK_OVER_BOUND` (over 4096 files, 256 MiB or a work count of 65536 in one check, each reference and each ancestor looked at counting one, or a load command reaching a destination file not examined), `PROBE_VERSION_NOT_QUALIFIED` (the package is not at the version the probe's row was observed at; the admission's condition 6), and, answered by the probe's admission and run (built in part H-3, observed since H-5, and reached only from the mutating loop, so **no run of this build produces them**), `PROBE_AS_ROOT`, `PROBE_LEAF_REFUSED`, `PROBE_ARGV_NOT_THE_ROWS`, `PROBE_ARGV_NOT_PERMITTED`, `PROBE_ENTRY_NOT_THE_PACKAGES`, `PROBE_TARGET_NOT_THE_PACKAGES`, `PROBE_TARGET_MODE_REFUSED`, `PROBE_PROGRAM_EXCLUDED`, `PROBE_TARGET_IS_ENV_SCRIPT`, `PROBE_TARGET_CHANGED`, `PROBE_NOT_STARTED`, `PROBE_TIMED_OUT`, `PROBE_LEFT_A_PROCESS`, `PROBE_OUTPUT_OVER_CAP`, `PROBE_END_NOT_READ` ([`16-liveness-design.md`](../passes/16-liveness-design.md) maps them to its conditions). Identifiers only, and "could not tell" is never a failure and never a pass. Nothing has been released under this version (2026-11-05); part H-2's causes are the additions above. After a release, a new cause is a new version of this document.

`gateRefusals` may name `DESTINATION_CONTRACT_INCOMPLETE` (`step`) and `PROBE_IS_NOT_THE_TABLES` (`step`), [`plan.v2.md`](plan.v2.md) obligation 6.

Since work order 16 part K-4 (2026-11-20, SE-114), `gateRefusals` may also name two refusals about the plan as a whole, raised only whenever mutations would be dispatched and never for a plan carrying `MANUAL_REVIEW`, which acts on nothing and is refused anyway. Neither is reachable from a plan this planner builds; both are defence in depth. `RETENTION_DISAGREES_WITH_STEPS`: `retainSource` is `false` with no `REMOVE_SOURCE` step, or `true` with a `REMOVE_SOURCE`, `VERIFY_REMOVAL` or `CLEANUP_REVIEW` step, so the run's history could not say what it did. `ENTRY_DISAGREES_WITH_OWNERSHIP`: `enteredBy` is `DEFAULT_VIEW` and `sourceOwnership` is `DEPENDENCY` or `ORPHAN`, which the default view does not show. Neither carries a field. Additive under this version: nothing has been released under it.

### `StepRecord`

| Field | Type | Notes |
|---|---|---|
| `index` | integer | The plan step's `index` |
| `kind` | string | The plan step's `kind` |
| `disposition` | string | The tag of the step's disposition, with its fields beside it: `VERIFIED` (`evidence`; on `VERIFY_DESTINATION`, only when all four checks of DP-051 answered `HOLDS`), `VERIFIED_WITH_UNCHECKED` (`evidence`, `unchecked`: the reads passed, no check failed, and some could not be told), `SOURCE_KEPT_UNCHECKED` (on `REMOVE_SOURCE`, its `VERIFY_REMOVAL` and `CLEANUP_REVIEW` after one: passed over, the source was kept), `NOT_PERFORMED_IN_THIS_BUILD`, `SNAPSHOT_TAKEN` and `RECORD_PENDING_READ_BACK` (pass 08 slice 5, additive: `SNAPSHOT_BEFORE` and `RECORD_HISTORY` performed — the latter pending until the published record reads back), `NOT_DISPATCHED_MUTATING`, `PERFORMED` (`ends`), `HALTED` (`reason`, `evidence`, and `ends` when any mutating command ran), `NOT_REACHED`, and since work order 16 part F-3 `NOTHING_TO_CHANGE` and `RESOLVED` (`executables`, `pathDiffers`; below). `PERFORMED` and `ends` are reached only under a mutation allowance, which no shipped build has; `ends` are as in [`history.v4.md`](history.v4.md) |

`evidence` is an array of `ReadEvidence`, one per command that ran:
`{ "passed": boolean, "lineCount": integer, "truncated": boolean, "cause"?:
string }`. **There is no field for a read's output**, by construction: a removal
check's output is the machine's whole inventory (`plan.v2.md`, obligation 3).

`HaltReason` is tagged by `halt`: `MANUAL_REVIEW` (`step`),
`UNEXECUTED_MUTATION`, `NOT_PERFORMED_IN_THIS_BUILD`, `SITE_UNAVAILABLE`
(`command`), `SITE_REFUSED` (`command`), `TRANSPORT_FAILED` (`command`, `error`),
`EXPECTATION` (`command`, `error`), `VERIFICATION_FAILED` (`command`, `cause`),
`DESTINATION_CHECK_FAILED` (`check`, `executable` when it was about one, `cause`, one
of `PATH_MISSING`, `PATH_DANGLING`, `DEPENDENCY_MISSING`, `NO_INSTALLATION_RECORD`,
`NO_PLACED_ENTRY`, `ANOTHER_PACKAGES_ENTRY`, `ENTRY_OF_NO_PACKAGE` (what is placed under the name belongs to no package this provider's rule can name: a stray file, or a link it does not cover: `gcloud`, a cask's, is one here, observed 2026-11-04 on one machine, macOS 26.7.2 on x86_64, as `/usr/local/bin/gcloud -> /usr/local/Caskroom/gcloud-cli/581.0.0/google-cloud-sdk/bin/gcloud`), `MORE_THAN_ONE_VERSION`,
`ACTIVE_RECORD_DIFFERS`, `OWNER_VERSION_DIFFERS`, `LINKS_ANOTHER_PROVIDER`,
`LINK_PRESENT_BEFORE_THE_RUN`, `PROBE_FAILED`),
`ELEVATION_NOT_NONE` (`command`), `UNEVALUABLE` (`check`?, `why`),
`RECORDS_DO_NOT_MATCH_PLAN`, and — reached only under a mutation allowance —
`SNAPSHOT_NOT_TAKEN` (pass 08 slice 5: the snapshot taken first could not be
written durably and read back; nothing was changed), `MUTATION_FAILED` (`command`), `MUTATION_REFUSED` (`command`),
`MUTATING_STEP_CARRIES_VERIFICATION`, `PRECONDITION_FAILED` (`command`, `why`:
`NO_PROVIDER`, `LOCK_LOST`, `CONFIGURATION_UNREADABLE`, `CONFIGURATION_DRIFT`,
`WRONG_PROVIDER_TOKEN`, `DESTINATION_NOT_REVERIFIED`, `WRONG_PROGRAM_TOKEN`, `WRONG_CONSENT_TOKEN`, `PROVIDER_LOCK_HELD`, `PROVIDER_LOCKS_NOT_DETERMINED`, and since work order 16 part K-6 `DEPENDENTS_APPEARED`, `DEPENDENTS_UNREADABLE` and `REMOVAL_NOT_CLEARED` — an open set) and `STATE_CHANGED` (`fact`, on `HALTED` with step 0:
`PROVIDER_STATE`, `PROVIDER_LOCATION`, `PROVIDER_CAPABILITY`, `SOURCE_PACKAGE`,
`DESTINATION_PACKAGE`, `REVERSE_DEPENDENCY`, `CLASSIFICATION`, `PLAN_DIFFERS`).
`command` counts from 0 within the step. A `check` here is the check's kind
only, never its fields.

Work order 16 part S adds, each to an open set: the halt causes
`ACTIVE_NOT_REPORTED` (`VERIFICATION_FAILED`: the read does not show exactly one
installation of the package as the active one, none or two) and
`OUTPUT_SHAPE_UNKNOWN` (the provider's answer is not in the shape this build
knows: an unreadable JSON document, or a row of the package in an unknown
shape); the `UNEVALUABLE` reason
`CONTRACT_INCOMPLETE` (a `VERIFY_DESTINATION` missing part of 04's contract), `ANSWERS_DO_NOT_MATCH_QUESTIONS`, `NOT_CERTIFIED_HERE` (a `VERIFY_DESTINATION` is certified only after its
provider's configuration was re-checked) and `ACTIVE_ALONE_AFTER_AN_INSTALL`
(`check`: `PROVIDER_REPORTS_ACTIVE`, on a step without `PACKAGE_NEWLY_PRESENT`
whose destination did not already hold the package before the run; 04, check
1; when the snapshot cannot say, the step halts with the existing
`PRESENCE_BEFORE_UNKNOWN`); the `PRECONDITION_FAILED` reason
`DESTINATION_NOT_REVERIFIED` (the destination, read again with its
`VERIFY_DESTINATION`'s own commands immediately before a removal command, did
not certify, so the source was not removed and the run ends `PARTIAL_SUCCESS`,
exit 3, after the destination was added); and the gate refusal
`CHECK_HAS_NO_ANSWERING_READ` (`step`, `check`). A `VERIFY_DESTINATION` whose
provider's configuration could not be re-read or has drifted halts
`PRECONDITION_FAILED` with `CONFIGURATION_UNREADABLE` or `CONFIGURATION_DRIFT`
and command 0 before any read; under `--replay` it always does.

**Added by work order 16 part F-3 (the primary decision).** Gate refusals:
`PRIMARY_NEEDS_SHIM` (`step`, `executables`: only a shim, which this release
does not offer, could make the destination's copy win; reported in
`gateRefusals` and exiting 4 like every gate refusal — the `ErrorId`
`PRIMARY_NEEDS_SHIM`, exit 4, is defined but not raised by this build, reserved
for the part that offers a consented shim, as `docs/schemas/README.md` says),
`PRIMARY_REFUSED` (`step`, `reasons` by
executable, `package`), `PRIMARY_DECISION_MISSING` (no field: it is about the
plan as a whole) and `EXECUTABLE_LISTS_DISAGREE` (`step`); each names executables through the same
escaping as every echoed string. Dispositions: `NOTHING_TO_CHANGE` (a
command-less `SET_PRIMARY` whose decision left nothing to set) and `RESOLVED`
(`executables`, `pathDiffers`). Halt reason `RESOLUTION_MISMATCH`
(`executable`, `observed`: `NOT_ON_PATH`, `ANOTHER_PROVIDER`,
`ANOTHER_PACKAGE`, `NOT_AUTHORITATIVE`, `NOT_A_PROVIDER_FILE`; `pathDiffers`).
`UNEVALUABLE` reasons `RESOLUTION_NOT_OBSERVED` (a replayed run or a snapshot
file: never a pass, INV-15) and `WINNER_INDEX_UNKNOWN`. `pathDiffers` says the
run-time `PATH`, home-redacted the same way, is not the one the plan's decision
used. In this build the gate still refuses every planner-built plan before step
1, so no real plan reaches `SET_PRIMARY`.

**When history is consulted.** Only by a live `migrate` that keeps the source
(every one without `--remove-source`, since SE-114) whose
planner built a plan with no `MANUAL_REVIEW` step — in either mode, so a dry run
shows what `--yes` would do. `--replay` and `--from-snapshot` never read
history (INV-15), a run with `--remove-source` never does, and every
refusal, every manual review and *nothing to move* keeps its precedence. A
history the store cannot trust is `HISTORY_UNUSABLE` (exit 8) with empty
stdout, never read as "no record" ([`history.v4.md`](history.v4.md)); a run as
root is refused as `SAFETY_BLOCKED` (exit 4) before history is read. **In a shipped
build nothing writes a record** (the switch is off), so a re-run is recognised
only from records a later build writes — and only from a **confirmed** one: a
record the interrupted-run marker still names, or whose marker cannot be read,
recognises nothing (`retainedRunNotRecognised.reason` is `RECORD_NOT_CONFIRMED`,
pass 08 slice 5). Since work order 16 part F-3 no plan sets its primary through
a shim: a record is recognised only when the fresh source list equals its
`primaryExecutables` and each resolves, by the provider's own records, to the
destination package; a winner that is MacPortsBrew's shim answers
`PRIMARY_IS_SHIM` ([`history.v4.md`](history.v4.md), Recognition).

## Exit codes

As `plan` in `RENDER` mode: 0, or **4** when the plan stops at
`MANUAL_REVIEW`. In `EXECUTE` mode, the outcome's code above. A planner refusal
(no plan built) exits with its own code and writes nothing to stdout, so an exit
4 with a document is distinguishable from one without. `--plan-digest` with a
digest that is not the plan's stops before the gate in every build with
`PLAN_NOT_SHOWN` (4) and nothing on stdout; a matching one goes on to the gate,
which in this build refuses with the document on stdout. Under a mutation
allowance and without `--plan-digest`, the plan's confirmation is asked before
anything runs, and a refusal there writes nothing to stdout either: `USER_ABORTED` (6, declined), `USAGE`
(2, no terminal to confirm at), `PLAN_NOT_SHOWN` (4, the plan to run is not the
one confirmed, or, since work order 16 part K-4, it was confirmed below the
level it needs: a removal confirmed only as an install would be); the error's identifier, on stderr, tells them apart. The
elevation question (wired in part E-3, reachable after part J) is asked under
the lock before anything is written, and a stop there writes nothing to stdout
either: `USER_ABORTED` (6, declined), `INTERNAL` (1, an answer the prompt never
gives), or `SAFETY_BLOCKED` (4: no terminal, no code, or a command that is not
the table's), which shares its identifier with the planner's own refusal and is
told apart by its message.

## Samples

Nothing to move, under `--yes`:

<!-- superseded sample: --replay fixtures/recordings/both-providers-arm64-macos15.json --json migrate nginx --to macports --yes --today 2026-09-02 -->
```json
{
  "schemaVersion": 2,
  "mode": "EXECUTE",
  "nothingToMove": {
    "package": "nginx",
    "provider": "macports",
    "notDetected": []
  },
  "concurrentProviderActivity": {
    "activity": "UNKNOWABLE",
    "possiblyInconsistent": true
  }
}
```

`--dry-run` wins over `--yes` (rendered from the committed live capture, the
input a plan with commands comes from; see below):

<!-- superseded sample: --from-snapshot fixtures/snapshots/both-providers-intel-macos26-live.json --json migrate htop --to macports --yes --dry-run --today 2026-09-02 at=/mode -->
```json
"RENDER"
```

Executed: `EXECUTE` mode needs a runner, so it is shown over a recording, and
since work order 16 part D a recording can plan only a source row that
**declares** a background service: a keg or a registry Portfile cannot be read
under `--replay`, so any other row answers the service question `UNKNOWN` and
its plan is refused before the gate (`snapshot.v1.md`, `ServiceDefinition`).
`jupyterlab` declares one, so its plan stops at `MANUAL_REVIEW`, and the gate
refuses each such step by name; nothing runs and there are no step records. The
refusals a plan with commands draws — `MUTATION_NOT_IN_THIS_BUILD`, and `PROVIDER_CONFIGURATION` wherever a
provider's own configuration is unknown — are listed above.

<!-- superseded sample: --replay fixtures/recordings/both-providers-arm64-macos15.json --json migrate jupyterlab --to macports --yes --today 2026-09-02 at=/execution exit=4 -->
```json
{
  "outcome": {
    "outcome": "REFUSED",
    "refusals": 2
  },
  "gateRefusals": [
    {
      "refusal": "MANUAL_REVIEW",
      "step": 1
    },
    {
      "refusal": "MANUAL_REVIEW",
      "step": 2
    }
  ]
}
```

## Not in this version

- **The single-instance lock, and the refusal on a provider's lock** (`plan.v2.md`,
  obligation 5): whether another MacPortsBrew instance is running is not reported
  at all. The single-instance lock exists (`RUN_LOCK_HELD`, exit 7;
  `docs/spec/04-migration-and-safety.md`, Concurrency and locking) and nothing in
  this build takes it, because nothing dispatches a mutation. The refusal on a
  provider's own lock (`PROVIDER_LOCK_HELD`, exit 7; `PROVIDER_LOCKS_NOT_DETERMINED`,
  exit 4) is behind the same switch; the sample that
  `concurrentProviderActivity` reports is not.
- **Writing history** (obligation 12): no run of this build is a mutating run,
  so no record is written. The store and its read-back exist
  ([`history.v4.md`](history.v4.md)); reading serves the recognition above.
