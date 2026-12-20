// SPDX-License-Identifier: Apache-2.0

//! Every decision the run loop makes, as pure functions (DP-024, SE-092).
//!
//! The loop itself — build a read, run it, hand back what came out — is an I/O
//! shell in the command-line crate (`crates/cli/src/executor/`). It decides
//! nothing: it asks [`next_action`] what to do with each step, runs only what
//! that answers [`Action::Dispatch`] for, asks [`judge_step`] what the reads
//! established, and asks [`outcome_of`] how the run ended. Nothing here runs
//! anything, reads a clock or names a provider (INV-17).
//!
//! **The rules, in the order they apply.**
//!
//! 1. The execution gate is consulted before the first step and a plan it
//!    refused runs nothing (`execution_gate`, SE-050 "Not closed" 1). That is
//!    the shell's first line; everything below is defence in depth behind it,
//!    because in this build the gate refuses every plan the planner builds.
//! 2. A plan carrying `MANUAL_REVIEW` halts before any dispatch, whichever step
//!    is asked about (INV-19): [`next_action`] checks the whole plan first.
//! 3. **The dispatch guard comes before every other question about a step.** A
//!    mutating step is never answered [`Action::Dispatch`]: with a command it
//!    halts ([`HaltReason::UnexecutedMutation`]), without one it is passed over
//!    as [`Disposition::NotDispatchedMutating`]. The guard is keyed on
//!    `StepKind::is_mutating` alone and reads neither the build's mutation
//!    constant nor the plan's own claim about it, so flipping either cannot
//!    reach a provider (A11).
//! 4. `SNAPSHOT_BEFORE` and `RECORD_HISTORY` are performed only under a
//!    [`MutationAllowance`] ([`Action::TakeSnapshot`], [`Action::RecordHistory`]);
//!    the read-only loop passes them over
//!    ([`Disposition::NotPerformedInThisBuild`]), and a run that skipped one is
//!    never [`RunOutcome::Completed`] (A6). A mutating command is never
//!    dispatched unless `SNAPSHOT_BEFORE` was recorded taken.
//! 5. A verification step passes only when every check it carries is evaluable
//!    on that step kind and backed by a command whose read passed; a
//!    `PACKAGE_NEWLY_PRESENT` also needs the destination package absent from the
//!    snapshot taken before the run. Anything else halts as
//!    [`HaltReason::Unevaluable`] — never a pass. DP-051's four checks on a
//!    `VERIFY_DESTINATION` are answered through the destination site instead
//!    ([`next_destination_question`]): `Fails` halts, and `Unchecked` records
//!    [`Disposition::VerifiedWithUnchecked`], under which the source is never
//!    removed (rule 10). `VERIFY_RESOLUTION` is
//!    judged by [`judge_resolution`] from fresh resolutions the shell obtains
//!    ([`Action::Resolve`]); an unobserved one is unevaluable, never a pass.
//! 6. A read is judged by `verification::evaluate`, never by a process's exit
//!    status alone (`04-migration-and-safety.md`, "The install command exited
//!    0 is not verification"): a read that did not finish, or was cut at the
//!    cap, certifies nothing.
//! 7. What is kept of a read is [`ReadEvidence`] — the result, the line count
//!    and the truncation flag. There is no field for output, so a record
//!    cannot carry a machine's inventory (`plan.v2.md`, obligation 3).
//! 8. **A `VERIFY_DESTINATION` is certified only after its provider's
//!    configuration was re-checked** (SE-107 C1): [`next_action`] answers
//!    [`Action::Certify`] for it, [`judge_step`] refuses it
//!    ([`Unevaluable::NotCertifiedHere`]) whatever its reads say, and
//!    [`certify_destination`] — which takes a [`ConfigurationRechecked`] token
//!    by value, constructed only by the re-check — is the only path to its
//!    `Verified`.
//! 9. **The destination is read again immediately before `REMOVE_SOURCE`**
//!    (slice 6 part C; work order 16 part S, §6): [`reverify_for`] names the
//!    `VERIFY_DESTINATION` whose own commands are re-read, carried in
//!    [`Action::DispatchMutating`], and [`destination_still_verified`] must
//!    answer `Ok` before each removal command is handed over.
//! 10. **A `VERIFY_DESTINATION` with anything unchecked keeps the source**:
//!     `REMOVE_SOURCE`, its `VERIFY_REMOVAL` and any `CLEANUP_REVIEW` are recorded
//!     [`Disposition::SourceKeptUnchecked`], on a positive match of the record
//!     before them, and the run ends [`RunOutcome::CompletedWithUnchecked`],
//!     never [`RunOutcome::Completed`].
//!
//! **History (obligation 12).** A mutating run writes a history record on
//! every way it ends — but only under a [`MutationAllowance`], which no shipped
//! build has, so what the read-only loop returns is the per-step
//! [`StepRecord`] list and the [`RunOutcome`], the material a record is built
//! from (`crate::history::run_record`). Under an allowance the shell writes the
//! snapshot first ([`Action::TakeSnapshot`]) and the record last
//! ([`Action::RecordHistory`], stored pending: a record never certifies its own
//! write, and what confirms it is a read-back, `crate::history::read_back_matches`).

use crate::configuration_recheck::ConfigurationRechecked;
use crate::execution_gate::{
    answers, destination_contract_complete, evaluable_in_this_build, is_site_answered, GateReport,
    MutationAllowance,
};
use crate::planner::{elevation_for, package_kind_in};
use crate::provider_commands;
use crate::verification_json::linked_report;
use macportsbrew_domain::{
    evaluate_with, expectation_for, Capability, CapabilityState, CheckAnswer, CheckFailure,
    CommandEnd, CommandTarget, ConcurrentProviderActivity, DestinationCheck, DomainError,
    Elevation, ErrorId, ExecutableName, ExpectationError, FailureCause, MigrationPlan,
    MigrationStep, PackageKind, PlanCommand, PrimaryDecision, ProviderId, ProviderInventory,
    ProviderPresence, ReadEvidence, ReadOutput, Snapshot, StepKind, UncheckedCause, UncheckedEntry,
    UndeterminedCause, Verdict, VerificationCheck,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// The exit code of a partial success (`06-cli-and-ux.md`; INV-03). No
/// `ErrorId` carries it: a partial success is an outcome, not an error.
pub const PARTIAL_SUCCESS_EXIT_CODE: i32 = 3;

/// What became of one step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "disposition")]
pub enum Disposition {
    /// A verification step whose every check was evaluated and passed.
    Verified {
        /// One per command, in order.
        evidence: Vec<ReadEvidence>,
    },
    /// A `VERIFY_DESTINATION` whose reads passed, whose checks answered no
    /// `Fails`, and at least one of whose checks could not be told. **Not
    /// `Verified`, on purpose**: a field on that variant would let every match
    /// on it keep compiling and remove the source.
    VerifiedWithUnchecked {
        /// One per command, in order.
        evidence: Vec<ReadEvidence>,
        /// What could not be told, in the order it was asked. Never empty.
        unchecked: Vec<UncheckedEntry>,
    },
    /// A `REMOVE_SOURCE`, its `VERIFY_REMOVAL` or a `CLEANUP_REVIEW`, passed over
    /// because the destination was recorded
    /// [`Disposition::VerifiedWithUnchecked`]: the source was kept.
    SourceKeptUnchecked,
    /// `SNAPSHOT_BEFORE` or `RECORD_HISTORY` on the read-only loop, which
    /// performs neither (only a run under a [`MutationAllowance`] does).
    NotPerformedInThisBuild,
    /// `SNAPSHOT_BEFORE` performed: the snapshot was written durably and read
    /// back, before the marker and before the first change (pass 08 slice 5,
    /// D1).
    SnapshotTaken,
    /// `RECORD_HISTORY` performed: the step the record is built with. **Pending
    /// by design** (D3): a record never certifies its own write, so whether it
    /// was written and read back is the report's fact, not the step's.
    RecordPendingReadBack,
    /// A mutating step with no command, passed over and not dispatched.
    NotDispatchedMutating,
    /// A command-less `SET_PRIMARY` whose decision is `NOTHING_TO_CHANGE` or
    /// `NO_EXECUTABLES` (F.md Design §4, SG2-N2): there is nothing to set, so
    /// the step is done with nothing dispatched. Never answered for any other
    /// step or decision.
    NothingToChange,
    /// A `VERIFY_RESOLUTION` whose every `RESOLVES_TO` held on a fresh
    /// resolution: each executable resolves to the destination package, by
    /// the provider's own records.
    Resolved {
        /// The executables checked, in order.
        executables: Vec<ExecutableName>,
        /// Whether the run-time `PATH`, home-redacted the same way, differs
        /// from the one the decision used (SG-10, SG2-N5).
        /// `pathDiffers` in `migrate.v2`, as documented.
        #[serde(rename = "pathDiffers")]
        path_differs: bool,
    },
    /// A mutating step dispatched under a [`MutationAllowance`] whose every
    /// command exited 0. Carried out, and **not thereby a success**: an exit
    /// status is never verification (`04-migration-and-safety.md`), so the
    /// `VERIFY_*` step after it judges.
    Performed {
        /// One per command, in order; every one exited 0.
        ends: Vec<CommandEnd>,
    },
    /// The step stopped the run.
    Halted {
        /// Why.
        reason: HaltReason,
        /// The reads made before it stopped, one per command that ran.
        evidence: Vec<ReadEvidence>,
        /// How each mutating command that was handed to the site before it
        /// stopped ended (D4). Empty for a read step and before any dispatch.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        ends: Vec<CommandEnd>,
    },
    /// The run stopped before this step.
    NotReached,
}

/// Why a step stopped the run. Command positions count from 0 in the step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "halt")]
pub enum HaltReason {
    /// The plan stops at a `MANUAL_REVIEW` step (INV-19), named here.
    ManualReview {
        /// The `MANUAL_REVIEW` step's index.
        step: u32,
    },
    /// A mutating step carrying a command: never handed to a runner.
    UnexecutedMutation,
    /// A step this build does not perform, on a run that carried out nothing
    /// else — so not a success of any kind.
    NotPerformedInThisBuild,
    /// The step's provider has no read site: it was not detected.
    SiteUnavailable {
        /// The command.
        command: usize,
    },
    /// The read site refused to build the command (program, prefix, argv).
    SiteRefused {
        /// The command.
        command: usize,
    },
    /// No invocation could be recorded at all.
    TransportFailed {
        /// The command.
        command: usize,
        /// The error the runner reported.
        error: ErrorId,
    },
    /// No expectation could be derived for the command.
    Expectation {
        /// The command.
        command: usize,
        /// Why.
        error: ExpectationError,
    },
    /// A read was judged and failed — including one that did not finish or
    /// was truncated.
    VerificationFailed {
        /// The command.
        command: usize,
        /// The check's failure.
        cause: FailureCause,
    },
    /// A verification command whose elevation is not `NONE` (INV-06). A read
    /// is never run elevated, and one the plan says needs elevation, or whose
    /// elevation nobody established, is not run at all: fail closed. The gate
    /// refuses the same plan first (`ELEVATION_REQUIRED`, `ELEVATION_UNKNOWN`).
    ElevationNotNone {
        /// The command.
        command: usize,
    },
    /// A destination check was observed not to hold (work order 16 part H). The
    /// source is kept.
    DestinationCheckFailed {
        /// Which check.
        check: DestinationCheck,
        /// The executable, for a check asked once per executable.
        #[serde(skip_serializing_if = "Option::is_none")]
        executable: Option<ExecutableName>,
        /// Why.
        cause: CheckFailure,
    },
    /// A check that cannot be shown to hold. Never a pass.
    Unevaluable {
        /// The check's kind, when one is to blame — the kind only: a check's
        /// own fields are plan text, and a halt reason is recorded.
        check: Option<CheckKind>,
        /// Why it cannot be evaluated.
        why: Unevaluable,
    },
    /// The records handed back do not match the plan (out of order, missing
    /// or extra). Fails closed.
    RecordsDoNotMatchPlan,
    /// A mutating command exited non-zero or did not finish. The machine may
    /// have changed: the step counts as dispatched.
    MutationFailed {
        /// The command.
        command: usize,
    },
    /// The mutation site refused the command. Counted as dispatched, failing
    /// toward a record (D4): the site was handed it.
    MutationRefused {
        /// The command.
        command: usize,
    },
    /// A mutating step carrying its own verification checks: this build
    /// judges a check only on a `VERIFY_*` step, and a check is never
    /// silently dropped (D3).
    MutatingStepCarriesVerification,
    /// A check made immediately before a mutating command did not hold, so
    /// that command was not handed to the site (D7). Commands before it may
    /// have run: their ends are on the disposition, and decide the dispatch.
    PreconditionFailed {
        /// The command that was not handed over.
        command: usize,
        /// Which check.
        why: Precondition,
    },
    /// `SNAPSHOT_BEFORE` could not be performed: the snapshot could not be
    /// published durably, or did not read back as the one that was written. The
    /// run changed nothing and records nothing (pass 08 slice 5, D1).
    SnapshotNotTaken,
    /// The fresh capture taken under the lock does not plan to the plan this
    /// run validated (D6). Nothing was dispatched.
    StateChanged {
        /// The first fact that moved.
        fact: StateFact,
    },
    /// A `RESOLVES_TO` did not hold: the executable resolves to something
    /// other than the destination package by the provider's own records (F.md
    /// Design §4) — the source still wins, another package, a system file, a
    /// prefix guess, or nothing at all.
    ResolutionMismatch {
        /// The executable.
        executable: ExecutableName,
        /// What resolves instead, as a kind.
        observed: ObservedWinner,
        /// Whether the run-time `PATH` differs from the decision's.
        /// `pathDiffers` in `migrate.v2`, as documented.
        #[serde(rename = "pathDiffers")]
        path_differs: bool,
    },
}

/// What a fresh resolution found instead of the destination package — a kind,
/// never a path, so a halt reason can be recorded without redaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ObservedWinner {
    /// Nothing on `PATH` answers the name.
    NotOnPath,
    /// A file of another provider.
    AnotherProvider,
    /// A file of the destination provider, but another package or none named.
    AnotherPackage,
    /// A provider file whose owner was decided by a path prefix.
    NotAuthoritative,
    /// A file no provider owns, or an owner that could not be determined.
    NotAProviderFile,
}

/// A check made before each mutating command (D7), by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Precondition {
    /// The step names no provider.
    NoProvider,
    /// The run lock is no longer the one this run took.
    LockLost,
    /// The provider's configuration could not be re-read, or the provider
    /// detected now is not the one the plan was built for.
    ConfigurationUnreadable,
    /// The provider's configuration, re-read, can change how it runs, or
    /// could not be shown not to (DP-027 (b)).
    ConfigurationDrift,
    /// The configuration token is for another provider.
    WrongProviderToken,
    /// The destination, read again with its `VERIFY_DESTINATION`'s own
    /// commands immediately before a removal command, did not certify: the
    /// package vanished or is no longer active, a read was truncated, failed
    /// or could not be judged, or a re-read command's elevation, re-derived
    /// from the command table, is not `NONE` (work order 16 part S, §6, D5).
    DestinationNotReverified,
    /// The configuration token was re-checked for another program than the
    /// command it is spent on names, or the step has no command to name one
    /// (work order 16 part E, SR 9).
    WrongProgramToken,
    /// A person's consent token does not cover the command it would be
    /// handed over with: another step, program or argv (work order 16 part
    /// E-3, security review L1).
    WrongConsentToken,
    /// A provider's own mutation lock was held at the sample taken immediately
    /// before this command (DP-030 (b)). It may be a grandchild of this run's
    /// own timed-out provider command, or an inherited descriptor (R-17 finding
    /// 3), so it implies no outside cause.
    ProviderLockHeld,
    /// The sample taken immediately before this command could not answer for
    /// a provider, or nothing looked: nothing was seen held, so it is not
    /// reported as held, and an unknown is never a "no".
    ProviderLocksNotDetermined,
    /// The source provider's inventory, read again immediately before a
    /// removal command, shows a package that depends on the one being removed
    /// (work order 16 part K, D9; INV-04).
    DependentsAppeared,
    /// The source provider's inventory could not be read again before a
    /// removal command, so its dependents were not shown absent (D9). An
    /// unknown is never a "no".
    DependentsUnreadable,
    /// A removal command was about to be handed over without the removal
    /// witness minted for that very command, or a witness was offered for a
    /// command that is not a removal (D6).
    RemovalNotCleared,
}

/// Why a sample of the providers' own locks does not clear a run to go on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderLockRefusal(ConcurrentProviderActivity);

impl ProviderLockRefusal {
    /// The precondition a mutating command halts on.
    #[must_use]
    pub fn precondition(&self) -> Precondition {
        if matches!(self.0, ConcurrentProviderActivity::Observed { .. }) {
            Precondition::ProviderLockHeld
        } else {
            Precondition::ProviderLocksNotDetermined
        }
    }

    /// What the sample said, for the run's report: provider ids and cause
    /// tokens, never a path.
    #[must_use]
    pub fn activity(&self) -> &ConcurrentProviderActivity {
        &self.0
    }

    /// The refusal before anything was changed: exit 7 for a lock seen held, 4
    /// for anything else. The detail is tokens only, because it lands inside a
    /// translated sentence.
    #[must_use]
    pub fn error(&self) -> DomainError {
        let causes = |undetermined: &BTreeMap<ProviderId, UndeterminedCause>| {
            undetermined
                .iter()
                .map(|(provider, cause)| format!("{provider}={}", cause.token()))
                .collect::<Vec<_>>()
        };
        match &self.0 {
            ConcurrentProviderActivity::Observed {
                providers,
                undetermined,
            } => {
                let mut detail: Vec<String> = providers.iter().map(ToString::to_string).collect();
                detail.extend(causes(undetermined));
                DomainError::new(ErrorId::ProviderLockHeld, detail.join(", "))
            }
            ConcurrentProviderActivity::NotDetermined { undetermined } => DomainError::new(
                ErrorId::ProviderLocksNotDetermined,
                causes(undetermined).join(", "),
            ),
            ConcurrentProviderActivity::NotChecked => {
                DomainError::new(ErrorId::ProviderLocksNotDetermined, "NOT_CHECKED")
            }
            ConcurrentProviderActivity::Unknowable => {
                DomainError::new(ErrorId::ProviderLocksNotDetermined, "UNKNOWABLE")
            }
            // `provider_locks_clear` never refuses this one, and a refusal has
            // no other constructor.
            ConcurrentProviderActivity::NoneObserved => {
                DomainError::new(ErrorId::Internal, "a clear lock sample was refused")
            }
        }
    }
}

/// The sample as it stands on `snapshot`'s machine: a provider that is
/// installed and did not answer is not shown quiet by its locks (G item 7).
/// Presence is as of that capture: a provider that broke after it is not seen,
/// which 04 declares, and re-detecting before each command would spawn for it.
#[must_use]
pub fn provider_lock_activity(
    sample: ConcurrentProviderActivity,
    snapshot: &Snapshot,
) -> ConcurrentProviderActivity {
    sample.with_broken_providers(
        snapshot
            .providers
            .iter()
            .filter(|(_, provider)| {
                matches!(provider.detection.presence, ProviderPresence::Broken { .. })
            })
            .map(|(id, _)| id.clone()),
    )
}

/// Whether a sample clears a run to go on: only `NoneObserved` does, over every
/// provider (DP-030 (b); G item 7). Everything else refuses, and an answer that
/// never looked is not one that saw nothing.
///
/// # Errors
/// The refusal, which says what to report before anything was changed and what
/// to halt on after.
pub fn provider_locks_clear(
    sample: ConcurrentProviderActivity,
    snapshot: &Snapshot,
) -> Result<(), ProviderLockRefusal> {
    match provider_lock_activity(sample, snapshot) {
        ConcurrentProviderActivity::NoneObserved => Ok(()),
        other => Err(ProviderLockRefusal(other)),
    }
}

/// Which fact moved between the capture a plan was built from and the one
/// taken under the lock (D6) — an identifier, never plan text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StateFact {
    /// A provider's presence or health.
    ProviderState,
    /// A provider's prefix or executable.
    ProviderLocation,
    /// A provider's capabilities, elevation included.
    ProviderCapability,
    /// The source package's presence or version.
    SourcePackage,
    /// The destination package's presence.
    DestinationPackage,
    /// A package that depends on the source package (INV-04).
    ReverseDependency,
    /// The package's classification, a service included (INV-19).
    Classification,
    /// The plans differ and no fact above explains it.
    PlanDiffers,
}

/// A verification check's kind, without the plan text some checks carry
/// (executables, a probe's flag), so a halt reason can be recorded and shown
/// without redaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CheckKind {
    /// `PROVIDER_REPORTS_ACTIVE`.
    ProviderReportsActive,
    /// `PROVIDER_INTEGRITY_CHECK`.
    ProviderIntegrityCheck,
    /// `EXECUTABLES_OWNED_BY_DESTINATION`.
    ExecutablesOwnedByDestination,
    /// `LIVENESS_PROBE`.
    LivenessProbe,
    /// `LIVENESS_PROBE_SKIPPED`.
    LivenessProbeSkipped,
    /// `NO_CROSS_PROVIDER_LINKAGE`.
    NoCrossProviderLinkage,
    /// `PACKAGE_ABSENT`.
    PackageAbsent,
    /// `PACKAGE_NEWLY_PRESENT`.
    PackageNewlyPresent,
    /// `RESOLVES_TO`.
    ResolvesTo,
    /// A check this build does not recognise.
    Unknown,
}

impl From<&VerificationCheck> for CheckKind {
    fn from(check: &VerificationCheck) -> Self {
        match check {
            VerificationCheck::ProviderReportsActive => Self::ProviderReportsActive,
            VerificationCheck::ProviderIntegrityCheck => Self::ProviderIntegrityCheck,
            VerificationCheck::ExecutablesOwnedByDestination { .. } => {
                Self::ExecutablesOwnedByDestination
            }
            VerificationCheck::LivenessProbe { .. } => Self::LivenessProbe,
            VerificationCheck::LivenessProbeSkipped { .. } => Self::LivenessProbeSkipped,
            VerificationCheck::NoCrossProviderLinkage => Self::NoCrossProviderLinkage,
            VerificationCheck::PackageAbsent => Self::PackageAbsent,
            VerificationCheck::PackageNewlyPresent => Self::PackageNewlyPresent,
            VerificationCheck::ResolvesTo { .. } => Self::ResolvesTo,
            VerificationCheck::Unknown => Self::Unknown,
        }
    }
}

/// Why a check, or a step, cannot be evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Unevaluable {
    /// The step kind has no evaluation in this build (`VERIFY_RESOLUTION`).
    NoEvaluationForStepKind,
    /// A verification step with no command to read.
    NoCommand,
    /// A verification step with no check to read it against.
    NoCheck,
    /// A check this build cannot evaluate on this step kind.
    CheckHasNoEvaluation,
    /// No command whose read passed answers this check.
    NoPassingRead,
    /// Fewer reads came back than the step has commands.
    MissingRead,
    /// `PACKAGE_NEWLY_PRESENT`, but the snapshot before the run cannot say
    /// whether the destination package was absent then.
    PresenceBeforeUnknown,
    /// `PACKAGE_NEWLY_PRESENT`, but the destination package was already
    /// present before the run: presence now proves nothing happened.
    PresentBeforeTheRun,
    /// `RESOLVES_TO`, but nothing searched `PATH` for the executable: a
    /// replayed run, a run from a snapshot file, a site that could not ask,
    /// or a hit no provider answers about (INV-15). Never a pass.
    ResolutionNotObserved,
    /// `RESOLVES_TO`, but where the winner stands on the run-time `PATH` is
    /// not established: a relative or empty entry comes before it, or no entry
    /// equals its directory (SR-4, SR-5).
    WinnerIndexUnknown,
    /// `PROVIDER_REPORTS_ACTIVE` on a step that does not also carry
    /// `PACKAGE_NEWLY_PRESENT`, while the snapshot before the run shows the
    /// destination did not already hold the package: "active" is read from a
    /// whole inventory and does not prove this run installed it (04, check 1;
    /// SE-107). Only a consolidation — the package already held — is guarded
    /// by "active" alone.
    ActiveAloneAfterAnInstall,
    /// A `VERIFY_DESTINATION` handed to [`judge_step`]: it is certified only by
    /// [`certify_destination`], after a configuration re-check (SE-107 C1).
    NotCertifiedHere,
    /// A `VERIFY_DESTINATION` that does not carry the whole of DP-051's
    /// contract. The gate refuses the same plan first.
    ContractIncomplete,
    /// The destination site's answers are not the ones
    /// [`next_destination_question`] asked for: out of order, missing or extra.
    AnswersDoNotMatchQuestions,
}

/// One step's record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRecord {
    /// The step's index, as the plan numbers it.
    pub index: u32,
    /// The step's kind.
    pub kind: StepKind,
    /// What became of it.
    pub disposition: Disposition,
}

/// What the loop does with a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Run the step's commands through its provider's read site, and judge them
    /// with [`judge_step`]. Never answered for a `VERIFY_DESTINATION`.
    Dispatch,
    /// A `VERIFY_RESOLUTION` whose every check is `RESOLVES_TO`: resolve each
    /// executable afresh through the resolution site and judge the answers
    /// with [`judge_resolution`]. No command, no provider read, no spec.
    Resolve,
    /// A `VERIFY_DESTINATION`: re-read the destination provider's
    /// configuration, re-check it (`recheck_provider_configuration`), run the
    /// step's commands through its read site, and judge them with
    /// [`certify_destination`] and the re-check's token (SE-107 C1). A re-read
    /// that fails halts `PRECONDITION_FAILED` / `CONFIGURATION_UNREADABLE`, a
    /// re-check that fails `CONFIGURATION_DRIFT`, and nothing is read.
    Certify,
    /// Hand the step's commands to the mutation site, one at a time, each
    /// behind the lock check and the configuration re-check (D7). Answered
    /// only under a [`MutationAllowance`].
    ///
    /// `reverify` is `Some` for `REMOVE_SOURCE` only ([`reverify_for`]): then
    /// **before each command**, the destination's configuration is re-read and
    /// re-checked, the destination is read again with the named
    /// `VERIFY_DESTINATION`'s own commands, and [`destination_still_verified`]
    /// must answer `Ok` — before the lock check and the source's configuration
    /// re-check, so those two cheap confirmations are the freshest facts at
    /// dispatch (M1).
    DispatchMutating {
        /// The destination re-read a removal needs, when it is one.
        reverify: Option<Reverify>,
    },
    /// Write the snapshot of the capture taken under the lock (`SNAPSHOT_BEFORE`,
    /// D1). Answered only under a [`MutationAllowance`].
    TakeSnapshot,
    /// Record the run (`RECORD_HISTORY`, D2/D3): the step is recorded pending;
    /// the one write of the record and its read-back follow the loop. Answered
    /// only under a [`MutationAllowance`].
    RecordHistory,
    /// Record this and go on without running anything.
    PassOver(Disposition),
    /// Record this as the step's halt and stop.
    Halt(HaltReason),
}

/// The destination re-read that precedes each `REMOVE_SOURCE` command.
///
/// Opaque: [`reverify_for`] is its only constructor, so which step is re-read
/// and toward which provider is the application's decision, never the shell's
/// (V4, L5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reverify {
    removal_position: usize,
    verify_position: usize,
    provider: ProviderId,
}

impl Reverify {
    /// The position (from 0) of the `VERIFY_DESTINATION` whose own commands are
    /// read again.
    #[must_use]
    pub fn verify_position(&self) -> usize {
        self.verify_position
    }

    /// The provider read: the plan's destination.
    #[must_use]
    pub fn provider(&self) -> &ProviderId {
        &self.provider
    }
}

/// The destination re-read the step at `position` needs before each of its
/// commands is dispatched: `Some` for a `REMOVE_SOURCE` with a
/// `VERIFY_DESTINATION` before it, naming that step and `plan.destination`;
/// `None` for every other step, `ADD_DESTINATION` included.
#[must_use]
pub fn reverify_for(plan: &MigrationPlan, position: usize) -> Option<Reverify> {
    let step = plan.steps.get(position)?;
    if step.kind != StepKind::RemoveSource {
        return None;
    }
    Some(Reverify {
        removal_position: position,
        verify_position: guarding_verify(plan, position)?,
        provider: plan.destination.clone(),
    })
}

/// The `VERIFY_DESTINATION` that guards the step at `position`: the nearest
/// one before it (INV-01). The one function both the re-read before a removal
/// and the record a removal is checked against use, so the step read again
/// and the step whose record is checked cannot differ (work order 16 part K,
/// D6, SR-I1).
#[must_use]
pub fn guarding_verify(plan: &MigrationPlan, position: usize) -> Option<usize> {
    plan.steps
        .get(..position)?
        .iter()
        .rposition(|s| s.kind == StepKind::VerifyDestination)
}

/// One mutating command's end, as the shell obtained it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutationResult {
    /// The process ran, to this end.
    Ended(CommandEnd),
    /// The mutation site refused the command.
    Refused,
    /// No invocation could be recorded.
    TransportFailed(ErrorId),
    /// A check before the command did not hold; it was not handed over.
    PreconditionFailed(Precondition),
}

/// One command's read, as the shell obtained it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepRead<'a> {
    /// The process ran (to whatever end) and this is what came out.
    Output(ReadOutput<'a>),
    /// No read site for the step's provider.
    SiteUnavailable,
    /// The read site refused the command.
    SiteRefused,
    /// No invocation could be recorded.
    TransportFailed(ErrorId),
}

/// What the destination site is asked next about a `VERIFY_DESTINATION`. The
/// shell may ask only what this hands it, so "a probe after a `Fails`" is a
/// decision here and not a sequencing accident there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Whether the placed entry of `executable` is the destination package's.
    Owned {
        /// The executable.
        executable: ExecutableName,
    },
    /// `PROVIDER_INTEGRITY_CHECK`.
    Integrity,
    /// `NO_CROSS_PROVIDER_LINKAGE`.
    Linkage,
    /// `LIVENESS_PROBE`: run this leaf with this curated argv.
    Probe {
        /// The executable, whose ownership answered `Holds`.
        leaf: ExecutableName,
        /// The curated argv, from the plan the gate compared with the table.
        argv: Vec<String>,
    },
    /// Nothing more is asked.
    Done,
}

/// A question and what the site answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationAnswer {
    /// What was asked.
    pub question: Question,
    /// What came back.
    pub answer: CheckAnswer,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "outcome")]
pub enum RunOutcome {
    /// Every step was carried out and every check passed.
    Completed,
    /// Every step the rule leaves was carried out, no check failed, and some
    /// could not be told, so the source was not removed. A kind of partial
    /// success (06), exit 3; **never success** in history (04).
    CompletedWithUnchecked {
        /// What could not be told.
        unchecked: Vec<UncheckedEntry>,
        /// Whether a removal was passed over because of it.
        #[serde(rename = "sourceKept")]
        source_kept: bool,
    },
    /// The execution gate refused the plan; nothing ran. The refusals
    /// themselves quote plan text, so they are rendered by the caller with
    /// the home redacted, never carried here ([`refused`]).
    Refused {
        /// How many refusals the gate reported.
        refusals: usize,
    },
    /// The run stopped, having carried out nothing.
    Halted {
        /// The step it stopped at (0 for the run as a whole).
        step: u32,
        /// Why.
        reason: HaltReason,
    },
    /// Some steps were carried out and some were not (INV-03): never success.
    ///
    /// **Not a partial migration in this build.** No run here dispatches a
    /// mutating step, so a partial success is a verification that passed
    /// beside one that did not, or a skipped bracket; history records it as
    /// `NO_CHANGE`, never as a migration left half done (SE-020; `plan.v2.md`
    /// obligation 12; `macportsbrew_domain::RunStatus`).
    PartialSuccess {
        /// The step that stopped the run, or else the first step that was
        /// not carried out.
        step: u32,
        /// Why that step was not carried out.
        reason: HaltReason,
        /// What a `VERIFY_DESTINATION` could not tell before the run stopped.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        unchecked: Vec<UncheckedEntry>,
    },
}

impl RunOutcome {
    /// The exit code: 0 completed, 3 partial success, 4 for a gate refusal
    /// (as `GateReport::exit_code`), and for a halt the code of its error.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Completed => 0,
            Self::Refused { .. } => ErrorId::SafetyBlocked.exit_code(),
            Self::Halted { reason, .. } => reason.error_id().exit_code(),
            Self::PartialSuccess { .. } | Self::CompletedWithUnchecked { .. } => {
                PARTIAL_SUCCESS_EXIT_CODE
            }
        }
    }
}

impl HaltReason {
    /// The error a halt reports. A step this build cannot perform is a safety
    /// block, like the gate's refusal of it — one code, for the reason
    /// `GateReport::exit_code` gives; a check that cannot be shown to hold is
    /// unverifiable; a transport failure keeps the runner's own error.
    #[must_use]
    pub fn error_id(&self) -> ErrorId {
        match self {
            Self::ManualReview { .. }
            | Self::UnexecutedMutation
            | Self::NotPerformedInThisBuild
            | Self::SiteUnavailable { .. }
            | Self::SiteRefused { .. }
            | Self::ElevationNotNone { .. }
            | Self::VerificationFailed { .. }
            | Self::MutationFailed { .. }
            | Self::MutationRefused { .. }
            | Self::MutatingStepCarriesVerification
            | Self::SnapshotNotTaken
            | Self::StateChanged { .. }
            | Self::DestinationCheckFailed { .. }
            | Self::ResolutionMismatch { .. } => ErrorId::SafetyBlocked,
            Self::PreconditionFailed { why, .. } => match why {
                Precondition::ProviderLockHeld => ErrorId::ProviderLockHeld,
                Precondition::ProviderLocksNotDetermined => ErrorId::ProviderLocksNotDetermined,
                Precondition::NoProvider
                | Precondition::LockLost
                | Precondition::ConfigurationUnreadable
                | Precondition::ConfigurationDrift
                | Precondition::WrongProviderToken
                | Precondition::DestinationNotReverified
                | Precondition::WrongProgramToken
                | Precondition::WrongConsentToken
                | Precondition::DependentsAppeared
                | Precondition::DependentsUnreadable
                | Precondition::RemovalNotCleared => ErrorId::SafetyBlocked,
            },
            Self::Expectation { .. } | Self::Unevaluable { .. } => ErrorId::SafetyUnverifiable,
            Self::TransportFailed { error, .. } => *error,
            Self::RecordsDoNotMatchPlan => ErrorId::Internal,
        }
    }
}

/// The run outcome of a plan the execution gate refused, or `None` when the
/// gate passed it: the one place a refusal becomes an outcome.
#[must_use]
pub fn refused(report: &GateReport) -> Option<RunOutcome> {
    if report.may_execute() {
        None
    } else {
        Some(RunOutcome::Refused {
            refusals: report.refusals().len(),
        })
    }
}

/// A plan together with the snapshot it was planned from.
///
/// **The fields are private and only the planner constructs one**
/// (`planner::plan_run`), so the snapshot a run judges `PACKAGE_NEWLY_PRESENT`
/// against is the one the plan was built from, never one a caller supplies
/// beside it (security review of S5, M2). The plan may be narrowed for a test
/// through [`PlannedRun::map_plan`] — the gate judges whatever plan results —
/// but the snapshot cannot be replaced, and the method exists only in test
/// builds.
#[derive(Clone, Debug)]
pub struct PlannedRun {
    plan: MigrationPlan,
    before: Snapshot,
}

impl PlannedRun {
    /// Pairs a plan with the snapshot it was planned from. Crate-private:
    /// the planner is the only caller.
    pub(crate) fn new(plan: MigrationPlan, before: Snapshot) -> Self {
        Self { plan, before }
    }

    /// The plan.
    #[must_use]
    pub fn plan(&self) -> &MigrationPlan {
        &self.plan
    }

    /// The snapshot the plan was built from.
    #[must_use]
    pub fn before(&self) -> &Snapshot {
        &self.before
    }

    /// The same run with its plan changed by `edit`; the snapshot is kept.
    ///
    /// **Test builds only** (and the non-default `test-support` feature, which
    /// only the command-line crate's tests enable): in the shipped build the
    /// snapshot can be paired with no plan but the one the planner built from
    /// it. A word scan keeps every use of it out of product source.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn map_plan(mut self, edit: impl FnOnce(&mut MigrationPlan)) -> Self {
        edit(&mut self.plan);
        self
    }
}

/// What the loop does with the step at `position` (from 0) of `plan`, given
/// the records of the steps before it.
///
/// Pure, and the only source of [`Action::Dispatch`]. Fails closed: records
/// that are not exactly one per earlier step, or that already hold a halt,
/// halt the run.
#[must_use]
pub fn next_action(plan: &MigrationPlan, position: usize, records: &[StepRecord]) -> Action {
    next_action_guarded(plan, position, records, None)
}

/// [`next_action`], and under a [`MutationAllowance`] the one source of
/// [`Action::DispatchMutating`] (D3). Without one it answers exactly as
/// [`next_action`] always has.
///
/// With one, a mutating step is dispatched only when **all** hold: it is
/// `ADD_DESTINATION` or `REMOVE_SOURCE`; it carries commands, each targeting a
/// provider; it carries no verification of its own; every command's
/// elevation, re-derived from the command table and never read from the
/// plan's field (obligation 9), is `NONE` and the plan's field agrees; and,
/// for `REMOVE_SOURCE`, the `VERIFY_DESTINATION` before it was recorded
/// verified (INV-01). `SET_PRIMARY` is a self-invocation of a layer that does
/// not exist and `CLEANUP_REVIEW` is a review: neither is ever dispatched.
#[must_use]
pub fn next_action_with(
    run: &PlannedRun,
    position: usize,
    records: &[StepRecord],
    allowance: Option<&MutationAllowance>,
) -> Action {
    let kind = package_kind_in(run.plan(), run.before());
    next_action_guarded(run.plan(), position, records, allowance.map(|a| (a, kind)))
}

/// The one implementation behind [`next_action`] and [`next_action_with`].
fn next_action_guarded(
    plan: &MigrationPlan,
    position: usize,
    records: &[StepRecord],
    allowance: Option<(&MutationAllowance, PackageKind)>,
) -> Action {
    let in_step = records.len() == position
        && records
            .iter()
            .zip(&plan.steps)
            .all(|(r, s)| r.index == s.index && r.kind == s.kind)
        && !records.iter().any(|r| {
            matches!(
                r.disposition,
                Disposition::Halted { .. } | Disposition::NotReached
            )
        });
    let Some(step) = plan.steps.get(position).filter(|_| in_step) else {
        return Action::Halt(HaltReason::RecordsDoNotMatchPlan);
    };
    // INV-19, over the whole plan, before anything about this step.
    if let Some(review) = plan.steps.iter().find(|s| s.kind == StepKind::ManualReview) {
        return Action::Halt(HaltReason::ManualReview { step: review.index });
    }
    // The dispatch guard: before every other question about the step.
    if step.kind.is_mutating() {
        return match allowance {
            None => guard(step),
            Some((_, kind)) => mutating_action(plan, position, records, kind),
        };
    }
    match step.kind {
        StepKind::SnapshotBefore if allowance.is_some() => Action::TakeSnapshot,
        StepKind::RecordHistory if allowance.is_some() => Action::RecordHistory,
        StepKind::SnapshotBefore | StepKind::RecordHistory => {
            Action::PassOver(Disposition::NotPerformedInThisBuild)
        }
        // Answered by a fresh resolution, and only in the one shape the gate
        // exempts (SG-6): no command, at least one check, every one
        // `RESOLVES_TO`. Anything else has no evaluation in this build.
        StepKind::VerifyResolution if is_resolution_step(step) => Action::Resolve,
        StepKind::VerifyResolution => Action::Halt(HaltReason::Unevaluable {
            check: None,
            why: Unevaluable::NoEvaluationForStepKind,
        }),
        // The source was kept, so there is no removal to verify (PACKAGE_ABSENT
        // would fail on a source still there).
        StepKind::VerifyRemoval if source_kept_before(plan, position, records) => {
            Action::PassOver(Disposition::SourceKeptUnchecked)
        }
        StepKind::VerifyDestination | StepKind::VerifyRemoval => {
            if step.commands.is_empty() {
                return Action::Halt(unevaluable(None, Unevaluable::NoCommand));
            }
            if step.verification.is_empty() {
                return Action::Halt(unevaluable(None, Unevaluable::NoCheck));
            }
            if let Some(check) = step
                .verification
                .iter()
                .find(|c| !evaluable_in_this_build(step.kind, c))
            {
                return Action::Halt(unevaluable(Some(check), Unevaluable::CheckHasNoEvaluation));
            }
            // INV-06: a read runs unelevated or not at all.
            if let Some(command) = step
                .commands
                .iter()
                .position(|c| c.elevation != Elevation::None)
            {
                return Action::Halt(HaltReason::ElevationNotNone { command });
            }
            if step.kind == StepKind::VerifyDestination {
                Action::Certify
            } else {
                Action::Dispatch
            }
        }
        // Handled by the guard above; listed so a new kind must be placed.
        StepKind::AddDestination
        | StepKind::SetPrimary
        | StepKind::WriteShim
        | StepKind::WritePathBlock
        | StepKind::RemoveSource
        | StepKind::CleanupReview => guard(step),
        StepKind::ManualReview => Action::Halt(HaltReason::ManualReview { step: step.index }),
    }
}

/// What a mutating step gets under an allowance (D3). Every refusal here is a
/// halt or a pass-over; nothing below answers a dispatch unless every
/// condition held.
fn mutating_action(
    plan: &MigrationPlan,
    position: usize,
    records: &[StepRecord],
    kind: PackageKind,
) -> Action {
    let step = &plan.steps[position];
    let operation = match step.kind {
        StepKind::AddDestination => "add",
        StepKind::RemoveSource => "remove",
        StepKind::CleanupReview if source_kept_before(plan, position, records) => {
            return Action::PassOver(Disposition::SourceKeptUnchecked);
        }
        // Never dispatched in this slice: primary selection, a layer-4 write
        // (the writer lands in I-6), and a review.
        StepKind::SetPrimary
        | StepKind::WriteShim
        | StepKind::WritePathBlock
        | StepKind::CleanupReview => {
            return guard(step);
        }
        _ => return Action::Halt(HaltReason::RecordsDoNotMatchPlan),
    };
    if step.commands.is_empty() {
        return Action::PassOver(Disposition::NotDispatchedMutating);
    }
    if !step.verification.is_empty() {
        return Action::Halt(HaltReason::MutatingStepCarriesVerification);
    }
    // 04: a snapshot is taken before the first mutating step. Structural, so
    // it holds by construction and not only because the loop stops at a halt.
    if !snapshot_taken_before(plan, position, records) {
        return Action::Halt(HaltReason::UnexecutedMutation);
    }
    let answered = (step.kind == StepKind::RemoveSource)
        .then(|| destination_record_before(plan, position, records));
    if matches!(answered, Some(DestinationRecord::Neither)) {
        return Action::Halt(HaltReason::UnexecutedMutation);
    }
    // And the resolution that justifies the removal held, when the plan checks
    // one (F.md Design §4; security review of F-3, M-1). Before the pass-over,
    // so a resolution that did not hold still halts.
    if step.kind == StepKind::RemoveSource && !resolution_held_before(plan, position, records) {
        return Action::Halt(HaltReason::UnexecutedMutation);
    }
    // Unchecked is never enough to remove (DP-051; INV-01): a positive match,
    // and the only way past here without a `Verified` record.
    if matches!(answered, Some(DestinationRecord::WithUnchecked)) {
        return Action::PassOver(Disposition::SourceKeptUnchecked);
    }
    let table = provider_commands::load().unwrap_or_default();
    let entry = step.provider.as_ref().and_then(|p| table.get(p.as_str()));
    for (command, c) in step.commands.iter().enumerate() {
        if c.target != CommandTarget::Provider {
            return Action::Halt(HaltReason::UnexecutedMutation);
        }
        // Re-derived, never read from the plan; a mutating operation is
        // never relaxed by a capability, so no snapshot is consulted.
        let derived = elevation_for(entry, operation, kind, None);
        if derived != Elevation::None || c.elevation != Elevation::None {
            return Action::Halt(HaltReason::ElevationNotNone { command });
        }
    }
    dispatch_for(plan, position)
}

/// The dispatch of the mutating step at `position`, with its destination
/// re-read: a `REMOVE_SOURCE` for which [`reverify_for`] names no
/// `VERIFY_DESTINATION` halts rather than being dispatched without a re-read.
/// Defence in depth: [`destination_verified_before`] already requires that
/// step, so no plan reaches the halt today (spec-guardian, review of S-1).
fn dispatch_for(plan: &MigrationPlan, position: usize) -> Action {
    let reverify = reverify_for(plan, position);
    let removal = plan
        .steps
        .get(position)
        .is_some_and(|s| s.kind == StepKind::RemoveSource);
    if removal && reverify.is_none() {
        return Action::Halt(HaltReason::UnexecutedMutation);
    }
    Action::DispatchMutating { reverify }
}

/// Whether the `SNAPSHOT_BEFORE` before the step at `position` was recorded
/// taken (04, "Rollback and snapshots"). A missing, halted or passed-over
/// record is a no.
fn snapshot_taken_before(plan: &MigrationPlan, position: usize, records: &[StepRecord]) -> bool {
    plan.steps[..position]
        .iter()
        .position(|s| s.kind == StepKind::SnapshotBefore)
        .and_then(|at| records.get(at))
        .is_some_and(|r| {
            r.kind == StepKind::SnapshotBefore
                && matches!(r.disposition, Disposition::SnapshotTaken)
        })
}

/// What the `VERIFY_DESTINATION` guarding a removal was recorded as.
enum DestinationRecord {
    /// `Verified`: all four checks hold (INV-01).
    Verified,
    /// `VerifiedWithUnchecked`: no check failed and some could not be told.
    WithUnchecked,
    /// Anything else, a missing record included.
    Neither,
}

/// What the `VERIFY_DESTINATION` that guards the step at `position` was
/// recorded as: it must come before. A missing, halted or passed-over record is
/// [`DestinationRecord::Neither`].
fn destination_record_before(
    plan: &MigrationPlan,
    position: usize,
    records: &[StepRecord],
) -> DestinationRecord {
    let record = guarding_verify(plan, position)
        .and_then(|at| records.get(at))
        .filter(|r| r.kind == StepKind::VerifyDestination);
    match record.map(|r| &r.disposition) {
        Some(Disposition::Verified { .. }) => DestinationRecord::Verified,
        Some(Disposition::VerifiedWithUnchecked { .. }) => DestinationRecord::WithUnchecked,
        Some(
            Disposition::SourceKeptUnchecked
            | Disposition::NotPerformedInThisBuild
            | Disposition::SnapshotTaken
            | Disposition::RecordPendingReadBack
            | Disposition::NotDispatchedMutating
            | Disposition::NothingToChange
            | Disposition::Resolved { .. }
            | Disposition::Performed { .. }
            | Disposition::Halted { .. }
            | Disposition::NotReached,
        )
        | None => DestinationRecord::Neither,
    }
}

/// Whether the removal before the step at `position` was passed over because
/// the destination could not be fully told: the nearest `REMOVE_SOURCE` before
/// it, positively. Anything else is a no, and the step is judged as ever.
fn source_kept_before(plan: &MigrationPlan, position: usize, records: &[StepRecord]) -> bool {
    plan.steps[..position]
        .iter()
        .rposition(|s| s.kind == StepKind::RemoveSource)
        .and_then(|at| records.get(at))
        .is_some_and(|r| {
            r.kind == StepKind::RemoveSource
                && matches!(r.disposition, Disposition::SourceKeptUnchecked)
        })
}

/// Whether every `VERIFY_RESOLUTION` before the step at `position` was
/// recorded `RESOLVED`. A plan with none before it answers yes: whether it must
/// carry one is the gate's and `check_ordering`'s question.
fn resolution_held_before(plan: &MigrationPlan, position: usize, records: &[StepRecord]) -> bool {
    plan.steps[..position]
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == StepKind::VerifyResolution)
        .all(|(at, _)| {
            records.get(at).is_some_and(|r| {
                r.kind == StepKind::VerifyResolution
                    && matches!(r.disposition, Disposition::Resolved { .. })
            })
        })
}

/// What the ends of a dispatched mutating step's commands amount to (D4).
///
/// `results` are in command order, ending early only where a command did not
/// exit 0. Every command exited 0 → [`Disposition::Performed`]. Anything else
/// halts, carrying the ends of every command handed to the site — so a step
/// stopped on its second command still records the first (H3).
#[must_use]
pub fn judge_mutation(
    plan: &MigrationPlan,
    position: usize,
    results: &[MutationResult],
) -> Disposition {
    let mut ends = Vec::new();
    let halted = |reason, ends| Disposition::Halted {
        reason,
        evidence: Vec::new(),
        ends,
    };
    let Some(step) = plan.steps.get(position) else {
        return halted(HaltReason::RecordsDoNotMatchPlan, ends);
    };
    for (command, result) in results.iter().enumerate() {
        match *result {
            MutationResult::Ended(end) => {
                ends.push(end);
                if !end.exited_zero() {
                    return halted(HaltReason::MutationFailed { command }, ends);
                }
            }
            MutationResult::Refused => {
                return halted(HaltReason::MutationRefused { command }, ends)
            }
            MutationResult::TransportFailed(error) => {
                return halted(HaltReason::TransportFailed { command, error }, ends)
            }
            MutationResult::PreconditionFailed(why) => {
                return halted(HaltReason::PreconditionFailed { command, why }, ends)
            }
        }
    }
    if results.len() != step.commands.len() || ends.is_empty() {
        return halted(unevaluable(None, Unevaluable::MissingRead), ends);
    }
    Disposition::Performed { ends }
}

/// The dispatch guard's answer for a mutating step: never a dispatch. A
/// command halts; a command-less `SET_PRIMARY` whose decision leaves nothing
/// to change is done ([`Disposition::NothingToChange`]); any other
/// command-less step is passed over, undone.
fn guard(step: &macportsbrew_domain::MigrationStep) -> Action {
    if !step.commands.is_empty() {
        return Action::Halt(HaltReason::UnexecutedMutation);
    }
    let nothing_to_change = step.kind == StepKind::SetPrimary
        && step
            .primary
            .as_ref()
            .is_some_and(PrimaryDecision::completes_without_dispatch);
    if nothing_to_change {
        Action::PassOver(Disposition::NothingToChange)
    } else {
        Action::PassOver(Disposition::NotDispatchedMutating)
    }
}

/// The shape [`Action::Resolve`] is answered for, the gate's one exemption
/// from `VERIFICATION_ASSERTS_NOTHING` (SG-6).
fn is_resolution_step(step: &macportsbrew_domain::MigrationStep) -> bool {
    step.kind == StepKind::VerifyResolution
        && step.commands.is_empty()
        && !step.verification.is_empty()
        && step
            .verification
            .iter()
            .all(|c| matches!(c, VerificationCheck::ResolvesTo { .. }))
}

/// Judges the `VERIFY_RESOLUTION` at `position` from fresh resolutions, one
/// per check in order, and the run-time `PATH` home-redacted the same way as
/// the decision's (SG2-N5).
///
/// Passes only when every executable resolves to a file the step's provider
/// owns as the step's package, **by its own records** (`authoritative`), at an
/// established `PATH` index (SR-3, SR-4). An unobserved resolution — replay, a
/// snapshot file — is [`Unevaluable::ResolutionNotObserved`], never a pass
/// (INV-15). A run-time `PATH` other than the decision's is stated on the
/// disposition, whichever way it ends (SG-10).
#[must_use]
pub fn judge_resolution(
    run: &PlannedRun,
    position: usize,
    observed: &[macportsbrew_domain::ResolutionState],
    runtime_path: &[String],
) -> Disposition {
    use macportsbrew_domain::{ExecutableOwner, ResolutionState};
    let halted = |reason| Disposition::Halted {
        reason,
        evidence: Vec::new(),
        ends: Vec::new(),
    };
    let plan = run.plan();
    let Some(step) = plan.steps.get(position).filter(|s| is_resolution_step(s)) else {
        return halted(HaltReason::RecordsDoNotMatchPlan);
    };
    if observed.len() != step.verification.len() {
        return halted(unevaluable(None, Unevaluable::MissingRead));
    }
    let path_used = plan
        .steps
        .iter()
        .find(|s| s.kind == StepKind::SetPrimary)
        .and_then(|s| s.primary.as_ref())
        .and_then(|d| match d {
            PrimaryDecision::NothingToChange { path_used, .. }
            | PrimaryDecision::ShimPlanned { path_used, .. }
            | PrimaryDecision::Refused { path_used, .. } => Some(path_used.as_slice()),
            PrimaryDecision::NoExecutables | PrimaryDecision::Unknown => None,
        });
    let path_differs = path_used != Some(runtime_path);
    let mut executables = Vec::new();
    for (check, state) in step.verification.iter().zip(observed) {
        let VerificationCheck::ResolvesTo {
            executable,
            provider,
            package,
        } = check
        else {
            return halted(unevaluable(Some(check), Unevaluable::CheckHasNoEvaluation));
        };
        let mismatch = |observed| {
            halted(HaltReason::ResolutionMismatch {
                executable: executable.clone(),
                observed,
                path_differs,
            })
        };
        let (resolution, path_index) = match state {
            ResolutionState::NotObserved => {
                return halted(unevaluable(Some(check), Unevaluable::ResolutionNotObserved));
            }
            ResolutionState::NotOnPath => return mismatch(ObservedWinner::NotOnPath),
            ResolutionState::Found {
                resolution,
                path_index,
            } => (resolution, path_index),
        };
        if path_index.is_none() {
            return halted(unevaluable(Some(check), Unevaluable::WinnerIndexUnknown));
        }
        match &resolution.owner {
            ExecutableOwner::Provider {
                provider: owning_provider,
                package: owning_package,
            } if owning_provider == provider => {
                if owning_package.as_deref() != Some(package.as_str()) {
                    return mismatch(ObservedWinner::AnotherPackage);
                }
                if !resolution.authoritative {
                    return mismatch(ObservedWinner::NotAuthoritative);
                }
            }
            ExecutableOwner::Provider { .. } => {
                return mismatch(if resolution.authoritative {
                    ObservedWinner::AnotherProvider
                } else {
                    ObservedWinner::NotAuthoritative
                });
            }
            ExecutableOwner::System
            | ExecutableOwner::External
            | ExecutableOwner::MacportsbrewShim
            | ExecutableOwner::Unknown => return mismatch(ObservedWinner::NotAProviderFile),
        }
        executables.push(executable.clone());
    }
    Disposition::Resolved {
        executables,
        path_differs,
    }
}

fn unevaluable(check: Option<&VerificationCheck>, why: Unevaluable) -> HaltReason {
    HaltReason::Unevaluable {
        check: check.map(CheckKind::from),
        why,
    }
}

/// What the reads of the step at `position` of `run`'s plan established,
/// judged against the snapshot that plan was built from. `reads` are the
/// step's commands' reads in order, ending early only where a read could not
/// be obtained.
///
/// **Never certifies a `VERIFY_DESTINATION`**: for one it answers
/// [`Unevaluable::NotCertifiedHere`] before looking at the reads, so reads that
/// would pass do not change it. [`certify_destination`] is that step's only
/// path to `Verified` (SE-107 C1).
#[must_use]
pub fn judge_step(run: &PlannedRun, position: usize, reads: &[StepRead<'_>]) -> Disposition {
    match run.plan().steps.get(position).map(|s| s.kind) {
        Some(StepKind::VerifyDestination) => Disposition::Halted {
            reason: unevaluable(None, Unevaluable::NotCertifiedHere),
            evidence: Vec::new(),
            ends: Vec::new(),
        },
        _ => judge_reads(run, position, reads),
    }
}

/// Certifies the `VERIFY_DESTINATION` at `position` from its reads and its
/// checks' answers, which the shell obtained **after** re-reading and re-checking
/// the destination provider's configuration: `checked` is that re-check's token,
/// taken by value so one re-check certifies one step (SE-107 C1; L1). One
/// disposition, written after every judge has answered.
///
/// A token for any provider but the plan's destination is refused
/// (`PRECONDITION_FAILED` / `WRONG_PROVIDER_TOKEN`), as is a position that is
/// not a `VERIFY_DESTINATION` (`RECORDS_DO_NOT_MATCH_PLAN`).
#[must_use]
// By value on purpose: a re-check certifies one step and is spent doing so (L1);
// the token is neither `Clone` nor `Copy`, so it cannot be kept for another.
#[allow(clippy::needless_pass_by_value)]
pub fn certify_destination(
    run: &PlannedRun,
    position: usize,
    checked: ConfigurationRechecked,
    reads: &[StepRead<'_>],
    answers: &[DestinationAnswer],
) -> Disposition {
    let plan = run.plan();
    let halted = |reason| Disposition::Halted {
        reason,
        evidence: Vec::new(),
        ends: Vec::new(),
    };
    if plan.steps.get(position).map(|s| s.kind) != Some(StepKind::VerifyDestination) {
        return halted(HaltReason::RecordsDoNotMatchPlan);
    }
    if checked.provider() != &plan.destination {
        return halted(HaltReason::PreconditionFailed {
            command: 0,
            why: Precondition::WrongProviderToken,
        });
    }
    if let Err(command) = names_only(&plan.steps[position].commands, checked.program()) {
        return halted(HaltReason::PreconditionFailed {
            command,
            why: Precondition::WrongProgramToken,
        });
    }
    match reads_established(run, position, reads) {
        Ok(evidence) => judge_destination(plan, position, evidence, answers),
        Err(disposition) => disposition,
    }
}

/// The `CheckAnswer` a recorded question got, if it was asked.
fn answer_to<'a>(answers: &'a [DestinationAnswer], question: &Question) -> Option<&'a CheckAnswer> {
    answers
        .iter()
        .find(|a| &a.question == question)
        .map(|a| &a.answer)
}

/// Whether the reads of the step at `position` establish what they must, so
/// that the destination site may be asked. A read that failed or was cut decides
/// the step, and a program is not run on the way to saying so (spec-guardian,
/// review of H-1).
#[must_use]
pub fn reads_let_the_site_be_asked(
    run: &PlannedRun,
    position: usize,
    reads: &[StepRead<'_>],
) -> bool {
    reads_established(run, position, reads).is_ok()
}

/// The executables a step's ownership check lists, or `None` when the check is
/// not exactly one or a name is not an executable name.
fn owned_executables(step: &MigrationStep) -> Option<Vec<ExecutableName>> {
    let mut lists = step.verification.iter().filter_map(|c| match c {
        VerificationCheck::ExecutablesOwnedByDestination { executables } => Some(executables),
        _ => None,
    });
    let list = lists.next()?;
    if lists.next().is_some() {
        return None;
    }
    list.iter()
        .map(|name| ExecutableName::parse(name).ok())
        .collect()
}

/// What the destination site is asked next about the `VERIFY_DESTINATION` at
/// `position`, given the answers so far (work order 16 part H).
///
/// Ownership per executable; then integrity; then linkage; then a probe only
/// of a leaf whose ownership answered `Holds`, and only when linkage answered
/// `Holds`: a probe runs this package's program, and whatever linkage could not tell
/// might be what that program loads. **Any `Fails` stops what follows.** Pure,
/// and the only source of a [`Question::Probe`]. A step that is not a
/// `VERIFY_DESTINATION` carrying the whole contract asks nothing, and the judge
/// halts it.
#[must_use]
pub fn next_destination_question(
    plan: &MigrationPlan,
    position: usize,
    answers: &[DestinationAnswer],
) -> Question {
    let Some(step) = plan.steps.get(position).filter(|s| {
        s.kind == StepKind::VerifyDestination && destination_contract_complete(plan, s)
    }) else {
        return Question::Done;
    };
    if answers
        .iter()
        .any(|a| matches!(a.answer, CheckAnswer::Fails(_)))
    {
        return Question::Done;
    }
    let Some(owned) = owned_executables(step) else {
        return Question::Done;
    };
    let first_asked = owned
        .into_iter()
        .map(|executable| Question::Owned { executable })
        .chain([Question::Integrity, Question::Linkage])
        .find(|q| answer_to(answers, q).is_none());
    if let Some(question) = first_asked {
        return question;
    }
    if answer_to(answers, &Question::Linkage) != Some(&CheckAnswer::Holds) {
        return Question::Done;
    }
    for check in &step.verification {
        let VerificationCheck::LivenessProbe { executable, argv } = check else {
            continue;
        };
        let Ok(leaf) = ExecutableName::parse(executable) else {
            continue;
        };
        let owned = Question::Owned {
            executable: leaf.clone(),
        };
        let probe = Question::Probe {
            leaf,
            argv: argv.clone(),
        };
        if answer_to(answers, &owned) == Some(&CheckAnswer::Holds)
            && answer_to(answers, &probe).is_none()
        {
            return probe;
        }
    }
    Question::Done
}

/// Judges the checks of a `VERIFY_DESTINATION` from the site's answers, after
/// its reads passed: the one place it gets a record (work order 16 part H).
///
/// The answers must be exactly the questions [`next_destination_question`]
/// asked, in order. A `Fails` halts. A step with nothing unchecked is
/// [`Disposition::Verified`], and nothing else is; anything unchecked, a skip
/// or a probe not run included, is [`Disposition::VerifiedWithUnchecked`].
fn judge_destination(
    plan: &MigrationPlan,
    position: usize,
    evidence: Vec<ReadEvidence>,
    answers: &[DestinationAnswer],
) -> Disposition {
    let halted = |reason, evidence| Disposition::Halted {
        reason,
        evidence,
        ends: Vec::new(),
    };
    let Some(step) = plan.steps.get(position) else {
        return halted(HaltReason::RecordsDoNotMatchPlan, evidence);
    };
    if !destination_contract_complete(plan, step) {
        return halted(unevaluable(None, Unevaluable::ContractIncomplete), evidence);
    }
    for (asked, answer) in answers.iter().enumerate() {
        if next_destination_question(plan, position, &answers[..asked]) != answer.question
            || answer.question == Question::Done
        {
            return halted(
                unevaluable(None, Unevaluable::AnswersDoNotMatchQuestions),
                evidence,
            );
        }
    }
    if next_destination_question(plan, position, answers) != Question::Done {
        return halted(
            unevaluable(None, Unevaluable::AnswersDoNotMatchQuestions),
            evidence,
        );
    }
    let mut unchecked = Vec::new();
    for DestinationAnswer { question, answer } in answers {
        let (check, executable) = match question {
            Question::Owned { executable } => (
                DestinationCheck::ExecutablesOwnedByDestination,
                Some(executable.clone()),
            ),
            Question::Integrity => (DestinationCheck::ProviderIntegrityCheck, None),
            Question::Linkage => (DestinationCheck::NoCrossProviderLinkage, None),
            Question::Probe { leaf, .. } => (DestinationCheck::LivenessProbe, Some(leaf.clone())),
            Question::Done => continue,
        };
        match *answer {
            CheckAnswer::Holds => {}
            CheckAnswer::Fails(cause) => {
                return halted(
                    HaltReason::DestinationCheckFailed {
                        check,
                        executable,
                        cause,
                    },
                    evidence,
                )
            }
            CheckAnswer::Unchecked(cause) => unchecked.push(UncheckedEntry {
                check,
                executable,
                cause,
            }),
        }
    }
    // What was never asked is not therefore fine: a skip answers for itself,
    // and a probe not run answers why.
    let stopped_by = unchecked
        .iter()
        .find(|e: &&UncheckedEntry| e.check == DestinationCheck::NoCrossProviderLinkage)
        .map(|e| e.cause);
    for check in &step.verification {
        match check {
            VerificationCheck::LivenessProbeSkipped { executable, cause } => {
                let executable = match executable {
                    Some(name) => match ExecutableName::parse(name) {
                        Ok(name) => Some(name),
                        Err(_) => {
                            return halted(
                                unevaluable(Some(check), Unevaluable::ContractIncomplete),
                                evidence,
                            )
                        }
                    },
                    None => None,
                };
                unchecked.push(UncheckedEntry {
                    check: DestinationCheck::LivenessProbe,
                    executable,
                    cause: cause.unchecked(),
                });
            }
            VerificationCheck::LivenessProbe { executable, argv } => {
                let Ok(leaf) = ExecutableName::parse(executable) else {
                    return halted(
                        unevaluable(Some(check), Unevaluable::ContractIncomplete),
                        evidence,
                    );
                };
                let probe = Question::Probe {
                    leaf: leaf.clone(),
                    argv: argv.clone(),
                };
                if answer_to(answers, &probe).is_none() {
                    let owned = Question::Owned {
                        executable: leaf.clone(),
                    };
                    // The reason the question was not asked, ownership's first.
                    let cause = if answer_to(answers, &owned) == Some(&CheckAnswer::Holds) {
                        stopped_by.unwrap_or(UncheckedCause::OwnershipNotTold)
                    } else {
                        UncheckedCause::OwnershipNotTold
                    };
                    unchecked.push(UncheckedEntry {
                        check: DestinationCheck::LivenessProbe,
                        executable: Some(leaf),
                        cause,
                    });
                }
            }
            _ => {}
        }
    }
    if unchecked.is_empty() {
        Disposition::Verified { evidence }
    } else {
        Disposition::VerifiedWithUnchecked {
            evidence,
            unchecked,
        }
    }
}

/// The questions the re-read before a removal asks: check 3 per executable, and
/// no other (work order 16 part H: checks 2, 4 and 5 are not re-run, a window
/// `04-migration-and-safety.md` declares beside the residual removal window,
/// since part K-6). Empty when the step's list cannot be read,
/// which [`destination_still_verified`] refuses.
#[must_use]
pub fn reverify_questions(plan: &MigrationPlan, reverify: &Reverify) -> Vec<Question> {
    plan.steps
        .get(reverify.verify_position())
        .and_then(owned_executables)
        .unwrap_or_default()
        .into_iter()
        .map(|executable| Question::Owned { executable })
        .collect()
}

/// `Ok` when `commands` is not empty and every one names `program`; otherwise
/// the index of the first that does not (0 for an empty step), for the
/// precondition the token fails (SR 9).
fn names_only(commands: &[PlanCommand], program: &str) -> Result<(), usize> {
    if commands.is_empty() {
        return Err(0);
    }
    match commands.iter().position(|c| c.program != program) {
        Some(i) => Err(i),
        None => Ok(()),
    }
}

/// Whether the destination, read again immediately before a removal command,
/// still certifies (work order 16 part S, §6; part H): `Ok` only when every read
/// passes by the `VERIFY_DESTINATION`'s own rule and `owned` answers exactly
/// [`reverify_questions`], every one `Holds`. Its own judge, not the four-answer
/// one: an `Unchecked` or a `Fails` here is a halt, with nothing dispatched.
///
/// `checked` is the destination configuration re-check's token, by value, so a
/// token certifies one removal command and no other (L1). Refused, each as a
/// precondition the removal command fails: a token for any provider but the
/// plan's destination ([`Precondition::WrongProviderToken`]); a re-read command
/// whose elevation, re-derived from the compiled command table and never read
/// from the plan, is not `NONE`, or whose plan field is not `NONE` (L4); a
/// re-read step whose commands are not the operations the table derives; and
/// any disposition but `Verified` ([`Precondition::DestinationNotReverified`]).
///
/// # Errors
/// The precondition that did not hold.
// By value on purpose: a re-check certifies one removal command and is spent
// doing so (L1); the token is neither `Clone` nor `Copy`.
#[allow(clippy::needless_pass_by_value)]
pub fn destination_still_verified(
    run: &PlannedRun,
    reverify: &Reverify,
    checked: ConfigurationRechecked,
    reads: &[StepRead<'_>],
    owned: &[DestinationAnswer],
) -> Result<DestinationReverified, Precondition> {
    let plan = run.plan();
    if checked.provider() != &plan.destination || reverify.provider() != &plan.destination {
        return Err(Precondition::WrongProviderToken);
    }
    let Some(step) = plan.steps.get(reverify.verify_position()) else {
        return Err(Precondition::DestinationNotReverified);
    };
    if names_only(&step.commands, checked.program()).is_err() {
        return Err(Precondition::WrongProgramToken);
    }
    let table = provider_commands::load().unwrap_or_default();
    let entry = table.get(plan.destination.as_str());
    let operations = provider_commands::verify_destination_operations(entry);
    let kind = package_kind_in(plan, run.before());
    if operations.len() != step.commands.len() {
        return Err(Precondition::DestinationNotReverified);
    }
    for (operation, command) in operations.iter().zip(&step.commands) {
        if elevation_for(entry, operation, kind, None) != Elevation::None
            || command.elevation != Elevation::None
        {
            return Err(Precondition::DestinationNotReverified);
        }
    }
    if reads_established(run, reverify.verify_position(), reads).is_err() {
        return Err(Precondition::DestinationNotReverified);
    }
    let asked = reverify_questions(plan, reverify);
    let every_one_holds = !asked.is_empty()
        && owned.len() == asked.len()
        && owned
            .iter()
            .zip(&asked)
            .all(|(a, q)| &a.question == q && a.answer == CheckAnswer::Holds);
    if every_one_holds {
        Ok(DestinationReverified {
            removal_position: reverify.removal_position,
            verify_position: reverify.verify_position,
        })
    } else {
        Err(Precondition::DestinationNotReverified)
    }
}

/// The first link of a removal command's witness (work order 16 part K, D6):
/// the destination, read again, still certified, for the removal at one
/// position and the `VERIFY_DESTINATION` guarding it. Minted only by
/// [`destination_still_verified`], spent by [`dependents_still_absent`].
#[derive(Debug)]
#[must_use]
pub struct DestinationReverified {
    removal_position: usize,
    verify_position: usize,
}

/// The second link (D9): the source provider's inventory, read again after the
/// destination, shows no package depending on the one being removed. Minted
/// only by [`dependents_still_absent`], spent by [`clear_removal`].
#[derive(Debug)]
#[must_use]
pub struct DependentsRechecked {
    removal_position: usize,
    verify_position: usize,
}

/// The witness a removal command is handed over with (D6): minted by
/// [`clear_removal`] for one command of one `REMOVE_SOURCE`, spent by value
/// at the dispatch, so one witness never serves a second command.
#[derive(Debug)]
#[must_use]
pub struct RemovalCleared {
    removal_position: usize,
    command: usize,
    program: String,
    argv: Vec<String>,
}

impl RemovalCleared {
    /// Whether this witness was minted for the command at `command` of the
    /// step at `position`, naming exactly `program` and `argv` (the way
    /// consent token's own `covers` is checked).
    #[must_use]
    pub fn covers(&self, position: usize, command: usize, program: &str, argv: &[String]) -> bool {
        self.removal_position == position
            && self.command == command
            && self.program == program
            && self.argv == argv
    }
}

/// Compile-time proof that none of the removal witness's links is `Clone` or
/// `Default` (the idiom of `plan_tie.rs`): with either, the blanket impls make
/// the item ambiguous and this file stops compiling.
mod removal_tokens_not_clone_nor_default {
    pub(super) trait AmbiguousIfClone<A> {
        fn item() {}
    }
    impl<T: ?Sized> AmbiguousIfClone<()> for T {}
    impl<T: Clone> AmbiguousIfClone<u8> for T {}
    pub(super) trait AmbiguousIfDefault<A> {
        fn item() {}
    }
    impl<T: ?Sized> AmbiguousIfDefault<()> for T {}
    impl<T: Default> AmbiguousIfDefault<u8> for T {}
}
const _: fn() = || {
    use removal_tokens_not_clone_nor_default::{AmbiguousIfClone, AmbiguousIfDefault};
    <DestinationReverified as AmbiguousIfClone<_>>::item();
    <DestinationReverified as AmbiguousIfDefault<_>>::item();
    <DependentsRechecked as AmbiguousIfClone<_>>::item();
    <DependentsRechecked as AmbiguousIfDefault<_>>::item();
    <RemovalCleared as AmbiguousIfClone<_>>::item();
    <RemovalCleared as AmbiguousIfDefault<_>>::item();
};

/// Whether the source provider's inventory, read again immediately before a
/// removal command and after the destination was (D9), still shows nothing
/// depending on the package being removed. Consumes `reverified`, so the
/// dependents are judged only after the destination was, for the same
/// removal. `inventory` is the source provider's own fresh read, or why it
/// could not be made.
///
/// # Errors
/// [`Precondition::DependentsAppeared`] for any reverse dependent of the
/// source package inside the source provider, and
/// [`Precondition::DependentsUnreadable`] when the read failed.
// By value on purpose: the link is spent by the next one.
#[allow(clippy::needless_pass_by_value)]
pub fn dependents_still_absent(
    run: &PlannedRun,
    reverified: DestinationReverified,
    inventory: Result<&ProviderInventory, &DomainError>,
) -> Result<DependentsRechecked, Precondition> {
    let Ok(inventory) = inventory else {
        return Err(Precondition::DependentsUnreadable);
    };
    if inventory
        .reverse_dependencies_of(&run.plan().package.name)
        .is_empty()
    {
        Ok(DependentsRechecked {
            removal_position: reverified.removal_position,
            verify_position: reverified.verify_position,
        })
    } else {
        Err(Precondition::DependentsAppeared)
    }
}

/// Why a removal command was not cleared: a precondition, or the providers'
/// lock sample, whose activity the run's report carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemovalRefusal {
    /// A check before the command did not hold.
    Precondition(Precondition),
    /// The providers' own locks, sampled for this command, did not clear it.
    Locks(ProviderLockRefusal),
}

impl RemovalRefusal {
    /// The precondition the command fails.
    #[must_use]
    pub fn precondition(&self) -> Precondition {
        match self {
            Self::Precondition(p) => *p,
            Self::Locks(refusal) => refusal.precondition(),
        }
    }
}

/// The last link (D6): the witness for the removal command at `command` of the
/// step at `position`. Consumes the dependents' link and borrows the source's
/// configuration re-check, so it cannot be minted before the destination and
/// the dependents were judged for this removal, or without the source
/// re-checked for the command's own program; and it judges **this command's**
/// lock sample through [`provider_locks_clear`], so the sample for a removal
/// is judged only here, after both re-reads. It also checks, again, that the
/// guarding `VERIFY_DESTINATION` was recorded `Verified`, that the
/// destination contract is complete for it, and that every resolution held.
///
/// # Errors
/// The refusal; nothing is handed over.
// By value on purpose: the dependents' link is spent here.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
pub fn clear_removal(
    run: &PlannedRun,
    position: usize,
    command: usize,
    records: &[StepRecord],
    dependents: DependentsRechecked,
    source_checked: &ConfigurationRechecked,
    sample: ConcurrentProviderActivity,
    snapshot: &Snapshot,
) -> Result<RemovalCleared, RemovalRefusal> {
    let plan = run.plan();
    let refuse = |p| Err(RemovalRefusal::Precondition(p));
    let Some(step) = plan.steps.get(position) else {
        return refuse(Precondition::RemovalNotCleared);
    };
    let Some(planned) = step.commands.get(command) else {
        return refuse(Precondition::RemovalNotCleared);
    };
    if step.kind != StepKind::RemoveSource
        || dependents.removal_position != position
        || guarding_verify(plan, position) != Some(dependents.verify_position)
    {
        return refuse(Precondition::RemovalNotCleared);
    }
    if source_checked.provider() != &plan.source || step.provider.as_ref() != Some(&plan.source) {
        return refuse(Precondition::WrongProviderToken);
    }
    if source_checked.program() != planned.program {
        return refuse(Precondition::WrongProgramToken);
    }
    let guarded = plan
        .steps
        .get(dependents.verify_position)
        .is_some_and(|verify| crate::execution_gate::destination_contract_complete(plan, verify));
    if !guarded
        || !matches!(
            destination_record_before(plan, position, records),
            DestinationRecord::Verified
        )
        || !resolution_held_before(plan, position, records)
    {
        return refuse(Precondition::DestinationNotReverified);
    }
    provider_locks_clear(sample, snapshot).map_err(RemovalRefusal::Locks)?;
    Ok(RemovalCleared {
        removal_position: position,
        command,
        program: planned.program.clone(),
        argv: planned.argv.clone(),
    })
}

/// Whether the command at `command` of the step at `position` may be handed
/// over with `witness` (D6). The requirement is decided here, from the step's
/// kind, never from whether a re-read ran or from the argv (SR-M2): a
/// `REMOVE_SOURCE` command needs the witness minted for it, and any other
/// command must come with none.
///
/// # Errors
/// [`Precondition::RemovalNotCleared`].
pub fn removal_witness_admits(
    plan: &MigrationPlan,
    position: usize,
    command: usize,
    witness: Option<&RemovalCleared>,
) -> Result<(), Precondition> {
    let Some(step) = plan.steps.get(position) else {
        return Err(Precondition::RemovalNotCleared);
    };
    let Some(planned) = step.commands.get(command) else {
        return Err(Precondition::RemovalNotCleared);
    };
    let admitted = match (step.kind, witness) {
        (StepKind::RemoveSource, Some(w)) => {
            w.covers(position, command, &planned.program, &planned.argv)
        }
        (StepKind::RemoveSource, None) => false,
        (_, None) => true,
        (_, Some(_)) => false,
    };
    if admitted {
        Ok(())
    } else {
        Err(Precondition::RemovalNotCleared)
    }
}

/// [`judge_step`]'s answer for a step that is not a `VERIFY_DESTINATION`: the
/// only path to `Verified` from reads alone.
fn judge_reads(run: &PlannedRun, position: usize, reads: &[StepRead<'_>]) -> Disposition {
    match reads_established(run, position, reads) {
        Ok(evidence) => Disposition::Verified { evidence },
        Err(disposition) => disposition,
    }
}

/// What the reads of the step at `position` establish: the evidence when every
/// read passed and every check a read answers was answered, otherwise the halt.
/// A check answered through the destination site is not this function's
/// ([`is_site_answered`]), so its `Ok` says nothing about one.
fn reads_established(
    run: &PlannedRun,
    position: usize,
    reads: &[StepRead<'_>],
) -> Result<Vec<ReadEvidence>, Disposition> {
    let (plan, before) = (run.plan(), run.before());
    let halted = |reason, evidence| {
        Err(Disposition::Halted {
            reason,
            evidence,
            ends: Vec::new(),
        })
    };
    let Some(step) = plan.steps.get(position) else {
        return halted(HaltReason::RecordsDoNotMatchPlan, Vec::new());
    };
    let mut evidence = Vec::new();
    let mut passed = Vec::new();
    for (command, read) in reads.iter().enumerate() {
        let output = match *read {
            StepRead::Output(output) => output,
            StepRead::SiteUnavailable => {
                return halted(HaltReason::SiteUnavailable { command }, evidence)
            }
            StepRead::SiteRefused => return halted(HaltReason::SiteRefused { command }, evidence),
            StepRead::TransportFailed(error) => {
                return halted(HaltReason::TransportFailed { command, error }, evidence)
            }
        };
        let expectation = match expectation_for(plan, position, command) {
            Ok(expectation) => expectation,
            Err(error) => return halted(HaltReason::Expectation { command, error }, evidence),
        };
        let verdict = evaluate_with(&expectation, &output, &linked_report);
        evidence.push(ReadEvidence::of(&output, verdict));
        if let Verdict::Failed(cause) = verdict {
            return halted(HaltReason::VerificationFailed { command, cause }, evidence);
        }
        passed.push(expectation.semantic());
    }
    if reads.len() != step.commands.len() {
        return halted(unevaluable(None, Unevaluable::MissingRead), evidence);
    }
    if step.verification.is_empty() {
        return halted(unevaluable(None, Unevaluable::NoCheck), evidence);
    }
    for check in &step.verification {
        if !evaluable_in_this_build(step.kind, check) {
            return halted(
                unevaluable(Some(check), Unevaluable::CheckHasNoEvaluation),
                evidence,
            );
        }
        if is_site_answered(step.kind, check) {
            continue;
        }
        if !passed.iter().any(|s| answers(check, *s)) {
            return halted(
                unevaluable(Some(check), Unevaluable::NoPassingRead),
                evidence,
            );
        }
        if *check == VerificationCheck::ProviderReportsActive
            && !step
                .verification
                .contains(&VerificationCheck::PackageNewlyPresent)
        {
            match destination_before(plan, before) {
                Before::Present => {}
                Before::Absent => {
                    return halted(
                        unevaluable(Some(check), Unevaluable::ActiveAloneAfterAnInstall),
                        evidence,
                    )
                }
                Before::Unknown => {
                    return halted(
                        unevaluable(Some(check), Unevaluable::PresenceBeforeUnknown),
                        evidence,
                    )
                }
            }
        }
        if *check == VerificationCheck::PackageNewlyPresent {
            match destination_before(plan, before) {
                Before::Absent => {}
                Before::Present => {
                    return halted(
                        unevaluable(Some(check), Unevaluable::PresentBeforeTheRun),
                        evidence,
                    )
                }
                Before::Unknown => {
                    return halted(
                        unevaluable(Some(check), Unevaluable::PresenceBeforeUnknown),
                        evidence,
                    )
                }
            }
        }
    }
    Ok(evidence)
}

enum Before {
    Absent,
    Present,
    Unknown,
}

/// Whether the destination package was held by the destination provider in
/// the snapshot taken before the run. Only a readable inventory answers: a
/// broken provider, one whose inventory is not recorded as readable, a
/// provider with no entry, and a plan with no destination name are all
/// `Unknown`, and an unknown is never a yes.
fn destination_before(plan: &MigrationPlan, before: &Snapshot) -> Before {
    let Some(name) = plan.destination_name() else {
        return Before::Unknown;
    };
    let Some(provider) = before.providers.get(&plan.destination) else {
        return Before::Unknown;
    };
    match provider.detection.presence {
        ProviderPresence::Absent => Before::Absent,
        ProviderPresence::Broken { .. } => Before::Unknown,
        ProviderPresence::Present => {
            if provider
                .capabilities
                .capabilities
                .get(&Capability::MachineReadableInventory)
                != Some(&CapabilityState::Available)
            {
                Before::Unknown
            } else if provider
                .inventory
                .installed
                .iter()
                .any(|p| p.identity.name == name.as_str())
            {
                Before::Present
            } else {
                Before::Absent
            }
        }
    }
}

/// Whether the plan this run validated still holds against a capture taken
/// **under the lock** (D6, D-L3): it holds only when planning that capture
/// with the same request, policy and provider ids gave exactly the same plan.
///
/// Re-planning, not a hand-picked subset, so every planner input is covered —
/// a dependent that appeared (INV-04), a service that started (INV-19),
/// ownership, mapping, configuration, capability. When the plans differ the
/// answer names the first fact that moved, by comparing the two captures;
/// that is diagnosis only, after the comparison has already refused.
///
/// # Errors
/// The first fact that moved, when the plans differ.
pub fn plan_still_holds(
    validated: &MigrationPlan,
    fresh: &MigrationPlan,
    before: &Snapshot,
    now: &Snapshot,
) -> Result<(), StateFact> {
    if validated == fresh {
        Ok(())
    } else {
        Err(first_moved_fact(validated, before, now))
    }
}

/// The first fact, in a fixed order, that differs between `before` and `now`
/// for the providers and the package `plan` is about.
fn first_moved_fact(plan: &MigrationPlan, before: &Snapshot, now: &Snapshot) -> StateFact {
    let sides = [&plan.source, &plan.destination];
    let pair =
        |id: &macportsbrew_domain::ProviderId| (before.providers.get(id), now.providers.get(id));
    for id in sides {
        match pair(id) {
            (Some(a), Some(b)) => {
                if a.detection.presence != b.detection.presence {
                    return StateFact::ProviderState;
                }
            }
            (None, None) => {}
            _ => return StateFact::ProviderState,
        }
    }
    for id in sides {
        if let (Some(a), Some(b)) = pair(id) {
            if a.detection.prefix != b.detection.prefix
                || a.detection.executable != b.detection.executable
            {
                return StateFact::ProviderLocation;
            }
        }
    }
    for id in sides {
        if let (Some(a), Some(b)) = pair(id) {
            if a.capabilities != b.capabilities {
                return StateFact::ProviderCapability;
            }
        }
    }
    let rows = |snap: &Snapshot, id: &macportsbrew_domain::ProviderId, name: &str| {
        snap.providers.get(id).map(|p| {
            p.inventory
                .installed
                .iter()
                .filter(|r| r.identity.name == name)
                .map(|r| (r.version.clone(), r.active, r.requested))
                .collect::<Vec<_>>()
        })
    };
    let name = plan.package.name.as_str();
    if rows(before, &plan.source, name) != rows(now, &plan.source, name) {
        return StateFact::SourcePackage;
    }
    if let Some(dest) = plan.destination_name() {
        let presence =
            |snap: &Snapshot| rows(snap, &plan.destination, dest.as_str()).map(|r| !r.is_empty());
        if presence(before) != presence(now) {
            return StateFact::DestinationPackage;
        }
    }
    let dependents = |snap: &Snapshot| {
        snap.providers.get(&plan.source).map(|p| {
            let mut from: Vec<String> = p
                .inventory
                .dependencies
                .iter()
                .filter(|e| e.to == name)
                .map(|e| e.from.clone())
                .collect();
            from.sort_unstable();
            from
        })
    };
    if dependents(before) != dependents(now) {
        return StateFact::ReverseDependency;
    }
    let metadata = |snap: &Snapshot| {
        snap.providers
            .get(&plan.source)
            .and_then(|p| p.inventory.metadata.get(name))
            .cloned()
    };
    if metadata(before) != metadata(now) {
        return StateFact::Classification;
    }
    StateFact::PlanDiffers
}

/// How a run whose steps ended as `records` ended.
///
/// Completed only when every step of the plan was carried out: a verification
/// passed, nothing halted, and nothing was passed over or skipped. A run that
/// carried out some steps and not others is a partial success (INV-03), and
/// one that carried out none is halted — never completed.
#[must_use]
pub fn outcome_of(plan: &MigrationPlan, records: &[StepRecord]) -> RunOutcome {
    let matches_plan = records.len() == plan.steps.len()
        && records
            .iter()
            .zip(&plan.steps)
            .all(|(r, s)| r.index == s.index && r.kind == s.kind);
    if records.is_empty() || !matches_plan {
        return RunOutcome::Halted {
            step: 0,
            reason: HaltReason::RecordsDoNotMatchPlan,
        };
    }
    let carried = |r: &&StepRecord| {
        matches!(
            r.disposition,
            Disposition::Verified { .. }
                | Disposition::VerifiedWithUnchecked { .. }
                | Disposition::Performed { .. }
                | Disposition::SnapshotTaken
                | Disposition::RecordPendingReadBack
                | Disposition::NothingToChange
                | Disposition::Resolved { .. }
        )
    };
    let unchecked: Vec<UncheckedEntry> = records
        .iter()
        .filter_map(|r| match &r.disposition {
            Disposition::VerifiedWithUnchecked { unchecked, .. } => Some(unchecked.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    // A pass-over counts only in this exact shape: on the steps it may stand
    // on, after something unchecked. `NOT_PERFORMED_IN_THIS_BUILD` and every
    // other pass-over stay what they are, so they cannot produce this outcome.
    let kept_rightly = |r: &&StepRecord| {
        matches!(r.disposition, Disposition::SourceKeptUnchecked)
            && !unchecked.is_empty()
            && matches!(
                r.kind,
                StepKind::RemoveSource | StepKind::VerifyRemoval | StepKind::CleanupReview
            )
    };
    let Some(first_skipped) = records.iter().find(|r| !carried(r) && !kept_rightly(r)) else {
        if unchecked.is_empty() {
            return RunOutcome::Completed;
        }
        return RunOutcome::CompletedWithUnchecked {
            source_kept: records.iter().any(|r| kept_rightly(&r)),
            unchecked,
        };
    };
    let halt = records.iter().find_map(|r| match &r.disposition {
        Disposition::Halted { reason, .. } => Some((r.index, reason.clone())),
        _ => None,
    });
    let carried_out = records.iter().any(|r| carried(&r));
    let (step, reason) = halt.unwrap_or((first_skipped.index, HaltReason::NotPerformedInThisBuild));
    if carried_out {
        return RunOutcome::PartialSuccess {
            step,
            reason,
            unchecked,
        };
    }
    RunOutcome::Halted { step, reason }
}

#[cfg(test)]
mod tests;
