// SPDX-License-Identifier: Apache-2.0

//! Migration plans as data (`04-migration-and-safety.md`, "The plan is the
//! contract"). A plan is serialisable, diffable and reviewable. Nothing in
//! this crate can execute one, and nothing in this build executes a provider
//! command from one: `migrate --yes` reaches a refusal gate
//! (`macportsbrew_application::execution_gate`) that refuses every plan this
//! build produces; the read-step loop behind it exists, is tested against
//! recordings, and reads nothing, because the gate refuses first; and
//! [`THIS_BUILD_DISPATCHES_MUTATIONS`] is `false` (SE-020).
//!
//! Step kinds follow the state machine in that chapter. The verbs a step
//! would run come from provider data files, never from code, so that the
//! no-mutation grep over `src/` stays meaningful.

use crate::executable::ExecutableName;
use crate::file_write::{FileWrite, PlanPurpose};
use crate::ownership::Ownership;
use crate::package::PackageIdentity;
use crate::primary::PrimaryDecision;
use crate::provider::ProviderId;
use crate::reason::Reason;
use crate::recommendation::Outcome;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The kinds of step, in the order the state machine runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StepKind {
    /// Take the automatic snapshot before the first mutating step.
    SnapshotBefore,
    /// Add the package under the destination provider.
    AddDestination,
    /// Verify the destination per the verification contract.
    VerifyDestination,
    /// Make the destination the primary implementation.
    SetPrimary,
    /// Write one consented shim (layer 4). Mutating; no command.
    WriteShim,
    /// Write the managed `PATH` block (layer 4). Mutating; no command.
    WritePathBlock,
    /// Verify that `PATH` now resolves to the destination.
    VerifyResolution,
    /// Remove the package from the source provider (optional; INV-01).
    RemoveSource,
    /// Verify the removal.
    VerifyRemoval,
    /// Present cleanup candidates for review (never automatic).
    CleanupReview,
    /// Append the run to history.
    RecordHistory,
    /// A human must act; the plan stops here when executed (exit 4).
    ManualReview,
}

impl StepKind {
    /// Whether executing this kind changes the machine.
    ///
    /// Exhaustive, with no wildcard, on purpose: every gate that brackets or
    /// refuses a mutation keys on this, so a kind added to the domain must be
    /// classified here before this compiles rather than defaulting to
    /// non-mutating and slipping past them (fail closed).
    pub fn is_mutating(self) -> bool {
        match self {
            StepKind::AddDestination
            | StepKind::SetPrimary
            | StepKind::WriteShim
            | StepKind::WritePathBlock
            | StepKind::RemoveSource
            | StepKind::CleanupReview => true,
            StepKind::SnapshotBefore
            | StepKind::VerifyDestination
            | StepKind::VerifyResolution
            | StepKind::VerifyRemoval
            | StepKind::RecordHistory
            | StepKind::ManualReview => false,
        }
    }
}

/// Whether a step needs elevation, as the adapter reported it (R-5: per
/// operation and per package, never per provider).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "elevation")]
pub enum Elevation {
    /// Runs as the user.
    None,
    /// Needs administrator rights, for the stated reason.
    Required {
        /// Why (a stable identifier or the provider's own statement).
        reason: String,
    },
    /// The adapter could not say; shown as such, never assumed away.
    Unknown,
}

/// How an executor establishes that a command succeeded.
///
/// Exit status is not the universal answer, and assuming it is fails *open* on
/// one of the two providers this tool exists for. Observed on this machine
/// 2026-09-08 (MacPorts 2.12.6, R-5 E22, F-33): `port -q installed <name>`
/// exits **0** for an installed port, for a real port that is absent, and for a
/// name that is not a port at all — three cases, one exit status. `brew list
/// --versions <name>` exits 1 when the name is absent, so the two providers
/// cannot share one rule.
///
/// This matters because of where it sits. `VERIFY_DESTINATION` is the step
/// INV-01 puts in front of `REMOVE_SOURCE`: an executor that reads "exit 0" as
/// "verified" would pass verification for a package that was never installed
/// and then remove the source. `MigrationPlan::check_ordering` would hold
/// perfectly while the thing it orders proved nothing.
///
/// [`Self::Unknown`] is the value a reader arrives at, never one the data
/// states — see [`PlanCommand::success`].
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "success")]
pub enum SuccessSemantic {
    /// Exit status carries the answer: zero succeeded, nonzero failed.
    ExitStatus,
    /// Exit status carries no information for this command. Success requires
    /// the package's own name in the command's standard output; an empty
    /// stdout is a failure however the process exited.
    ///
    /// **"Names" means a whole field, not a substring**, and the difference is
    /// a data-loss path rather than a nicety. This said only "the package's own
    /// name in the command's standard output" until 2026-09-19. Measured that
    /// day on this machine: of 201 installed formulae, **18 are a substring of
    /// another formula's name** — `gh` inside `ghidra`, `highway` and
    /// `libnghttp2`; `apr` inside `apr-util`; `gd` inside `gdk-pixbuf`. So a
    /// `VERIFY_DESTINATION` for `gh` whose install had failed would find "gh"
    /// in the line for `ghidra` and **pass**, and INV-01 puts precisely that
    /// step in front of `REMOVE_SOURCE` (F-51).
    ///
    /// The rule that closes it, and it is one rule for both providers because
    /// both inventories agree on the shape: **the name must equal the first
    /// whitespace-separated token of some line of stdout.** Observed
    /// 2026-09-19 — `node 26.7.0`, `cryptography 50.0.1 50.0.0` and
    /// `  autoconf @2.73_0 (active)` all carry the name as that token, and
    /// MacPorts' two-space indent is why it is "first token" rather than
    /// "line begins with". A prefix test would not have closed it: `ghidra`
    /// *begins* with `gh`.
    StdoutNamesPackage,
    /// The package's name is **not** the first whitespace-separated token of any
    /// line of a **complete** standard output. How absence is established
    /// (`VERIFY_REMOVAL`, `PACKAGE_ABSENT`).
    ///
    /// **Four conditions, and an executor must check all four before the name
    /// test**, because unlike [`Self::StdoutNamesPackage`] this semantic is
    /// satisfied by *saying nothing*, so every way of saying nothing has to be
    /// excluded first:
    ///
    /// 1. the process exited **0**;
    /// 2. its output was **not truncated**;
    /// 3. stdout is **non-empty**;
    /// 4. only then: the name is not the first token of any line.
    ///
    /// Judged by `verification::evaluate`, which also fails every semantic —
    /// exit status included — on a truncated or unfinished read: a stream cut
    /// mid-line can manufacture a first token. What it judges against is built
    /// only by `verification::expectation_for`, which addresses the step and
    /// the command by position in the plan, and binds the step kind to the
    /// semantic, the provider to the step's side, and the name to the argv and
    /// to `is_safe_provider_name` (SE-089).
    ///
    /// **The first draft of this comment stated only (3) and justified it with
    /// a claim that is false.** It said a provider "crashed, was killed, or
    /// whose output was truncated produces an empty stdout". Truncation does
    /// not: `read_bounded` returns the first `cap` bytes and sets a separate
    /// flag, and a process killed mid-write leaves whatever it had flushed. So
    /// a `brew list --versions` cut off at line 40 of 201 is non-empty, omits
    /// the name, and would have certified a removal it never saw — on the far
    /// side of `REMOVE_SOURCE`, where the package is already gone. An
    /// alphabetical inventory makes a name near the end *more* likely to be in
    /// the lost tail. Found by `security-reviewer`, 2026-09-19.
    ///
    /// Why the single-name form is not available, observed the same day —
    /// MacPorts 2.12.6, Homebrew 6.0.21. Asked about **one** name, each
    /// provider answers three different states identically:
    ///
    /// | | installed | absent | not a package |
    /// |---|---|---|---|
    /// | `port -q installed <n>` | exit 0, names it | exit 0, empty | exit 0, empty |
    /// | `brew list --versions <n>` | exit 0, names it | exit 1, empty | exit 1, empty |
    ///
    /// So "nothing came back" would mean "successfully removed". Asking for the
    /// **whole inventory** instead makes the truthful answer a large positive
    /// output, which is what conditions (1)-(3) can then be demanded of.
    ///
    /// **"Not the first token" is the exact negation of
    /// [`Self::StdoutNamesPackage`]'s rule, and the shared definition is
    /// load-bearing.** It is a **literal token comparison — never a substring,
    /// glob or regular expression.** `is_safe_provider_name` admits `.` and
    /// `+`, and real names use them (`lua@5.4`, `gtk+3`), so a name compiled as
    /// a pattern either fails to compile or matches a different package. Under
    /// a substring rule the 18 measured collisions break the pair in opposite
    /// directions: this one refuses a genuine removal of `gh` while `ghidra`
    /// remains (a false negative, safe), and its mirror falsely certifies a
    /// destination (F-51, not safe).
    ///
    /// **The stdout of such a command is never recorded.** It is the machine's
    /// complete installed inventory — 201 formulae here — which is a strong
    /// fingerprint and routinely names an employer's internal tooling. What may
    /// be written to history, a log or a report is the boolean result, the line
    /// count and the truncation flag.
    ///
    /// The cost, stated rather than discovered: removing the last package a
    /// provider holds leaves an empty inventory, which condition (3) refuses.
    /// That is a false negative — "could not verify", never "verified" — and it
    /// is the direction this project chooses every time. It also needs its own
    /// message, because it is the single-package migration and "could not
    /// verify removal" reads as "the removal failed", whose natural response is
    /// to remove it again.
    StdoutOmitsPackage,
    /// The destination provider's **plain-text inventory** marks exactly one
    /// record of the package as the active one (04, verification check 1;
    /// `PROVIDER_REPORTS_ACTIVE`; R-20 findings 1, 2, 5-7, 19).
    ///
    /// Valid on `VERIFY_DESTINATION` only, and only for a command whose argv
    /// names neither of the plan's packages: like [`Self::StdoutOmitsPackage`]
    /// it reads the whole inventory, so a command asking about one name cannot
    /// carry it. Judged by `verification::evaluate`, with the one rule both
    /// providers share (INV-17): exactly one record of the name, compared
    /// literally and without case folding, is in the provider's marked shape —
    /// three tokens, the second beginning with `@`, the third exactly
    /// `(active)`; a record in the provider's own not-active shape — exactly
    /// two tokens, the second beginning with `@` — is ignored; any other record
    /// of the name, and zero or two marked ones, fail
    /// (`FailureCause::ActiveNotReported`).
    ///
    /// **An older build reads this value as [`Self::Unknown`]**, which every
    /// executor must refuse, so adding it is additive (`plan.v2.md`).
    StdoutMarksPackageActive,
    /// The destination provider's **JSON inventory** records exactly one entry
    /// of the package as linked, to one of that entry's own installed versions
    /// (04, verification check 1; `PROVIDER_REPORTS_ACTIVE`; R-20 findings 8-13,
    /// 20, 21).
    ///
    /// Valid on `VERIFY_DESTINATION` only, for a command naming neither
    /// package. The document is parsed in the application layer — this crate
    /// has no JSON dependency — and handed to
    /// `verification::evaluate_with` as a `LinkedReport`; the parser-less
    /// `verification::evaluate` never passes it. An entry with no linked record
    /// (an unlinked formula, a cask) fails, which is a deliberate fail-closed
    /// choice (SE-107). Read as [`Self::Unknown`] by an older build.
    JsonReportsPackageLinked,
    /// Not stated, or stated in terms this build does not recognise.
    ///
    /// The refusing value, and the default, for the reason
    /// [`PlanCommand::placeholder`] documents as its own weak point: a reader
    /// that meets a document written before this field existed, or one naming a
    /// semantic a newer build added, must not fall back to exit status — that
    /// is the fail-open this type exists to prevent. Here the fallback *is* the
    /// refusing value, which is the trick [`VerificationCheck::Unknown`] uses
    /// and `placeholder` could not.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A command a step would run: argv only, never a shell string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanCommand {
    /// What this command invokes: a provider, or MacPortsBrew itself.
    ///
    /// Modelled rather than inferred from the program string. INV-10's
    /// sanitised environment is a rule about **provider** invocations, and the
    /// one command in a plan that is not one used to be recognised by comparing
    /// `program` to a literal — including inside the test named after the
    /// invariant, which filtered it out and so could not see that it also
    /// carried no environment at all. A distinction the type makes cannot be
    /// filtered away by accident.
    #[serde(default)]
    pub target: CommandTarget,
    /// The program, resolved from the provider prefix at plan time.
    pub program: String,
    /// Arguments, each its own element.
    pub argv: Vec<String>,
    /// The sanitised environment the executor would set (INV-10).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environment: BTreeMap<String, String>,
    /// Elevation this command needs.
    pub elevation: Elevation,
    /// How an executor establishes that this command succeeded.
    ///
    /// Always serialised, and absent on read means [`SuccessSemantic::Unknown`]
    /// rather than exit status, so a document from a build that predates this
    /// field refuses rather than fails open.
    #[serde(default)]
    pub success: SuccessSemantic,
    /// Whether this command is an illustration rather than something an
    /// executor could run.
    ///
    /// A plan is built for a provider that is not installed too — showing what
    /// *would* happen is the point of a planning-only build — and the program
    /// then reads `<macports prefix>/bin/macports`, with the verb as
    /// `<verify>`. Those are placeholders, and until this field existed nothing
    /// distinguished them from a real command: a plan carrying them serialised,
    /// diffed, reviewed and passed `check_ordering`, which never looks at
    /// commands at all (F-20).
    ///
    /// An executor must refuse a plan containing one rather than run the steps
    /// around it, for the same reason an unrecognised verification check cannot
    /// count as satisfied: what it cannot perform is exactly the part that was
    /// unknown when the plan was built.
    ///
    /// **Always written, never skipped, and the default is the unsafe one.**
    /// That is worth stating because it is the weak point of this shape and not
    /// a detail: `false` means runnable, so a reader that ignores the field, or
    /// a document written before it existed, treats an illustration as a real
    /// command. [`VerificationCheck::Unknown`] does not have this problem — an
    /// input a reader cannot parse *becomes* the refusing value. There is no
    /// equivalent trick for a boolean without inverting its sense, which would
    /// make every real command carry a field saying so. So it is always
    /// serialised, so that a reader which looks never finds it missing, and
    /// `plan.v2.md` states the hazard in the same row rather than leaving it to
    /// be discovered.
    #[serde(default)]
    pub placeholder: bool,
}

/// What a [`PlanCommand`] invokes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "target")]
pub enum CommandTarget {
    /// A provider's own executable, resolved from its detected prefix. INV-10
    /// applies: the environment is constructed and never inherited, and the
    /// program is absolute so that correctness does not depend on `PATH`.
    #[default]
    Provider,
}

/// One verification check of the contract in `04-migration-and-safety.md`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "check")]
pub enum VerificationCheck {
    /// The destination provider reports the package installed and active.
    ProviderReportsActive,
    /// What the package records of itself is present on disk. Neither provider
    /// offers a read-only integrity check, so the check is this project's own
    /// (R-25), and it never asserts content integrity or that the package runs.
    ProviderIntegrityCheck,
    /// Expected executables are placed at entries the destination package owns
    /// when read, by the provider's own record or rule (R-26).
    ExecutablesOwnedByDestination {
        /// The executables expected.
        executables: Vec<String>,
    },
    /// The curated probe of this executable exits 0 (R-28). Written only from a
    /// curated row, whose argv this must equal (`plan.v2`).
    LivenessProbe {
        /// Executable.
        executable: String,
        /// The curated argv, not including the program.
        argv: Vec<String>,
    },
    /// No probe exists for `executable`, or `executable` is absent because the
    /// package's list is empty or unknown: a plan shape of its own, so the
    /// compiler sends it through every classification. Answers `Unchecked`,
    /// never `Holds` (DP-051).
    LivenessProbeSkipped {
        /// The executable passed over; absent when there was none to name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executable: Option<String>,
        /// Why.
        cause: crate::destination_check::ProbeSkipCause,
    },
    /// No file of the package refers to another provider's prefix when read
    /// (R-27). Not "no *new* linkage": the snapshot holds no baseline.
    NoCrossProviderLinkage,
    /// The source provider reports the package **no longer** installed.
    ///
    /// `VERIFY_REMOVAL` used to carry `ProviderReportsActive`, which is
    /// documented as "reports the package installed and active" - so as data the
    /// plan said: verify the removal by confirming the package is still there.
    /// Nothing executes yet, so nothing acted on it; an executor would have had
    /// to either silently invert it or find nothing to run (F-06). The plan is
    /// the contract (INV-02), and a contract that says the opposite of what it
    /// means is not one.
    PackageAbsent,
    /// The destination reports the package installed **and did not at plan
    /// time**.
    ///
    /// The distinction is what makes `VERIFY_DESTINATION` a gate rather than a
    /// formality. All five contract checks are satisfied by state that predates
    /// the plan, so for a package already present at the destination a failed or
    /// no-op install still cleared the gate INV-01 depends on. This variant is
    /// emitted only where the destination was absent when the plan was built,
    /// which is exactly when "the provider now reports it" proves the install
    /// happened. Where it was already present, the plan says so instead of
    /// implying a proof it cannot give.
    PackageNewlyPresent,
    /// `executable`, searched on `PATH` at run time, resolves to a file the
    /// named destination `provider` owns as `package`, by its own records
    /// (`authoritative`), and to nothing else (04, check 3's run-time
    /// backstop; F.md Design §4, SR-3). Carried only on `VERIFY_RESOLUTION`,
    /// one per executable of the source package's list.
    ResolvesTo {
        /// The executable.
        executable: ExecutableName,
        /// The destination provider expected to own the winner.
        provider: ProviderId,
        /// The destination package expected to own it.
        package: String,
    },
    /// A check written by a build newer than this one, or a name that did not
    /// survive whatever produced this plan.
    ///
    /// **Tolerated on the way in, never satisfied.** Reading a plan that names
    /// a check this build does not know must not refuse the whole document —
    /// that is what keeps adding a variant additive. But a verification step is
    /// the gate INV-01 rests on, and `.claude/rules/domain.md` states the rule
    /// this variant would otherwise break: *an unknown is never a yes*. An
    /// executor that iterated the checks it recognised, found them satisfied
    /// and cleared the gate would re-open F-06's own defect through the door
    /// opened to make F-06's fix additive — an older build reading a newer
    /// plan, missing `PackageNewlyPresent`, and treating pre-existing state as
    /// proof of an install.
    ///
    /// So [`VerificationCheck::is_satisfiable`] is `false` here, and a step
    /// carrying one cannot pass. The precedent this variant follows is
    /// `PathFindingKind::Unknown`, and the difference matters: that one labels
    /// a `doctor` finding, where the worst case is a mislabelled warning.
    #[serde(other)]
    Unknown,
}

impl VerificationCheck {
    /// Whether this check is one an executor could ever report as passing.
    ///
    /// `false` only for [`VerificationCheck::Unknown`]. A step carrying an
    /// unrecognised check fails closed: see that variant for why a union used
    /// as a safety gate cannot treat "not understood" as "not applicable".
    #[must_use]
    pub fn is_satisfiable(&self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

/// A risk the planner detected, with the reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRisk {
    /// Stable identifier (`reverse_dependencies`, `stateful`, `service`,
    /// `deprecated_destination`, `source_build`).
    pub id: String,
    /// The reason, renderable.
    pub reason: Reason,
    /// Whether this risk blocks execution (a `MANUAL_REVIEW` step) or only
    /// warns.
    pub blocking: bool,
}

/// One step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStep {
    /// Position, from 1.
    pub index: u32,
    /// Kind.
    pub kind: StepKind,
    /// The provider this step talks to, when it talks to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderId>,
    /// Commands the step would run, in order. Empty for verification-only
    /// and manual steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PlanCommand>,
    /// Verification checks the step performs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verification: Vec<VerificationCheck>,
    /// The primary decision, on `SET_PRIMARY` only (F.md Design §4). Additive
    /// in `plan.v2`: absent on any other step, and a `SET_PRIMARY` without one
    /// is refused by the execution gate (`PRIMARY_DECISION_MISSING`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<PrimaryDecision>,
    /// The layer-4 write, on `WRITE_SHIM` or `WRITE_PATH_BLOCK` only
    /// (`plan.v3`). A write has no command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<FileWrite>,
    /// The reason this step exists, renderable.
    pub reason: Reason,
}

/// How the row a plan acts on was entered (DP-037, INV-13).
///
/// Decided by the **source row** the plan would remove, not by whether the
/// unit is visible: a unit can be top-level under one provider and a
/// dependency under the other, and it is the dependency that a removal acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EntryMode {
    /// The row is in the default view.
    DefaultView,
    /// The row is outside the default view, and `--advanced` was given.
    Advanced,
    /// The row is outside the default view, and naming it was the only entry
    /// into advanced mode - for that package only.
    Named,
}

impl EntryMode {
    /// Whether the row is outside the default view, so `advanced.warning`
    /// applies and a destructive step needs the stronger confirmation.
    #[must_use]
    pub fn is_advanced(self) -> bool {
        matches!(self, Self::Advanced | Self::Named)
    }
}

/// How strongly a plan must be confirmed before it runs (work order 16 part
/// K, D5; DP-037, INV-13). Ordered by inclusion: whatever confirms a level
/// confirms every lower one, and nothing that confirms a lower one confirms
/// it.
///
/// Never stored on a plan: always derived from it, by
/// [`MigrationPlan::confirmation_level`], so a document cannot claim a lower
/// level than its own steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConfirmationLevel {
    /// No removal: the level an install gets.
    Plan,
    /// A removal of a source row in the default view that the provider's own
    /// record says the user asked for.
    Removal,
    /// A removal of any other source row, or one whose entry or ownership
    /// the plan does not record.
    AdvancedRemoval,
}

/// The plan for one package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationPlan {
    /// Plan schema version.
    pub schema_version: u32,
    /// The package under the source provider.
    pub package: PackageIdentity,
    /// Source provider.
    pub source: ProviderId,
    /// Destination provider.
    pub destination: ProviderId,
    /// The destination package name, when a mapping was selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_package: Option<String>,
    /// Whether the source package is kept: the default, unless the plan was
    /// asked for with `--remove-source` (since work order 16 part K-3).
    pub retain_source: bool,
    /// How the source row was entered (DP-037). Every plan this build
    /// produces carries `Some`, and `DefaultView` is written out, never
    /// collapsed into absence. `None` exists only so a document from before
    /// the field loads; whatever chooses a confirmation level treats it as
    /// the strictest (work order 16, part C plan §9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entered_by: Option<EntryMode>,
    /// The ownership of the source row, the row a removal would act on
    /// (work order 16 part K, D5). Every plan this build produces carries
    /// `Some`, and `TopLevel` is written out, never collapsed into absence.
    /// `None` exists only so a document from before the field loads; the
    /// confirmation level treats it as the strictest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ownership: Option<Ownership>,
    /// Which provider becomes primary afterwards.
    pub primary_after: ProviderId,
    /// The recommendation this plan follows, and whether the user overrode
    /// a different one.
    pub recommendation: Outcome,
    /// The recommendation the user overrode, when they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrode: Option<Outcome>,
    /// Ordered steps.
    pub steps: Vec<MigrationStep>,
    /// Detected risks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks: Vec<PlanRisk>,
    /// Steps that need elevation, by index, for the summary the user sees.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elevated_steps: Vec<u32>,
    /// The policy version the plan was built under.
    pub policy_version: String,
    /// Which kind of plan this is. Absent reads as [`PlanPurpose::Migrate`].
    /// Rule 6 of [`Self::check_ordering`] applies only to a restore.
    #[serde(default)]
    pub purpose: PlanPurpose,
    /// Whether the build that produced this plan can execute its mutating
    /// steps: the planner writes `!THIS_BUILD_DISPATCHES_MUTATIONS`, so this is
    /// `true` for every plan this build produces and describes a compile-time
    /// property rather than a choice.
    ///
    /// **Not the boundary.** Execution must pass a refusal gate
    /// (`macportsbrew_application::execution_gate`) that refuses every plan
    /// this build produces — this field is one of its refusals
    /// (`PLAN_NOT_DRY_RUN_ONLY`, for a plan claiming otherwise), not the
    /// reason nothing runs: `migrate --yes` reaches a refusal gate that
    /// refuses every plan this build produces, and the read-step loop behind
    /// it reads nothing, because the gate refuses first. The field keeps the document
    /// truthful; the gate, and the absence of any path to a provider's
    /// mutating verbs, keep the machine untouched.
    pub dry_run_only: bool,
}

/// Whether this build dispatches a plan's mutating steps. `false`: nothing
/// executes a provider command that changes the machine (SE-020).
///
/// **Read in exactly two places in product source**, and a textual test in
/// `crates/application/tests/execution_gate.rs` holds it there: the planner,
/// which writes `dry_run_only: !THIS_BUILD_DISPATCHES_MUTATIONS`, and the
/// execution gate, which refuses the first mutating step while this is
/// `false` and a plan whose `dryRunOnly` is not its negation. Flipping it is
/// not how the mutating pass begins — that pass owes the obligations
/// `plan.v2.md` lists first — and no dispatch guard may read it, so that a
/// flipped constant alone cannot reach a provider.
pub const THIS_BUILD_DISPATCHES_MUTATIONS: bool = false;

/// Whether this build observes `LIVENESS_PROBE`: whether the one route to a
/// curated probe may start a program at all (work order 16 part H-4).
///
/// **Read in exactly two places in product source:** the application's
/// `observed_by_this_build`, which the switch's tripwire reads, and the
/// registry's `DestinationSites::liveness_probe`, which answers `NOT_OBSERVED`
/// on it before anything is built. While it was false the observer and the
/// switch were two barriers (H-4). **It is true since H-5**, after L1 (merged
/// as `e41785b`), so the guard opens and [`THIS_BUILD_DISPATCHES_MUTATIONS`] is
/// again the only build-level barrier before a curated program starts: the
/// route's one caller is the machine destination site's probe method, which
/// only the mutating loop reaches with a lock, and nothing enters that loop
/// without a mutation allowance, and this build grants none
/// (`docs/passes/16-plans/H.md`, "As built (H-5)"). Flipping the switch enables
/// probes in the same change, on a plan whose destination already holds the
/// package too, where nothing is dispatched before the probe; **to flip the
/// switch without probes, set this back to false first**, which closes the
/// route again without touching the switch.
pub const THIS_BUILD_OBSERVES_LIVENESS_PROBE: bool = true;

/// The current plan schema version.
pub const PLAN_SCHEMA_VERSION: u32 = 3;

impl MigrationPlan {
    /// True when any step is a manual-review stop.
    pub fn requires_manual_review(&self) -> bool {
        self.steps.iter().any(|s| s.kind == StepKind::ManualReview)
    }

    /// True when any step would change the machine.
    pub fn has_mutating_steps(&self) -> bool {
        self.steps.iter().any(|s| s.kind.is_mutating())
    }

    /// True when any step belongs to a removal: `REMOVE_SOURCE`,
    /// `VERIFY_REMOVAL` or `CLEANUP_REVIEW`.
    #[must_use]
    pub fn has_removal_steps(&self) -> bool {
        self.steps.iter().any(|s| {
            matches!(
                s.kind,
                StepKind::RemoveSource | StepKind::VerifyRemoval | StepKind::CleanupReview
            )
        })
    }

    /// Whether the plan removes the source: `retainSource` is false **or** any
    /// step belongs to a removal. Either signal is enough, so a plan whose two
    /// say different things is treated as removing (D5).
    #[must_use]
    pub fn removes_source(&self) -> bool {
        !self.retain_source || self.has_removal_steps()
    }

    /// How strongly this plan must be confirmed (work order 16 part K, D5).
    ///
    /// A plan that keeps the source is [`ConfirmationLevel::Plan`]. A removal
    /// is [`ConfirmationLevel::Removal`] only for a source row entered from the
    /// default view **and** recorded as the user's own request; every other
    /// pair, absences included, is [`ConfirmationLevel::AdvancedRemoval`].
    /// The match has no wildcard arm, so a new variant of either enum does not
    /// compile until it is placed.
    #[must_use]
    pub fn confirmation_level(&self) -> ConfirmationLevel {
        if !self.removes_source() {
            return ConfirmationLevel::Plan;
        }
        match (self.entered_by, self.source_ownership) {
            (Some(EntryMode::DefaultView), Some(Ownership::TopLevel)) => ConfirmationLevel::Removal,
            (
                Some(EntryMode::DefaultView),
                Some(Ownership::Dependency | Ownership::Orphan | Ownership::Unknown) | None,
            )
            | (
                Some(EntryMode::Advanced | EntryMode::Named) | None,
                Some(
                    Ownership::TopLevel
                    | Ownership::Dependency
                    | Ownership::Orphan
                    | Ownership::Unknown,
                )
                | None,
            ) => ConfirmationLevel::AdvancedRemoval,
        }
    }

    /// Steps that carry a command known to need administrator rights.
    ///
    /// **Not the set to gate consent on.** That is [`Self::elevated_steps`],
    /// which is Required ∪ Unknown: an elevation nobody has established is not
    /// an elevation that will not happen, and the executor must ask before a
    /// step it cannot vouch for. This set exists so that a *report* can say
    /// "these need administrator rights" and be true — the sentence that used
    /// to be said about the conservative set, which is how a plan came to tell
    /// a user that `port -q installed` would ask for a password (F-10).
    #[must_use]
    pub fn steps_requiring_elevation(&self) -> Vec<u32> {
        self.steps
            .iter()
            .filter(|s| {
                s.commands
                    .iter()
                    .any(|c| matches!(c.elevation, Elevation::Required { .. }))
            })
            .map(|s| s.index)
            .collect()
    }

    /// Steps carrying a command whose elevation nobody has established, and no
    /// command that is known to need it.
    ///
    /// Disjoint from [`Self::steps_requiring_elevation`] by construction, and
    /// together with it exactly [`Self::elevated_steps`].
    #[must_use]
    pub fn steps_with_unknown_elevation(&self) -> Vec<u32> {
        let required = self.steps_requiring_elevation();
        self.steps
            .iter()
            .filter(|s| {
                !required.contains(&s.index)
                    && s.commands
                        .iter()
                        .any(|c| matches!(c.elevation, Elevation::Unknown))
            })
            .map(|s| s.index)
            .collect()
    }

    /// Steps carrying a command that is an illustration rather than something
    /// an executor could run.
    ///
    /// Empty for a plan built against providers that were all detected. A plan
    /// with any entry here describes what *would* happen and cannot be
    /// executed; see [`PlanCommand::placeholder`].
    #[must_use]
    pub fn steps_with_placeholders(&self) -> Vec<u32> {
        self.steps
            .iter()
            .filter(|s| s.commands.iter().any(|c| c.placeholder))
            .map(|s| s.index)
            .collect()
    }

    /// Steps carrying a command that does not say how its success is
    /// established.
    ///
    /// Empty for a plan this build produced: the planner reads the semantic
    /// from `provider-commands.toml`, whose loader refuses an entry that omits
    /// one. A non-empty result means the plan was written by another build, or
    /// names a semantic this one does not recognise — and an executor must
    /// refuse it for the same reason it refuses an unrecognised verification
    /// check (`Self::verification_is_performable`): what it cannot read is
    /// exactly the part that decides whether the step passed.
    #[must_use]
    pub fn steps_with_unknown_success(&self) -> Vec<u32> {
        self.steps
            .iter()
            .filter(|s| {
                s.commands
                    .iter()
                    .any(|c| c.success == SuccessSemantic::Unknown)
            })
            .map(|s| s.index)
            .collect()
    }

    /// Whether every step's verification is one this build can perform.
    ///
    /// `false` when any step carries a check this build does not recognise. An
    /// executor must refuse such a plan rather than run the steps it does
    /// understand: the checks it cannot read are exactly the ones a newer build
    /// added because the older set was insufficient (F-06 is the worked
    /// example). Reported separately from [`Self::check_ordering`] because it is
    /// a different failure — the plan is well-formed and this build is too old
    /// for it.
    #[must_use]
    pub fn verification_is_performable(&self) -> bool {
        self.steps
            .iter()
            .all(|s| s.verification.iter().all(VerificationCheck::is_satisfiable))
    }

    /// Checks the ordering invariants a plan must satisfy (INV-01: the
    /// destination is added and verified before the source is removed) and
    /// returns the first violation as text.
    pub fn check_ordering(&self) -> Result<(), String> {
        let pos = |k: StepKind| self.steps.iter().position(|s| s.kind == k);
        let count = |k: StepKind| self.steps.iter().filter(|s| s.kind == k).count();

        // This check compares *positions*, which is only the same thing as
        // "the guard for this removal" while a plan carries one package. A
        // `MigrationPlan` does today - it names a single `package` - and the
        // planner emits one of each mutating step. But `.position()` is the
        // first occurrence, so an interleaved plan like
        // `[Snapshot, Add(A), Verify(A), Remove(A), Remove(B), Add(B), Verify(B)]`
        // would pass this while removing B before B was ever added (F-06).
        //
        // A step does not carry the package it acts on, so the pairwise check
        // that would catch it cannot be written yet. What can be written is the
        // assumption this one silently rests on. A batch plan then fails here,
        // loudly, at INV-01's enforcement point - rather than passing quietly
        // and being discovered by whatever it removes.
        for kind in [
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::VerifyResolution,
            StepKind::RemoveSource,
        ] {
            if count(kind) > 1 {
                // Short on purpose: this reaches a user through
                // `ErrorId::Internal`, outside the i18n catalogue. The reasoning
                // is above, where a maintainer reads it; a person who sees this
                // needs to know it is a defect in the build, which the error
                // identifier's own remediation text already says.
                return Err(format!(
                    "a plan carries {} {kind:?} steps and can only be ordered for one (INV-01)",
                    count(kind)
                ));
            }
        }
        if let Some(remove) = pos(StepKind::RemoveSource) {
            let add = pos(StepKind::AddDestination)
                .ok_or("RemoveSource without AddDestination (INV-01)")?;
            let verify = pos(StepKind::VerifyDestination)
                .ok_or("RemoveSource without VerifyDestination (INV-01)")?;
            if !(add < verify && verify < remove) {
                return Err("RemoveSource precedes destination add/verify (INV-01)".into());
            }
            // The resolution is checked before anything is removed, when the
            // plan checks it at all (F.md Design §4, SG-4): a plan whose
            // destination does not win must stop while the source still
            // answers the user's executables.
            if let Some(resolution) = pos(StepKind::VerifyResolution) {
                if resolution > remove {
                    return Err("RemoveSource precedes VerifyResolution (INV-01)".into());
                }
            }
        }
        // And it observes the state the run produced, never the state before
        // it: after the destination is verified and after `SET_PRIMARY`, when
        // those are present (security review of F-3, M-1).
        if let Some(resolution) = pos(StepKind::VerifyResolution) {
            for before in [StepKind::VerifyDestination, StepKind::SetPrimary] {
                if pos(before).is_some_and(|at| at > resolution) {
                    return Err(format!("VerifyResolution precedes {before:?} (INV-01)"));
                }
            }
        }
        if self.has_mutating_steps() {
            match pos(StepKind::SnapshotBefore) {
                Some(0) => {}
                _ => return Err("a mutating plan must start with SnapshotBefore".into()),
            }
        }
        self.check_write_ordering()?;
        Ok(())
    }

    /// Layer-4 ordering (`docs/passes/16-plans/I.md` D2, A4, A5). Every
    /// occurrence is checked, never the first one alone.
    fn check_write_ordering(&self) -> Result<(), String> {
        let blocks = self
            .steps
            .iter()
            .filter(|s| s.kind == StepKind::WritePathBlock)
            .count();
        if blocks > 1 {
            return Err("a plan carries more than one WRITE_PATH_BLOCK".into());
        }
        for step in &self.steps {
            let is_write = matches!(step.kind, StepKind::WriteShim | StepKind::WritePathBlock);
            match (is_write, &step.write) {
                (true, None) => {
                    return Err(format!("step {} is a write with no FileWrite", step.index));
                }
                (false, Some(_)) => {
                    return Err(format!(
                        "step {} carries a FileWrite and is not a write step",
                        step.index
                    ));
                }
                (true, Some(write)) => {
                    if !step.commands.is_empty() {
                        return Err(format!(
                            "step {} is a write and carries a command",
                            step.index
                        ));
                    }
                    if !write.reverse_matches_operation() {
                        return Err(format!(
                            "step {} is missing the reverse its operation requires",
                            step.index
                        ));
                    }
                    if !write.paths_are_admitted() {
                        return Err(format!(
                            "step {} names a path a write may not use",
                            step.index
                        ));
                    }
                    let kind_matches = matches!(
                        (step.kind, write),
                        (StepKind::WriteShim, FileWrite::Shim(_))
                            | (StepKind::WritePathBlock, FileWrite::PathBlock(_))
                    );
                    if !kind_matches {
                        return Err(format!("step {} write does not match its kind", step.index));
                    }
                }
                (false, None) => {}
            }
        }

        let indices = |kind: StepKind| -> Vec<usize> {
            self.steps
                .iter()
                .enumerate()
                .filter(|(_, s)| s.kind == kind)
                .map(|(i, _)| i)
                .collect()
        };
        let verify_dest = indices(StepKind::VerifyDestination);
        let verify_res = indices(StepKind::VerifyResolution);

        // Rule 1, and rule 6 for a restore.
        for (i, step) in self.steps.iter().enumerate() {
            let Some(write) = step.write.as_ref() else {
                continue;
            };
            if !write.is_create_or_replace() {
                continue;
            }
            let restore_replace = self.purpose == PlanPurpose::Restore
                && matches!(
                    write,
                    FileWrite::Shim(w) if matches!(w.operation, crate::file_write::ShimOperation::Replace { .. })
                );
            if restore_replace {
                if !verify_res.iter().any(|&r| r > i) {
                    return Err(
                        "a restore WRITE_SHIM Replace has no VERIFY_RESOLUTION after it".into(),
                    );
                }
                continue;
            }
            if !verify_dest.iter().any(|&d| d < i) {
                return Err(format!(
                    "step {} Create or Replace has no VERIFY_DESTINATION before it",
                    step.index
                ));
            }
            if !verify_res.iter().any(|&r| r > i) {
                return Err(format!(
                    "step {} Create or Replace has no VERIFY_RESOLUTION after it",
                    step.index
                ));
            }
        }

        // Rule 2: every shim create/replace precedes the block create/replace.
        let shim_forward: Vec<usize> = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.kind == StepKind::WriteShim
                    && s.write
                        .as_ref()
                        .is_some_and(FileWrite::is_create_or_replace)
            })
            .map(|(i, _)| i)
            .collect();
        let block_forward: Vec<usize> = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.kind == StepKind::WritePathBlock
                    && s.write
                        .as_ref()
                        .is_some_and(FileWrite::is_create_or_replace)
            })
            .map(|(i, _)| i)
            .collect();
        for &shim in &shim_forward {
            for &block in &block_forward {
                if shim > block {
                    return Err(
                        "a WRITE_SHIM Create or Replace follows the WRITE_PATH_BLOCK".into(),
                    );
                }
            }
        }

        // Rule 3: a revert removes the block before every shim.
        if self.purpose == PlanPurpose::Revert {
            let block_remove: Vec<usize> = self
                .steps
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.kind == StepKind::WritePathBlock
                        && s.write.as_ref().is_some_and(FileWrite::is_remove)
                })
                .map(|(i, _)| i)
                .collect();
            let shim_remove: Vec<usize> = self
                .steps
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.kind == StepKind::WriteShim
                        && s.write.as_ref().is_some_and(FileWrite::is_remove)
                })
                .map(|(i, _)| i)
                .collect();
            for &block in &block_remove {
                for &shim in &shim_remove {
                    if block > shim {
                        return Err("a WRITE_PATH_BLOCK Remove follows a WRITE_SHIM Remove".into());
                    }
                }
            }
        }

        // Rule 4: one path is never both removed and created or replaced.
        let mut forward_paths = Vec::new();
        let mut remove_paths = Vec::new();
        for step in &self.steps {
            if let Some(write) = &step.write {
                if write.is_remove() {
                    remove_paths.push(write.path().to_string());
                } else {
                    forward_paths.push(write.path().to_string());
                }
            }
        }
        for path in &forward_paths {
            if remove_paths.iter().any(|p| p == path) {
                return Err(format!(
                    "path {path} is both removed and created or replaced"
                ));
            }
        }

        // Rule 7: a migrate shim removal is verified after it.
        if self.purpose == PlanPurpose::Migrate {
            for (i, step) in self.steps.iter().enumerate() {
                if step.kind == StepKind::WriteShim
                    && step.write.as_ref().is_some_and(FileWrite::is_remove)
                    && !verify_res.iter().any(|&r| r > i)
                {
                    return Err(
                        "a WRITE_SHIM Remove in a migrate plan has no VERIFY_RESOLUTION after it"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    /// The module's own `plan` and `step`, over a list of kinds.
    fn plan_of(kinds: &[StepKind]) -> MigrationPlan {
        plan(
            kinds
                .iter()
                .enumerate()
                .map(|(i, k)| step(u32::try_from(i).unwrap() + 1, *k))
                .collect(),
        )
    }

    #[test]
    fn invariant_01_an_interleaved_plan_is_refused_rather_than_mis_ordered() {
        // `check_ordering` compares *positions*, which is only "the guard for
        // this removal" while a plan carries one package. A step does not name
        // the package it acts on, so the pairwise check cannot be written yet —
        // and the first-position comparison would pass a plan that removes B
        // before B was ever added (F-06).
        //
        // What can be written is the assumption the check silently rested on.
        let interleaved = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::RemoveSource,
            StepKind::RemoveSource,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
        ]);
        let err = interleaved
            .check_ordering()
            .expect_err("a batch plan cannot be ordered by first position");
        assert!(err.contains("INV-01"), "{err}");

        // And the single-package plan this project emits still passes.
        let ordinary = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::SetPrimary,
            StepKind::RemoveSource,
            StepKind::VerifyRemoval,
        ]);
        ordinary
            .check_ordering()
            .expect("the ordinary plan is fine");

        // The original defect, unchanged: a removal before its guard.
        let inverted = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::RemoveSource,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
        ]);
        assert!(inverted.check_ordering().is_err());
    }

    #[test]
    fn invariant_01_remove_source_after_verify_resolution() {
        // F.md Design §4 (SG-4): when both are present, the resolution is
        // verified before the source is removed, and a plan checks it once.
        let ordered = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::SetPrimary,
            StepKind::VerifyResolution,
            StepKind::RemoveSource,
            StepKind::VerifyRemoval,
            StepKind::RecordHistory,
        ]);
        ordered.check_ordering().expect("the planner's order");

        let late = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::SetPrimary,
            StepKind::RemoveSource,
            StepKind::VerifyResolution,
            StepKind::VerifyRemoval,
        ]);
        let err = late
            .check_ordering()
            .expect_err("a removal before the resolution is verified");
        assert!(err.contains("VerifyResolution"), "{err}");

        let twice = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::SetPrimary,
            StepKind::VerifyResolution,
            StepKind::VerifyResolution,
            StepKind::RecordHistory,
        ]);
        assert!(twice.check_ordering().is_err(), "at most one");

        // Observed before the destination was added, verified and made
        // primary: a stale resolution guards nothing (security review, M-1).
        for early in [
            vec![
                StepKind::SnapshotBefore,
                StepKind::VerifyResolution,
                StepKind::AddDestination,
                StepKind::VerifyDestination,
                StepKind::SetPrimary,
                StepKind::RemoveSource,
            ],
            vec![
                StepKind::SnapshotBefore,
                StepKind::AddDestination,
                StepKind::VerifyDestination,
                StepKind::VerifyResolution,
                StepKind::SetPrimary,
                StepKind::RemoveSource,
            ],
        ] {
            assert!(plan_of(&early).check_ordering().is_err(), "{early:?}");
        }

        // A retained plan with no removal needs no particular position.
        let retained = plan_of(&[
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::SetPrimary,
            StepKind::VerifyResolution,
            StepKind::RecordHistory,
        ]);
        retained.check_ordering().expect("no removal to guard");
    }

    #[test]
    fn a_resolves_to_check_round_trips_and_a_bad_name_fails_to_load() {
        let check = VerificationCheck::ResolvesTo {
            executable: ExecutableName::parse("htop").unwrap(),
            provider: ProviderId::new("b"),
            package: "htop".into(),
        };
        let text = serde_json::to_string(&check).unwrap();
        assert_eq!(
            text,
            r#"{"check":"RESOLVES_TO","executable":"htop","provider":"b","package":"htop"}"#
        );
        assert_eq!(
            serde_json::from_str::<VerificationCheck>(&text).unwrap(),
            check
        );
        assert!(serde_json::from_str::<VerificationCheck>(
            r#"{"check":"RESOLVES_TO","executable":"a/b","provider":"b","package":"x"}"#
        )
        .is_err());
    }

    #[test]
    fn an_unrecognised_check_is_read_and_never_satisfied() {
        // The tolerance added to keep a new variant additive is also a way to
        // re-open the defect the variant was added to close: an executor that
        // skipped what it did not recognise, found the rest satisfied by state
        // predating the plan, and cleared INV-01's gate. An unknown is never a
        // yes (`.claude/rules/domain.md`).
        for known in [
            VerificationCheck::ProviderReportsActive,
            VerificationCheck::PackageAbsent,
            VerificationCheck::PackageNewlyPresent,
            VerificationCheck::NoCrossProviderLinkage,
        ] {
            assert!(known.is_satisfiable(), "{known:?}");
        }
        assert!(!VerificationCheck::Unknown.is_satisfiable());

        let mut plan = plan_of(&[StepKind::SnapshotBefore, StepKind::VerifyDestination]);
        plan.steps[1].verification = vec![
            VerificationCheck::ProviderReportsActive,
            VerificationCheck::Unknown,
        ];
        assert!(
            !plan.verification_is_performable(),
            "a plan this build cannot fully verify is not one it may execute"
        );
        plan.steps[1].verification = vec![VerificationCheck::ProviderReportsActive];
        assert!(plan.verification_is_performable());
    }

    #[test]
    fn a_verification_check_from_a_newer_build_is_read_rather_than_refused() {
        // Adding a variant must stay additive. Without the unknown-tolerant
        // variant the whole plan is rejected by an older build and no analysis
        // happens at all — a breaking change wearing an additive face, which
        // this project has already made once (SE-053).
        let json = r#"{"check":"SOMETHING_A_LATER_BUILD_ADDED"}"#;
        let check: VerificationCheck = serde_json::from_str(json).expect("tolerated");
        assert_eq!(check, VerificationCheck::Unknown);

        // And the ones that exist round-trip by name.
        for (value, text) in [
            (VerificationCheck::PackageAbsent, "PACKAGE_ABSENT"),
            (
                VerificationCheck::PackageNewlyPresent,
                "PACKAGE_NEWLY_PRESENT",
            ),
        ] {
            let encoded = serde_json::to_string(&value).unwrap();
            assert!(encoded.contains(text), "{encoded}");
            assert_eq!(
                serde_json::from_str::<VerificationCheck>(&encoded).unwrap(),
                value
            );
        }
    }

    use super::*;

    fn step(index: u32, kind: StepKind) -> MigrationStep {
        MigrationStep {
            primary: None,
            write: None,
            index,
            kind,
            provider: None,
            commands: vec![],
            verification: vec![],
            reason: Reason::new("test"),
        }
    }

    /// A command carrying one elevation and nothing else that matters here.
    fn cmd(elevation: Elevation) -> PlanCommand {
        PlanCommand {
            target: CommandTarget::Provider,
            program: "/p/bin/x".into(),
            argv: vec!["read".into()],
            environment: BTreeMap::new(),
            elevation,
            placeholder: false,
            success: SuccessSemantic::ExitStatus,
        }
    }

    fn cmd_with_success(success: SuccessSemantic) -> PlanCommand {
        PlanCommand {
            success,
            ..cmd(Elevation::None)
        }
    }

    #[test]
    fn an_unknown_elevation_is_reported_separately_from_a_required_one() {
        // `steps_with_unknown_elevation` had **no test at all** - zero
        // references outside its one call site in the renderer - in a crate
        // carrying a 95% coverage floor (F-36, raised by `spec-guardian`).
        //
        // It became untested rather than started that way: the only reachable
        // `unknown` in the shipped data was MacPorts' `verify`, and observing
        // that it needs no elevation turned it into a `none` (F-24). No plan
        // built from today's data can produce an `Unknown`, so the renderer arm
        // and its locale key are now exercised by nothing. They are not
        // unreachable: a provider present in `registry.rs` with no row in
        // `provider-commands.toml` yields `Unknown` on every command, and
        // nothing asserts that cannot happen.
        //
        // Constructed rather than planned, deliberately. A test that had to
        // manufacture a fake provider entry to reach this would be asserting
        // the planner's behaviour; this asserts the domain's, which is where
        // the method lives and where the property is total.
        let mut required = step(1, StepKind::AddDestination);
        required.commands = vec![cmd(Elevation::Required {
            reason: "the prefix is not user-writable".into(),
        })];
        let mut unknown = step(2, StepKind::VerifyDestination);
        unknown.commands = vec![cmd(Elevation::Unknown)];
        let mut plain = step(3, StepKind::RecordHistory);
        plain.commands = vec![cmd(Elevation::None)];

        let p = plan(vec![required, unknown, plain]);

        assert_eq!(
            p.steps_with_unknown_elevation(),
            vec![2],
            "only the step whose command is Unknown belongs here"
        );
        assert_eq!(
            p.steps_requiring_elevation(),
            vec![1],
            "and it must not appear among the steps that definitely elevate"
        );

        // The disjointness the doc comment claims, asserted rather than
        // described: a step whose commands are *both* is required, not unknown,
        // because "we know this one elevates" outranks "we do not know about
        // that one" when deciding what to warn a user about.
        let mut both = step(1, StepKind::AddDestination);
        both.commands = vec![
            cmd(Elevation::Unknown),
            cmd(Elevation::Required { reason: "r".into() }),
        ];
        let p = plan(vec![both]);
        assert_eq!(p.steps_requiring_elevation(), vec![1]);
        assert!(
            p.steps_with_unknown_elevation().is_empty(),
            "the two lists are disjoint by construction"
        );
    }

    fn plan(steps: Vec<MigrationStep>) -> MigrationPlan {
        MigrationPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            package: PackageIdentity::new(ProviderId::new("a"), "x"),
            source: ProviderId::new("a"),
            destination: ProviderId::new("b"),
            destination_package: Some("x".into()),
            retain_source: false,
            entered_by: Some(EntryMode::DefaultView),
            source_ownership: Some(Ownership::TopLevel),
            primary_after: ProviderId::new("b"),
            recommendation: Outcome::MigrateTo {
                provider: ProviderId::new("b"),
            },
            overrode: None,
            steps,
            risks: vec![],
            elevated_steps: vec![],
            policy_version: "0".into(),
            purpose: PlanPurpose::Migrate,
            dry_run_only: true,
        }
    }

    #[test]
    fn destination_before_source_is_enforced() {
        let good = plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::AddDestination),
            step(3, StepKind::VerifyDestination),
            step(4, StepKind::RemoveSource),
        ]);
        assert!(good.check_ordering().is_ok());
        let bad = plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::RemoveSource),
            step(3, StepKind::AddDestination),
            step(4, StepKind::VerifyDestination),
        ]);
        assert!(bad.check_ordering().unwrap_err().contains("INV-01"));
        let no_snapshot = plan(vec![step(1, StepKind::AddDestination)]);
        assert!(no_snapshot.check_ordering().is_err());
    }

    #[test]
    fn a_command_that_does_not_say_how_it_succeeds_is_unknown_not_exit_status() {
        // The whole point of the type. A reader meeting a plan written before
        // this field existed must not fall back to exit status: on MacPorts
        // `verify` that is a check which cannot fail, and INV-01 puts it in
        // front of `REMOVE_SOURCE` (F-33).
        //
        // Asserted through serde rather than through `Default`, because the
        // hazard is a *document*, and `#[serde(default)]` on the field is the
        // line that makes it safe.
        let without: PlanCommand = serde_json::from_str(
            r#"{"target":{"target":"PROVIDER"},"program":"/p/bin/x","argv":["read"],
                "elevation":{"elevation":"NONE"},"placeholder":false}"#,
        )
        .expect("a document predating the field must still parse");
        assert_eq!(
            without.success,
            SuccessSemantic::Unknown,
            "absent must mean unknown, never exit status"
        );

        let unrecognised: PlanCommand = serde_json::from_str(
            r#"{"target":{"target":"PROVIDER"},"program":"/p/bin/x","argv":["read"],
                "elevation":{"elevation":"NONE"},"placeholder":false,
                "success":{"success":"STDOUT_MATCHES_A_REGEX_A_NEWER_BUILD_ADDED"}}"#,
        )
        .expect("an unrecognised semantic must parse, not fail");
        assert_eq!(
            unrecognised.success,
            SuccessSemantic::Unknown,
            "a semantic this build does not know is one it cannot perform"
        );
    }

    #[test]
    fn a_stated_success_semantic_round_trips() {
        let json = serde_json::to_string(&cmd_with_success(SuccessSemantic::StdoutNamesPackage))
            .expect("serialises");
        assert!(
            json.contains(r#""success":{"success":"STDOUT_NAMES_PACKAGE"}"#),
            "the wire shape is the tagged one the other plan enums use: {json}"
        );
        let back: PlanCommand = serde_json::from_str(&json).expect("parses");
        assert_eq!(back.success, SuccessSemantic::StdoutNamesPackage);
    }

    #[test]
    fn steps_whose_command_cannot_say_how_it_succeeds_are_reported() {
        let mut stated = step(1, StepKind::AddDestination);
        stated.commands = vec![cmd_with_success(SuccessSemantic::ExitStatus)];
        let mut silent = step(2, StepKind::VerifyDestination);
        silent.commands = vec![cmd_with_success(SuccessSemantic::Unknown)];
        let mut other = step(3, StepKind::VerifyRemoval);
        other.commands = vec![cmd_with_success(SuccessSemantic::StdoutNamesPackage)];

        let p = plan(vec![stated, silent, other]);

        assert_eq!(
            p.steps_with_unknown_success(),
            vec![2],
            "only the step whose command cannot say belongs here"
        );
    }

    #[test]
    fn a_step_with_no_commands_at_all_is_not_reported_as_unknown() {
        // `VERIFY_REMOVAL` carries no command today (`plan.v2.md` executor-debt
        // item 3, which this pass does not close). A step with nothing to run
        // has nothing whose success semantic could be missing, and reporting it
        // would make the accessor fire on every plan and so mean nothing.
        let bare = step(1, StepKind::VerifyRemoval);
        assert!(bare.commands.is_empty());
        assert!(plan(vec![bare]).steps_with_unknown_success().is_empty());
    }

    /// Every pair of the two fields the level is derived from, absences
    /// included.
    fn every_pair() -> Vec<(Option<EntryMode>, Option<Ownership>)> {
        let entries = [
            None,
            Some(EntryMode::DefaultView),
            Some(EntryMode::Advanced),
            Some(EntryMode::Named),
        ];
        let ownerships = [
            None,
            Some(Ownership::TopLevel),
            Some(Ownership::Dependency),
            Some(Ownership::Orphan),
            Some(Ownership::Unknown),
        ];
        entries
            .iter()
            .flat_map(|e| ownerships.iter().map(move |o| (*e, *o)))
            .collect()
    }

    #[test]
    fn invariant_13_every_entry_and_ownership_pair_but_one_is_the_strictest() {
        // Work order 16 part K, D5: only a removal of a default-view row the
        // provider records as the user's own request is `REMOVAL`; every other
        // pair, absences included, is `ADVANCED_REMOVAL`; and a plan that keeps
        // the source is `PLAN` whatever the pair.
        let removing = [
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::RemoveSource,
            StepKind::VerifyRemoval,
            StepKind::RecordHistory,
        ];
        let keeping = [
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::RecordHistory,
        ];
        let pairs = every_pair();
        assert_eq!(pairs.len(), 20);
        for (entered_by, source_ownership) in pairs {
            let mut removal = plan_of(&removing);
            removal.entered_by = entered_by;
            removal.source_ownership = source_ownership;
            let expected = if (entered_by, source_ownership)
                == (Some(EntryMode::DefaultView), Some(Ownership::TopLevel))
            {
                ConfirmationLevel::Removal
            } else {
                ConfirmationLevel::AdvancedRemoval
            };
            assert_eq!(
                removal.confirmation_level(),
                expected,
                "{entered_by:?}, {source_ownership:?}"
            );
            let mut kept = plan_of(&keeping);
            kept.retain_source = true;
            kept.entered_by = entered_by;
            kept.source_ownership = source_ownership;
            assert_eq!(
                kept.confirmation_level(),
                ConfirmationLevel::Plan,
                "{entered_by:?}, {source_ownership:?}"
            );
        }
        // Ordered by inclusion.
        assert!(ConfirmationLevel::Plan < ConfirmationLevel::Removal);
        assert!(ConfirmationLevel::Removal < ConfirmationLevel::AdvancedRemoval);
    }

    #[test]
    fn any_removal_signal_raises_the_level() {
        // "A removal" is `retainSource: false` or any removal step: a plan whose
        // two signals disagree is treated as removing (D5; mutant 10).
        let keeping = [
            StepKind::SnapshotBefore,
            StepKind::AddDestination,
            StepKind::VerifyDestination,
            StepKind::RecordHistory,
        ];
        let mut retained = plan_of(&keeping);
        retained.retain_source = true;
        assert!(!retained.removes_source());
        assert_eq!(retained.confirmation_level(), ConfirmationLevel::Plan);

        let mut flag_only = plan_of(&keeping);
        flag_only.retain_source = false;
        assert!(flag_only.removes_source());
        assert_eq!(flag_only.confirmation_level(), ConfirmationLevel::Removal);

        for kind in [
            StepKind::RemoveSource,
            StepKind::VerifyRemoval,
            StepKind::CleanupReview,
        ] {
            let mut kinds = keeping.to_vec();
            kinds.insert(3, kind);
            let mut step_only = plan_of(&kinds);
            step_only.retain_source = true;
            assert!(step_only.has_removal_steps(), "{kind:?}");
            assert!(step_only.removes_source(), "{kind:?}");
            assert_eq!(
                step_only.confirmation_level(),
                ConfirmationLevel::Removal,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn source_ownership_is_written_out_and_absence_stays_absence() {
        // `TOP_LEVEL` is never collapsed into absence (D3; mutant 20b), and a
        // document from before the field loads with `None`.
        let written = serde_json::to_value(plan(vec![])).unwrap();
        assert_eq!(written["sourceOwnership"], "TOP_LEVEL");
        let mut absent = plan(vec![]);
        absent.source_ownership = None;
        let written = serde_json::to_value(&absent).unwrap();
        assert!(written.get("sourceOwnership").is_none());
        let read: MigrationPlan = serde_json::from_value(written).unwrap();
        assert_eq!(read.source_ownership, None);
    }

    fn shim_create(name: &str) -> FileWrite {
        FileWrite::Shim(crate::file_write::ShimWrite {
            path: format!("/home/u/.local/share/macportsbrew/bin/{name}"),
            name: crate::shim_name::ShimName::parse(name).expect("a legal name"),
            operation: crate::file_write::ShimOperation::Create {
                target: format!("/opt/dest/bin/{name}"),
            },
            slot: crate::file_write::ShimSlot::Absent,
            directories: Vec::new(),
            reverse: Some(crate::file_write::WriteReverse::RemoveShim {
                expect: format!("/opt/dest/bin/{name}"),
            }),
        })
    }

    fn shim_remove(name: &str) -> FileWrite {
        FileWrite::Shim(crate::file_write::ShimWrite {
            path: format!("/home/u/.local/share/macportsbrew/bin/{name}"),
            name: crate::shim_name::ShimName::parse(name).expect("a legal name"),
            operation: crate::file_write::ShimOperation::Remove {
                expect: format!("/opt/dest/bin/{name}"),
            },
            slot: crate::file_write::ShimSlot::RecordedShim {
                target: format!("/opt/dest/bin/{name}"),
            },
            directories: Vec::new(),
            reverse: None,
        })
    }

    fn block_create() -> FileWrite {
        FileWrite::PathBlock(crate::file_write::PathBlockWrite {
            path: "/home/u/.zprofile".into(),
            operation: crate::file_write::BlockOperation::Create,
            planned: crate::file_write::ShellFileState::Absent,
            block_before: None,
            block_after: Some("# >>> macportsbrew >>>\n".into()),
            preview: "+# >>> macportsbrew >>>\n".into(),
            reverse: Some(crate::file_write::WriteReverse::RemoveBlock),
        })
    }

    fn block_remove() -> FileWrite {
        FileWrite::PathBlock(crate::file_write::PathBlockWrite {
            path: "/home/u/.zprofile".into(),
            operation: crate::file_write::BlockOperation::Remove,
            planned: crate::file_write::ShellFileState::Absent,
            block_before: Some("# >>> macportsbrew >>>\n".into()),
            block_after: None,
            preview: "-# >>> macportsbrew >>>\n".into(),
            reverse: None,
        })
    }

    fn with_write(index: u32, kind: StepKind, write: FileWrite) -> MigrationStep {
        let mut s = step(index, kind);
        s.write = Some(write);
        s
    }

    fn ordered_migrate_writes() -> MigrationPlan {
        plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::AddDestination),
            step(3, StepKind::VerifyDestination),
            step(4, StepKind::SetPrimary),
            with_write(5, StepKind::WriteShim, shim_create("git")),
            with_write(6, StepKind::WritePathBlock, block_create()),
            step(7, StepKind::VerifyResolution),
            step(8, StepKind::RecordHistory),
        ])
    }

    #[test]
    fn write_kinds_are_mutating() {
        assert!(StepKind::WriteShim.is_mutating());
        assert!(StepKind::WritePathBlock.is_mutating());
    }

    #[test]
    fn a_ordered_layer4_migrate_plan_passes() {
        ordered_migrate_writes()
            .check_ordering()
            .expect("the D2 order");
    }

    #[test]
    fn invariant_01_no_write_step_precedes_the_verify_destination_guarding_it() {
        let mut p = ordered_migrate_writes();
        p.steps.swap(2, 4);
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p.check_ordering().expect_err("write before its guard");
        assert!(err.contains("VERIFY_DESTINATION"), "{err}");
    }

    #[test]
    fn invariant_01_a_write_without_a_verify_resolution_after_it_is_refused() {
        let mut p = ordered_migrate_writes();
        p.steps.retain(|s| s.kind != StepKind::VerifyResolution);
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p
            .check_ordering()
            .expect_err("no resolution after the write");
        assert!(err.contains("VERIFY_RESOLUTION"), "{err}");
    }

    #[test]
    fn a_second_write_is_ordered_even_when_the_first_is_not_the_violation() {
        let mut p = ordered_migrate_writes();
        // A second shim after the resolution: the first occurrence is fine, so
        // a check that looked only at `.position()` would pass.
        p.steps
            .insert(7, with_write(0, StepKind::WriteShim, shim_create("curl")));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p
            .check_ordering()
            .expect_err("the later write is unordered");
        assert!(err.contains("VERIFY_RESOLUTION"), "{err}");
    }

    #[test]
    fn a_shim_create_after_the_block_create_is_refused() {
        let mut p = ordered_migrate_writes();
        p.steps.swap(4, 5);
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p.check_ordering().expect_err("rule 2");
        assert!(err.contains("WRITE_PATH_BLOCK"), "{err}");
    }

    #[test]
    fn a_revert_removes_the_block_before_the_shims() {
        let good = {
            let mut p = plan(vec![
                step(1, StepKind::SnapshotBefore),
                with_write(2, StepKind::WritePathBlock, block_remove()),
                with_write(3, StepKind::WriteShim, shim_remove("git")),
                step(4, StepKind::RecordHistory),
            ]);
            p.purpose = PlanPurpose::Revert;
            p
        };
        good.check_ordering().expect("rule 3");
        let mut bad = good.clone();
        bad.steps.swap(1, 2);
        for (i, s) in bad.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = bad.check_ordering().expect_err("block after shim");
        assert!(err.contains("WRITE_PATH_BLOCK"), "{err}");
    }

    #[test]
    fn one_path_is_never_both_removed_and_created() {
        let mut p = ordered_migrate_writes();
        p.steps
            .insert(6, with_write(0, StepKind::WriteShim, shim_remove("git")));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p.check_ordering().expect_err("rule 4");
        assert!(err.contains("both removed"), "{err}");
    }

    #[test]
    fn a_restore_shim_replace_needs_no_verify_destination() {
        let mut p = plan(vec![
            step(1, StepKind::SnapshotBefore),
            with_write(
                2,
                StepKind::WriteShim,
                FileWrite::Shim(crate::file_write::ShimWrite {
                    path: "/home/u/.local/share/macportsbrew/bin/git".into(),
                    name: crate::shim_name::ShimName::parse("git").unwrap(),
                    operation: crate::file_write::ShimOperation::Replace {
                        from: "/opt/old/bin/git".into(),
                        target: "/opt/new/bin/git".into(),
                    },
                    slot: crate::file_write::ShimSlot::RecordedShim {
                        target: "/opt/old/bin/git".into(),
                    },
                    directories: Vec::new(),
                    reverse: Some(crate::file_write::WriteReverse::RestoreShim {
                        from: "/opt/old/bin/git".into(),
                    }),
                }),
            ),
            step(3, StepKind::VerifyResolution),
            step(4, StepKind::RecordHistory),
        ]);
        p.purpose = PlanPurpose::Restore;
        p.check_ordering().expect("rule 6");
        p.purpose = PlanPurpose::Migrate;
        let err = p.check_ordering().expect_err("migrate cannot use rule 6");
        assert!(err.contains("VERIFY_DESTINATION"), "{err}");
    }

    #[test]
    fn a_migrate_shim_remove_needs_a_verify_resolution_after_it() {
        let mut p = plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::VerifyDestination),
            with_write(3, StepKind::WriteShim, shim_remove("git")),
            step(4, StepKind::RecordHistory),
        ]);
        let err = p.check_ordering().expect_err("rule 7");
        assert!(err.contains("VERIFY_RESOLUTION"), "{err}");
        p.steps.insert(3, step(0, StepKind::VerifyResolution));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        p.check_ordering().expect("resolution after the removal");
    }

    #[test]
    fn a_write_step_without_its_file_write_is_refused() {
        let p = plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::VerifyDestination),
            step(3, StepKind::WriteShim),
            step(4, StepKind::VerifyResolution),
            step(5, StepKind::RecordHistory),
        ]);
        let err = p.check_ordering().expect_err("presence");
        assert!(err.contains("no FileWrite"), "{err}");
    }

    #[test]
    fn a_create_without_its_reverse_is_refused() {
        let mut write = shim_create("git");
        if let FileWrite::Shim(w) = &mut write {
            w.reverse = None;
        }
        let mut p = ordered_migrate_writes();
        p.steps[4].write = Some(write);
        let err = p.check_ordering().expect_err("reverse");
        assert!(err.contains("reverse"), "{err}");
    }

    #[test]
    fn a_create_whose_reverse_is_the_wrong_kind_is_refused() {
        let mut write = shim_create("git");
        if let FileWrite::Shim(w) = &mut write {
            w.reverse = Some(crate::file_write::WriteReverse::RestoreShim {
                from: "/opt/old/bin/git".into(),
            });
        }
        let mut p = ordered_migrate_writes();
        p.steps[4].write = Some(write);
        let err = p.check_ordering().expect_err("wrong reverse");
        assert!(err.contains("reverse"), "{err}");
    }

    #[test]
    fn a_later_create_before_its_verify_destination_is_refused() {
        let mut p = ordered_migrate_writes();
        // First write is ordered; a second create is inserted before the guard.
        p.steps
            .insert(2, with_write(0, StepKind::WriteShim, shim_create("curl")));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p
            .check_ordering()
            .expect_err("the earlier write is unordered");
        assert!(err.contains("VERIFY_DESTINATION"), "{err}");
    }

    #[test]
    fn a_later_shim_create_after_the_block_is_refused() {
        let mut p = ordered_migrate_writes();
        p.steps
            .insert(6, with_write(0, StepKind::WriteShim, shim_create("curl")));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p.check_ordering().expect_err("rule 2, later shim");
        assert!(err.contains("WRITE_PATH_BLOCK"), "{err}");
    }

    #[test]
    fn a_later_revert_shim_remove_before_the_block_is_refused() {
        let mut p = plan(vec![
            step(1, StepKind::SnapshotBefore),
            with_write(2, StepKind::WritePathBlock, block_remove()),
            with_write(3, StepKind::WriteShim, shim_remove("git")),
            step(4, StepKind::RecordHistory),
        ]);
        p.purpose = PlanPurpose::Revert;
        p.steps
            .insert(1, with_write(0, StepKind::WriteShim, shim_remove("curl")));
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p.check_ordering().expect_err("rule 3, earlier shim");
        assert!(err.contains("WRITE_PATH_BLOCK"), "{err}");
    }

    #[test]
    fn a_later_migrate_shim_remove_without_resolution_is_refused() {
        let p = plan(vec![
            step(1, StepKind::SnapshotBefore),
            step(2, StepKind::VerifyDestination),
            with_write(3, StepKind::WriteShim, shim_remove("git")),
            step(4, StepKind::VerifyResolution),
            with_write(5, StepKind::WriteShim, shim_remove("curl")),
            step(6, StepKind::RecordHistory),
        ]);
        let err = p.check_ordering().expect_err("rule 7, later remove");
        assert!(err.contains("VERIFY_RESOLUTION"), "{err}");
    }

    #[test]
    fn a_tool_target_does_not_deserialise() {
        assert!(serde_json::from_str::<CommandTarget>(r#"{"target":"TOOL"}"#).is_err());
    }

    #[test]
    fn a_directory_that_is_not_an_ancestor_of_the_shim_is_refused() {
        let mut write = shim_create("git");
        if let FileWrite::Shim(w) = &mut write {
            w.directories = vec!["/opt/homebrew".into()];
        }
        let mut p = ordered_migrate_writes();
        p.steps[4].write = Some(write);
        let err = p.check_ordering().expect_err("foreign directory");
        assert!(err.contains("path"), "{err}");
    }

    #[test]
    fn a_create_against_a_recorded_slot_is_refused() {
        let mut write = shim_create("git");
        if let FileWrite::Shim(w) = &mut write {
            w.slot = crate::file_write::ShimSlot::RecordedShim {
                target: "/opt/dest/bin/git".into(),
            };
        }
        let mut p = ordered_migrate_writes();
        p.steps[4].write = Some(write);
        let err = p.check_ordering().expect_err("slot disagrees");
        assert!(err.contains("path"), "{err}");
    }

    #[test]
    fn a_write_path_with_dot_dot_is_refused() {
        let mut write = shim_create("git");
        if let FileWrite::Shim(w) = &mut write {
            w.path = "/home/u/.local/share/macportsbrew/bin/../git".into();
        }
        let mut p = ordered_migrate_writes();
        p.steps[4].write = Some(write);
        let err = p.check_ordering().expect_err("dot-dot path");
        assert!(err.contains("path"), "{err}");
    }

    #[test]
    fn invariant_01_no_remove_source_precedes_a_shims_verify_resolution() {
        let mut p = ordered_migrate_writes();
        p.steps.push(step(0, StepKind::RemoveSource));
        p.steps.swap(6, 8);
        for (i, s) in p.steps.iter_mut().enumerate() {
            s.index = u32::try_from(i).unwrap() + 1;
        }
        let err = p
            .check_ordering()
            .expect_err("removal before the shim's resolution");
        assert!(
            err.contains("VERIFY_RESOLUTION") || err.contains("VerifyResolution"),
            "{err}"
        );
    }
}
