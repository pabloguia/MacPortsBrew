// SPDX-License-Identifier: Apache-2.0

//! Human renderings. Plain text, stable when not on a terminal, every
//! label through the catalogue, every column measured in display width.

use super::context::Context;
use crate::executor::{ReadBackFailure, RenderedRefusal, RunReport, SiteRefusalKind};
use crate::render::table::Table;
use macportsbrew_application::NotRecognised;
use macportsbrew_application::{
    execution_refusals, Analysis, CheckKind, Disposition, DoctorReport, ExecutionRefusal,
    Explanation, HaltReason, PackageReport, Precondition, RunOutcome, Severity, StateFact,
    Unevaluable,
};
use macportsbrew_domain::{
    ArtifactAvailability, CheckFailure, ConcurrentProviderActivity, DestinationCheck, ErrorId,
    ExpectationError, FailureCause, MigrationPlan, Outcome, Ownership, PackageClass, ProviderId,
    ProviderPresence, SourceBuildReason, StepKind, SuccessSemantic, SupportTier, Translation,
    UncheckedCause, UncheckedEntry, UndeterminedCause, VerificationCheck,
};
use std::collections::BTreeMap;
use std::fmt::Write;

fn label(ctx: &Context, id: &str) -> String {
    ctx.messages.render_id(id)
}

/// The path, target and reverse of a layer-4 write, escaped. The planner
/// emits no write in this build; the view is ready for the slice that does.
fn write_lines(ctx: &Context, write: &macportsbrew_domain::FileWrite, out: &mut impl Write) {
    let _ = writeln!(
        out,
        "       {}",
        ctx.messages
            .render("plan.write_path", &params(&[("path", shown(write.path()))]))
    );
    match write {
        macportsbrew_domain::FileWrite::Shim(w) => {
            for directory in &w.directories {
                let _ = writeln!(
                    out,
                    "       {}",
                    ctx.messages
                        .render("plan.write_path", &params(&[("path", shown(directory))]))
                );
            }
            let target = match &w.operation {
                macportsbrew_domain::ShimOperation::Create { target } => Some(target.as_str()),
                macportsbrew_domain::ShimOperation::Replace { from, target } => {
                    let _ = writeln!(
                        out,
                        "       {}",
                        ctx.messages
                            .render("plan.write_target", &params(&[("target", shown(from))]))
                    );
                    Some(target.as_str())
                }
                macportsbrew_domain::ShimOperation::Remove { expect } => Some(expect.as_str()),
            };
            if let Some(target) = target {
                let _ = writeln!(
                    out,
                    "       {}",
                    ctx.messages
                        .render("plan.write_target", &params(&[("target", shown(target))]))
                );
            }
        }
        macportsbrew_domain::FileWrite::PathBlock(w) => {
            let _ = writeln!(out, "       {}", shown(&w.preview));
        }
    }
    let reverse = match write {
        macportsbrew_domain::FileWrite::Shim(w) => w.reverse.as_ref(),
        macportsbrew_domain::FileWrite::PathBlock(w) => w.reverse.as_ref(),
    };
    if let Some(reverse) = reverse {
        let text = match reverse {
            macportsbrew_domain::WriteReverse::RemoveShim { expect } => ctx.messages.render(
                "plan.write_reverse_remove_shim",
                &params(&[("expect", shown(expect))]),
            ),
            macportsbrew_domain::WriteReverse::RestoreShim { from } => ctx.messages.render(
                "plan.write_reverse_restore_shim",
                &params(&[("from", shown(from))]),
            ),
            macportsbrew_domain::WriteReverse::RemoveBlock => {
                label(ctx, "plan.write_reverse_remove_block")
            }
            macportsbrew_domain::WriteReverse::RestoreBlock { previous } => ctx.messages.render(
                "plan.write_reverse_restore_block",
                &params(&[("previous", shown(previous))]),
            ),
        };
        let _ = writeln!(
            out,
            "       {}",
            ctx.messages
                .render("plan.write_reverse", &params(&[("reverse", text)]))
        );
    }
}

/// Snapshot-derived text printed outside a catalogue parameter, escaped the
/// way `Messages::render` escapes every parameter: one classification
/// (`macportsbrew_domain::text`), one escape, so a cell, an argv or an evidence
/// line shows a format character the way a sentence does.
fn shown(value: &str) -> String {
    macportsbrew_domain::escape_hostile(value)
}

fn params(pairs: &[(&str, String)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

fn outcome_text(ctx: &Context, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Keep { provider } => ctx.messages.render(
            "outcome.keep",
            &params(&[("provider", provider.to_string())]),
        ),
        Outcome::MigrateTo { provider } => ctx.messages.render(
            "outcome.migrate_to",
            &params(&[("provider", provider.to_string())]),
        ),
        Outcome::KeepBoth { primary } => ctx.messages.render(
            "outcome.keep_both",
            &params(&[("primary", primary.to_string())]),
        ),
        Outcome::UseRuntimeManager => label(ctx, "outcome.use_runtime_manager"),
        Outcome::ManualReview => label(ctx, "outcome.manual_review"),
        Outcome::NoAction => label(ctx, "outcome.no_action"),
    }
}

fn availability_text(ctx: &Context, a: &ArtifactAvailability) -> String {
    match a {
        ArtifactAvailability::BinaryAvailable => label(ctx, "availability.binary_available"),
        ArtifactAvailability::SourceBuildRequired { reason } => {
            let why = match reason {
                SourceBuildReason::NoArtifactForThisPlatform => {
                    "source_build.no_artifact_for_this_platform"
                }
                SourceBuildReason::NonDefaultOptions => "source_build.non_default_options",
                SourceBuildReason::LicenceRestricted => "source_build.licence_restricted",
                SourceBuildReason::ForcedByConfiguration => "source_build.forced_by_configuration",
            };
            ctx.messages.render(
                "availability.source_build_required",
                &params(&[("reason", label(ctx, why))]),
            )
        }
        ArtifactAvailability::Unavailable => label(ctx, "availability.unavailable"),
        ArtifactAvailability::UnsupportedPlatform => {
            label(ctx, "availability.unsupported_platform")
        }
        ArtifactAvailability::Deprecated => label(ctx, "availability.deprecated"),
        ArtifactAvailability::Disabled => label(ctx, "availability.disabled"),
        ArtifactAvailability::Unknown => label(ctx, "availability.unknown"),
    }
}

fn ownership_text(ctx: &Context, o: Ownership) -> String {
    match o {
        Ownership::TopLevel => label(ctx, "ownership.top_level"),
        Ownership::Dependency => label(ctx, "ownership.dependency"),
        Ownership::Orphan => label(ctx, "ownership.orphan"),
        Ownership::Unknown => label(ctx, "ownership.unknown"),
    }
}

fn class_text(ctx: &Context, c: PackageClass) -> String {
    match c {
        PackageClass::Simple => label(ctx, "class.simple"),
        PackageClass::Stateful => label(ctx, "class.stateful"),
        PackageClass::Service => label(ctx, "class.service"),
        PackageClass::Runtime => label(ctx, "class.runtime"),
        PackageClass::GuiApp => label(ctx, "class.gui_app"),
        PackageClass::ThirdPartySourced => label(ctx, "class.third_party_sourced"),
        PackageClass::ProviderInternal => label(ctx, "class.provider_internal"),
    }
}

/// `status`.
pub fn status(ctx: &Context, analysis: &Analysis) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}", label(ctx, "status.machine_heading"));
    let m = &analysis.machine;
    let _ = writeln!(
        out,
        "  {}",
        ctx.messages.render(
            "status.machine_line",
            &params(&[
                ("macos", m.macos.to_string()),
                ("arch", m.architecture.to_string()),
                ("translation", label(ctx, translation_key(m.translation)),),
            ])
        )
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "status.providers_heading"));
    let mut table = Table::new([
        label(ctx, "table.provider"),
        label(ctx, "table.presence"),
        label(ctx, "table.version"),
        label(ctx, "table.prefix"),
        label(ctx, "table.support"),
        label(ctx, "table.packages"),
    ]);
    for (id, p) in &analysis.providers {
        let presence = match &p.detection.presence {
            ProviderPresence::Present => label(ctx, "presence.present"),
            ProviderPresence::Absent => label(ctx, "presence.absent"),
            // F-38: `presence.broken` used to read "Broken ({reason})" while
            // this site called `label`, which renders without parameters - so
            // the placeholder reached the user verbatim. Filling it is not the
            // fix: `reason` holds a message *identifier* whose catalogue text
            // is a full remediation sentence carrying its own `{detail}`, so
            // rendering it here put a paragraph in a table cell and leaked
            // `{detail}` instead. The cell now says "Broken", like its
            // `Present`/`Absent` siblings, and `doctor` carries the diagnosis.
            ProviderPresence::Broken { .. } => label(ctx, "presence.broken"),
        };
        table.push([
            shown(id.as_str()),
            presence,
            p.detection
                .version
                .as_ref()
                .map_or(String::from("-"), |v| shown(v.as_str())),
            p.detection
                .prefix
                .as_ref()
                .map_or(String::from("-"), |x| shown(&x.display().to_string())),
            // Not `{:?}`. `locales/en.toml` has said "Not supported" for
            // `Unsupported` since it was written, and the column printed
            // `unsupported` - a Rust identifier, lower-cased, that no catalogue
            // sees and no pseudolocale marks (F-20).
            label(
                ctx,
                match p.support.tier {
                    SupportTier::Supported => "support.supported",
                    SupportTier::Degraded => "support.degraded",
                    SupportTier::Unsupported => "support.unsupported",
                    SupportTier::Unknown => "support.unknown",
                },
            ),
            // And not a sentence built here. `06-cli-and-ux.md` makes composing
            // user-facing text in code a **MUST NOT**: the plural rule for
            // "package" is the catalogue's business, and "(n top-level)" is not
            // a phrase every language puts in parentheses after the count.
            ctx.messages.render(
                "count.packages_with_top_level",
                &params(&[
                    ("count", p.package_count.to_string()),
                    ("topLevel", p.top_level_count.to_string()),
                ]),
            ),
        ]);
    }
    out.push_str(&table.render(None));
    let _ = writeln!(out);
    let s = &analysis.summary;
    let _ = writeln!(
        out,
        "{}",
        ctx.messages.render(
            "status.summary_line",
            &params(&[
                ("topLevel", s.top_level_units.to_string()),
                ("manualReview", s.manual_review.to_string()),
                ("policyVersion", analysis.policy_version.clone()),
            ])
        )
    );
    if s.ownership_unknown > 0 {
        let _ = writeln!(
            out,
            "{}",
            ctx.messages.render(
                "status.ownership_unknown",
                &params(&[("count", s.ownership_unknown.to_string())])
            )
        );
    }
    // A stale policy is said once, on stderr, for every command
    // (`app::run`); repeating it here printed it twice on `status`.
    out
}

/// `word` as one word for a POSIX shell: unchanged when it holds only
/// characters no shell treats specially, otherwise single-quoted with any
/// single quote inside closed, escaped and reopened. A leading `=` is quoted
/// too: zsh, the default shell on macOS, expands `=name` to a command's path.
pub(crate) fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && !word.starts_with('=')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./@%+=:,-".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// `analyze` and `list`: one unit per package across providers.
pub fn analysis(ctx: &Context, analysis: &Analysis, with_reasons: bool) -> String {
    let mut out = String::new();
    // A broken provider is named whatever else is shown: its packages are
    // missing from the view, and the view alone would not say why.
    for (id, p) in &analysis.providers {
        if matches!(p.detection.presence, ProviderPresence::Broken { .. }) {
            let _ = writeln!(
                out,
                "{}",
                ctx.messages.render(
                    "analysis.provider_broken",
                    &params(&[("provider", id.to_string())])
                )
            );
        }
    }
    if analysis.packages.is_empty() {
        // `--advanced` cannot help when neither provider answered.
        let none_present = analysis
            .providers
            .values()
            .all(|p| !matches!(p.detection.presence, ProviderPresence::Present));
        let key = if none_present {
            "analysis.no_provider"
        } else {
            "analysis.nothing_to_show"
        };
        let _ = writeln!(out, "{}", label(ctx, key));
        return out;
    }
    let mut table = Table::new([
        label(ctx, "table.package"),
        label(ctx, "table.provider"),
        label(ctx, "table.version"),
        label(ctx, "table.ownership"),
        label(ctx, "table.availability"),
        label(ctx, "table.class"),
        label(ctx, "table.recommendation"),
    ]);
    for unit in &analysis.packages {
        let mut first = true;
        for (id, row) in &unit.rows {
            let version = row
                .installed
                .iter()
                .find(|r| r.active)
                .or_else(|| row.installed.first())
                .map_or_else(
                    || label(ctx, "row.not_installed"),
                    |r| shown(&r.version.to_string()),
                );
            table.push([
                if first {
                    shown(&unit.name)
                } else {
                    String::new()
                },
                format!(
                    "{}{}",
                    shown(id.as_str()),
                    if row.presence == macportsbrew_application::RowPresence::Mapped {
                        " *"
                    } else {
                        ""
                    }
                ),
                version,
                if row.presence == macportsbrew_application::RowPresence::Mapped {
                    String::from("-")
                } else {
                    ownership_text(ctx, row.ownership)
                },
                availability_text(ctx, &row.availability.availability),
                if first {
                    class_text(ctx, unit.class.dominant())
                } else {
                    String::new()
                },
                if first {
                    outcome_text(ctx, &unit.recommendation.outcome)
                } else {
                    String::new()
                },
            ]);
            first = false;
        }
    }
    out.push_str(&table.render(None));
    if with_reasons {
        let _ = writeln!(out);
        for unit in &analysis.packages {
            let _ = writeln!(out, "{}:", shown(&unit.name));
            for reason in &unit.recommendation.reasons {
                let _ = writeln!(out, "  - {}", ctx.messages.render_reason(reason));
            }
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "analysis.mapped_row_note"));
    if analysis.summary.dependency_units == 0 && !ctx_advanced(analysis) {
        let _ = writeln!(out, "{}", label(ctx, "analysis.advanced_hint"));
    }
    out
}

fn ctx_advanced(analysis: &Analysis) -> bool {
    analysis.packages.iter().any(|p| p.advanced_only)
}

/// `explain`.
pub fn explanation(ctx: &Context, e: &Explanation) -> String {
    let mut out = String::new();
    let unit: &PackageReport = &e.package;
    let _ = writeln!(
        out,
        "{}",
        ctx.messages.render(
            "explain.heading",
            &params(&[
                ("package", unit.name.clone()),
                ("provider", unit.source.to_string())
            ])
        )
    );
    let _ = writeln!(
        out,
        "  {}: {}",
        label(ctx, "explain.recommendation"),
        outcome_text(ctx, &unit.recommendation.outcome)
    );
    let _ = writeln!(
        out,
        "  {}: {}",
        label(ctx, "explain.policy_version"),
        shown(&e.derivation.policy_version)
    );
    // An ownership answer that was a default says so, in the place the
    // recommendation is explained: otherwise the evidence reads as the
    // provider's intent record alone (`02-domain-model.md`, "record which
    // mechanism produced each classification").
    for provider in &unit.ownership_split_defaulted {
        let _ = writeln!(
            out,
            "  {}",
            ctx.messages.render(
                "explain.ownership_split_defaulted",
                &params(&[("provider", provider.to_string())])
            )
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "explain.facts_heading"));
    for (k, v) in &e.derivation.facts_used {
        // An empty fact (no class at all, say) reads as a value, not a blank.
        let value = if v.is_empty() {
            label(ctx, "explain.fact_empty")
        } else {
            shown(v)
        };
        let _ = writeln!(out, "  {}: {value}", shown(k));
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "explain.fired_heading"));
    for f in &e.derivation.fired {
        let _ = writeln!(out, "  {} -> {}", f.rule, outcome_text(ctx, &f.outcome));
        let _ = writeln!(out, "      {}", ctx.messages.render_reason(&f.reason));
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "explain.not_fired_heading"));
    for r in &e.derivation.not_fired {
        let _ = writeln!(out, "  {r}");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "explain.mappings_heading"));
    for m in &unit.mappings {
        let _ = writeln!(
            out,
            "  -> {}: {}",
            shown(&m.destination.to_string()),
            label(ctx, confidence_key(m.confidence))
        );
        for c in &m.candidates {
            let _ = writeln!(
                out,
                "     {} ({})",
                shown(&c.package.name),
                label(ctx, confidence_key(c.confidence))
            );
            for ev in &c.evidence {
                let _ = writeln!(
                    out,
                    "       {}: {} (+{})",
                    shown(&ev.kind),
                    shown(&ev.detail),
                    ev.weight
                );
            }
        }
    }
    out
}

/// Coexistence is the default outcome (INV-18; part K, D8): a `plan` or
/// `migrate` plan that keeps the source says so, and how to ask for its
/// removal. Not part of [`plan`], because `restore` renders its plan with that
/// function too and takes no `--remove-source` (D4): advising it there would be
/// a usage error that removes what the undo deliberately kept. A plan that
/// stops at manual review is not offered a removal it cannot reach.
pub fn source_kept(ctx: &Context, plan: &MigrationPlan) -> String {
    if !plan.retain_source || plan.requires_manual_review() {
        return String::new();
    }
    format!(
        "\n{}\n",
        ctx.messages.render(
            "plan.source_kept",
            &params(&[
                ("package", plan.package.name.clone()),
                ("source", plan.source.to_string()),
            ])
        )
    )
}

/// `plan`: the dry-run rendering of a plan.
pub fn plan(ctx: &Context, plan: &MigrationPlan) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}",
        ctx.messages.render(
            "plan.heading",
            &params(&[
                ("package", plan.package.name.clone()),
                ("source", plan.source.to_string()),
                ("destination", plan.destination.to_string()),
            ])
        )
    );
    // The plan's own field decides the banner, never the rendering: the same
    // text is the screen a person confirms a run on (work order 16 part E-2,
    // security review 1), so it must not say "nothing changes" of a plan that
    // will change the machine.
    let banner = if plan.dry_run_only {
        "plan.dry_run_only"
    } else {
        "plan.will_run"
    };
    let _ = writeln!(out, "  {}", label(ctx, banner));
    if let Some(o) = &plan.overrode {
        let _ = writeln!(
            out,
            "  {}",
            ctx.messages.render(
                "plan.overrides",
                &params(&[("recommendation", outcome_text(ctx, o))])
            )
        );
    }
    if !plan.risks.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", label(ctx, "plan.risks_heading"));
        for r in &plan.risks {
            let marker = if r.blocking { "!" } else { "-" };
            let _ = writeln!(out, "  {marker} {}", ctx.messages.render_reason(&r.reason));
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "plan.steps_heading"));
    for step in &plan.steps {
        let kind = label(ctx, step_key(step.kind));
        let _ = writeln!(
            out,
            "  {}. {} - {}",
            step.index,
            kind,
            ctx.messages.render_reason(&step.reason)
        );
        for c in &step.commands {
            // This tool's own command is not one this version has: a person
            // following the plan by hand is told what to do instead of being
            // shown a `$` line that fails (pass 10, truth sweep H1). The plan
            // and its `--json` form are unchanged.
            // An illustration is marked where it is read. A plan built against
            // a provider that was not detected carries commands no executor
            // could run, and they read exactly like the real ones (F-20).
            let illustrative = if c.placeholder {
                format!("  [{}]", label(ctx, "plan.placeholder"))
            } else {
                String::new()
            };
            let elevation = match &c.elevation {
                macportsbrew_domain::Elevation::None => String::new(),
                macportsbrew_domain::Elevation::Required { reason } => {
                    format!(
                        "  [{}: {}]",
                        label(ctx, "plan.elevation_required"),
                        shown(reason)
                    )
                }
                macportsbrew_domain::Elevation::Unknown => {
                    format!("  [{}]", label(ctx, "plan.elevation_unknown"))
                }
            };
            // **SE-083** recorded "the human renderer does not show the
            // semantic" as deliberately not done, that pass's work order having
            // put it out of scope. (This comment cited SE-084 and quoted a
            // sentence that appears in neither entry, until `spec-guardian`
            // checked it on 2026-09-19 — an invented rationale credited to the
            // wrong record, in the file that is the audit trail.) That
            // reasoning held while each verb had one semantic. It stopped on
            // 2026-09-19, when `VERIFY_REMOVAL` gained the *same verb* as
            // `VERIFY_DESTINATION` with the opposite meaning: this view renders
            // `$ /opt/local/bin/port -q installed` and `$ ... -q installed foo`,
            // which differ by a trailing argument and mean opposite things.
            // INV-02 makes this the surface a human consents on, so a reader
            // who cannot tell them apart is the defect (`security-reviewer`).
            //
            // Only the two that change how the line should be read are marked.
            // `EXIT_STATUS` and `STDOUT_NAMES_PACKAGE` are what a reader already
            // assumes a verification command means, and a marker on every
            // command would bury the two that matter.
            let success = match c.success {
                SuccessSemantic::ExitStatus | SuccessSemantic::StdoutNamesPackage => String::new(),
                SuccessSemantic::StdoutOmitsPackage => {
                    format!("  [{}]", label(ctx, "plan.success_omits"))
                }
                // A whole inventory, like the line above: a reader who takes it
                // for a listing would not know what it must show.
                SuccessSemantic::StdoutMarksPackageActive
                | SuccessSemantic::JsonReportsPackageLinked => {
                    format!("  [{}]", label(ctx, "plan.success_active"))
                }
                SuccessSemantic::Unknown => {
                    format!("  [{}]", label(ctx, "plan.success_unknown"))
                }
            };
            // Each word is quoted for a POSIX shell, because the plan invites
            // a person to type these lines: a program or argument taken from a
            // snapshot file could otherwise carry `$(...)` or `;` into their
            // shell (security review before 0.1.0, M1).
            let words = std::iter::once(&c.program)
                .chain(&c.argv)
                .map(|w| shell_word(&shown(w)))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(out, "       $ {words}{elevation}{success}{illustrative}");
        }
        for v in &step.verification {
            let _ = writeln!(out, "       ? {}", verification_line(ctx, v));
        }
        if let Some(decision) = &step.primary {
            primary_lines(ctx, decision, &mut out);
        }
        if let Some(write) = &step.write {
            write_lines(ctx, write, &mut out);
        }
        if step.kind == StepKind::ManualReview {
            let _ = writeln!(out, "       {}", label(ctx, "plan.stops_here"));
        }
    }
    // `plan.elevated_steps` is every step whose elevation is not `None`, which
    // is the conservative set and the right one for a machine-readable field and
    // for gating consent. Saying "these need administrator rights" about all of
    // it is a different claim: a step is in there because a provider fact is
    // *unknown* as often as because it is known to elevate, and telling someone
    // a read will ask for a password is how they learn to approve prompts
    // without reading them (INV-06, finding F-10).
    //
    // The split lives on the plan rather than here. A first version computed it
    // inline, which made two copies of the definition of "elevating" - and a
    // second copy of a definition is how the first one drifts.
    let required = plan.steps_requiring_elevation();
    let unknown = plan.steps_with_unknown_elevation();
    let joined = |v: &[u32]| {
        v.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !required.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "{}",
            ctx.messages.render(
                "plan.elevated_summary",
                &params(&[("steps", joined(&required))])
            )
        );
    }
    if !unknown.is_empty() {
        if required.is_empty() {
            let _ = writeln!(out);
        }
        let _ = writeln!(
            out,
            "{}",
            ctx.messages.render(
                "plan.unknown_elevation_summary",
                &params(&[("steps", joined(&unknown))])
            )
        );
    }
    out
}

/// The catalogue key for a machine's translation state.
///
/// An exhaustive `match` rather than a `Debug` rendering, so a new variant is a
/// compile error here instead of a Rust identifier in front of a person (F-20).
fn translation_key(value: Translation) -> &'static str {
    match value {
        Translation::Native => "translation.native",
        Translation::Translated => "translation.translated",
        Translation::Unknown => "translation.unknown",
    }
}

/// The catalogue key for a plan step's kind. Same reasoning as
/// [`translation_key`].
fn step_key(value: StepKind) -> &'static str {
    match value {
        StepKind::SnapshotBefore => "step.snapshot_before",
        StepKind::AddDestination => "step.add_destination",
        StepKind::VerifyDestination => "step.verify_destination",
        StepKind::SetPrimary => "step.set_primary",
        StepKind::WriteShim => "step.write_shim",
        StepKind::WritePathBlock => "step.write_path_block",
        StepKind::VerifyResolution => "step.verify_resolution",
        StepKind::RemoveSource => "step.remove_source",
        StepKind::VerifyRemoval => "step.verify_removal",
        StepKind::CleanupReview => "step.cleanup_review",
        StepKind::RecordHistory => "step.record_history",
        StepKind::ManualReview => "step.manual_review",
    }
}

/// The catalogue key for a mapping confidence. Same reasoning as
/// [`translation_key`]; F-20 listed three `{:?}` sites and missed the two that
/// render this one.
fn confidence_key(value: macportsbrew_domain::Confidence) -> &'static str {
    use macportsbrew_domain::Confidence;
    match value {
        Confidence::None => "confidence.none",
        Confidence::Ambiguous => "confidence.ambiguous",
        Confidence::Probable => "confidence.probable",
        Confidence::Strong => "confidence.strong",
        Confidence::Exact => "confidence.exact",
    }
}

/// The primary decision a `SET_PRIMARY` carries, rendered: every name it
/// echoes goes through [`shown`] (SR2-N6), and a refusal ends with the shell
/// check a person can make themselves (SR-15).
fn primary_lines(ctx: &Context, decision: &macportsbrew_domain::PrimaryDecision, out: &mut String) {
    use macportsbrew_domain::PrimaryDecision;
    let names = |set: &std::collections::BTreeSet<macportsbrew_domain::ExecutableName>| {
        set.iter()
            .map(|e| shown(e.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match decision {
        PrimaryDecision::NothingToChange { executables, .. } => {
            let _ = writeln!(
                out,
                "       = {}",
                ctx.messages.render(
                    "primary.nothing_to_change",
                    &params(&[("executables", names(executables))])
                )
            );
        }
        PrimaryDecision::NoExecutables => {
            let _ = writeln!(out, "       = {}", label(ctx, "primary.no_executables"));
        }
        PrimaryDecision::ShimPlanned { executables, .. } => {
            let _ = writeln!(
                out,
                "       = {}",
                ctx.messages.render(
                    "primary.shim_planned",
                    &params(&[("executables", names(executables))])
                )
            );
        }
        PrimaryDecision::Refused {
            reasons, package, ..
        } => {
            if let Some(reason) = package {
                let _ = writeln!(out, "       ! {}", label(ctx, primary_reason_key(*reason)));
            }
            for (executable, reason) in reasons {
                let _ = writeln!(
                    out,
                    "       ! {}",
                    ctx.messages.render(
                        "primary.refused_executable",
                        &params(&[
                            ("executable", shown(executable.as_str())),
                            ("reason", label(ctx, primary_reason_key(*reason))),
                        ])
                    )
                );
            }
            let _ = writeln!(out, "       {}", label(ctx, "primary.check_your_shell"));
        }
        PrimaryDecision::Unknown => {
            let _ = writeln!(out, "       ! {}", label(ctx, "primary.unknown"));
        }
    }
}

/// The catalogue key of a primary reason.
pub(crate) fn primary_reason_key(reason: macportsbrew_domain::PrimaryReason) -> &'static str {
    use macportsbrew_domain::PrimaryReason;
    match reason {
        PrimaryReason::ExecutablesUnknown => "primary.reason.executables_unknown",
        PrimaryReason::PrimaryMappingNotOneToOne => "primary.reason.primary_mapping_not_one_to_one",
        PrimaryReason::PrimaryResolutionUnknown => "primary.reason.primary_resolution_unknown",
        PrimaryReason::OwnedByAnotherPackage => "primary.reason.owned_by_another_package",
        PrimaryReason::NonProviderEntryWins => "primary.reason.non_provider_entry_wins",
        PrimaryReason::WinnerNotAuthoritative => "primary.reason.winner_not_authoritative",
        PrimaryReason::PrimaryNeedsShim => "primary.reason.primary_needs_shim",
        PrimaryReason::PrimaryDestinationNotInstalled => {
            "primary.reason.primary_destination_not_installed"
        }
        PrimaryReason::PrimaryUnpredictable => "primary.reason.primary_unpredictable",
        PrimaryReason::DestinationLacksExecutable => "primary.reason.destination_lacks_executable",
        PrimaryReason::SameDirectory => "primary.reason.same_directory",
        PrimaryReason::Unknown => "primary.reason.unknown",
    }
}

/// One verification check, rendered.
///
/// The two that carry data render it through the catalogue too, so a
/// translation decides where the executable name sits in the sentence rather
/// than this function deciding it in English.
fn verification_line(ctx: &Context, value: &VerificationCheck) -> String {
    match value {
        VerificationCheck::ProviderReportsActive => {
            label(ctx, "verification.provider_reports_active")
        }
        VerificationCheck::ProviderIntegrityCheck => {
            label(ctx, "verification.provider_integrity_check")
        }
        VerificationCheck::ExecutablesOwnedByDestination { executables }
            if executables.is_empty() =>
        {
            label(ctx, "verification.executables_owned_by_destination_none")
        }
        VerificationCheck::ExecutablesOwnedByDestination { executables } => ctx.messages.render(
            "verification.executables_owned_by_destination",
            &params(&[("executables", executables.join(", "))]),
        ),
        VerificationCheck::LivenessProbe { executable, argv } => ctx.messages.render(
            "verification.liveness_probe",
            &params(&[("executable", executable.clone()), ("argv", argv.join(" "))]),
        ),
        // Said at plan time: a removal passed over must not surprise anyone.
        VerificationCheck::LivenessProbeSkipped {
            executable: Some(executable),
            ..
        } => ctx.messages.render(
            "verification.liveness_probe_skipped",
            &params(&[("executable", executable.clone())]),
        ),
        VerificationCheck::LivenessProbeSkipped {
            executable: None, ..
        } => label(ctx, "verification.liveness_probe_skipped_none"),
        VerificationCheck::NoCrossProviderLinkage => {
            label(ctx, "verification.no_cross_provider_linkage")
        }
        VerificationCheck::PackageAbsent => label(ctx, "verification.package_absent"),
        VerificationCheck::PackageNewlyPresent => label(ctx, "verification.package_newly_present"),
        VerificationCheck::ResolvesTo {
            executable,
            provider,
            package,
        } => ctx.messages.render(
            "verification.resolves_to",
            &params(&[
                ("executable", shown(executable.as_str())),
                ("provider", shown(provider.as_str())),
                ("package", shown(package)),
            ]),
        ),
        VerificationCheck::Unknown => label(ctx, "verification.unknown"),
    }
}

/// `doctor`.
pub fn doctor(ctx: &Context, doc: &DoctorReport) -> String {
    let mut out = String::new();
    for f in &doc.findings {
        let sev = match f.severity {
            Severity::Ok => label(ctx, "doctor.ok"),
            Severity::Warning => label(ctx, "doctor.warning"),
            Severity::Error => label(ctx, "doctor.error"),
        };
        let _ = writeln!(out, "[{sev}] {}", ctx.messages.render_reason(&f.reason));
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "doctor.deep_not_in_this_build"));
    out
}

/// `migrate`, when there is nothing to move (INV-16).
pub fn nothing_to_move(
    ctx: &Context,
    package: &str,
    provider: &ProviderId,
    not_detected: &[ProviderId],
) -> String {
    let mut out = ctx.messages.render(
        "migrate.nothing_to_move",
        &params(&[
            ("package", package.to_string()),
            ("provider", provider.to_string()),
        ]),
    );
    out.push('\n');
    // DP-026: the answer stands, and says how far it could see.
    for other in not_detected {
        out.push_str(&ctx.messages.render(
            "migrate.nothing_to_move_not_detected",
            &params(&[
                ("provider", other.to_string()),
                ("package", package.to_string()),
            ]),
        ));
        out.push('\n');
    }
    out
}

/// `migrate` that keeps the source when history and a fresh capture show the
/// migration done (INV-16): nothing planned, nothing changed.
pub fn retained_run_done(
    ctx: &Context,
    package: &str,
    provider: &ProviderId,
    run_id: &str,
) -> String {
    let mut out = ctx.messages.render(
        "migrate.retained_run_done",
        &params(&[
            ("package", package.to_string()),
            ("provider", provider.to_string()),
            ("run", run_id.to_string()),
        ]),
    );
    out.push('\n');
    out
}

/// `migrate` that keeps the source, before the plan, when history had a record to
/// say something about and it was not enough: why the migration is planned
/// again rather than reported done. Exhaustive, with literal keys, so a new
/// reason is a compile error here and every key is seen rendered.
pub fn retained_run_not_recognised(ctx: &Context, why: &NotRecognised) -> String {
    let (key, run) = match why {
        NotRecognised::RecordNotConfirmed { run_id } => (
            "migrate.history_not_recognised.record_not_confirmed",
            Some(run_id),
        ),
        NotRecognised::LatestRunNotSuccess { run_id } => (
            "migrate.history_not_recognised.latest_run_not_success",
            Some(run_id),
        ),
        NotRecognised::LatestRunRemovedSource { run_id } => (
            "migrate.history_not_recognised.latest_run_removed_source",
            Some(run_id),
        ),
        NotRecognised::Tie => ("migrate.history_not_recognised.tie", None),
        NotRecognised::RecordFromTheFuture => (
            "migrate.history_not_recognised.record_from_the_future",
            None,
        ),
        NotRecognised::DestinationNotActive { run_id } => (
            "migrate.history_not_recognised.destination_not_active",
            Some(run_id),
        ),
        NotRecognised::PrimaryIsShim { run_id } => (
            "migrate.history_not_recognised.primary_is_shim",
            Some(run_id),
        ),
        NotRecognised::PrimaryNotConfirmed { run_id } => (
            "migrate.history_not_recognised.primary_not_confirmed",
            Some(run_id),
        ),
        NotRecognised::ExecutablesUnknown { run_id } => (
            "migrate.history_not_recognised.executables_unknown",
            Some(run_id),
        ),
    };
    let mut out = ctx
        .messages
        .render(key, &params(&[("run", run.cloned().unwrap_or_default())]));
    out.push_str("\n\n");
    out
}

/// `migrate`: the plan's digest, which `--yes --plan-digest` takes back to run
/// exactly this plan (work order 16 part E-4, DP-049 (a)). The digest ends its
/// line, so nothing copied with it is punctuation. The hint is for an input
/// that can be put to the gate at all (a recording or this machine, never a
/// snapshot file): `hint` says whether to add it.
pub fn plan_digest(
    ctx: &Context,
    digest: &macportsbrew_application::PlanDigest,
    hint: bool,
) -> String {
    let mut out = format!(
        "\n{}\n",
        ctx.messages.render(
            "migrate.plan_digest",
            &params(&[("digest", digest.to_string())])
        )
    );
    if hint {
        let _ = writeln!(out, "{}", label(ctx, "migrate.plan_digest_hint"));
    }
    out
}

/// `migrate`, after the plan digest, for a plan at the `REMOVAL` level only:
/// the removal's own digest, which `--removal-digest` takes back (work order
/// 16 part K, D5).
pub fn removal_digest(
    ctx: &Context,
    digest: &macportsbrew_application::RemovalDigest,
    hint: bool,
) -> String {
    let mut out = format!(
        "{}\n",
        ctx.messages.render(
            "migrate.removal_digest",
            &params(&[("digest", digest.to_string())])
        )
    );
    if hint {
        let _ = writeln!(out, "{}", label(ctx, "migrate.removal_digest_hint"));
    }
    out
}

/// `migrate` in render mode, after the plan: what would put it to the gate.
pub fn render_only(ctx: &Context) -> String {
    format!("\n{}\n", label(ctx, "migrate.render_only"))
}

/// `migrate`, `plan` and `analyze`, last: whether a provider may have been
/// changing the machine while it was read. Every answer this build gives says
/// "possibly inconsistent" and says why, and none claims a check that was not
/// made (`plan.v2.md`, obligation 5). The `match` is exhaustive, so a new
/// answer is a compile error here rather than an identifier in front of a
/// person. `status` and `list` do not end with it: their `--json` carries the
/// flag, but their human views are an overview and an inventory, not an
/// answer to act on (SE-015).
pub fn concurrency(ctx: &Context, activity: &ConcurrentProviderActivity) -> String {
    let line = match activity {
        ConcurrentProviderActivity::NotChecked => label(ctx, "concurrency.not_checked"),
        ConcurrentProviderActivity::Unknowable => label(ctx, "concurrency.unknowable"),
        ConcurrentProviderActivity::NoneObserved => label(ctx, "concurrency.none_observed"),
        ConcurrentProviderActivity::Observed { providers, .. } => ctx.messages.render(
            "concurrency.observed",
            &params(&[
                ("count", providers.len().to_string()),
                (
                    "providers",
                    providers
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ]),
        ),
        ConcurrentProviderActivity::NotDetermined { undetermined } => ctx.messages.render(
            "concurrency.not_determined",
            &params(&[
                ("count", undetermined.len().to_string()),
                (
                    "providers",
                    undetermined
                        .keys()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ]),
        ),
    };
    format!("\n{line}\n{}", cause_lines(ctx, activity))
}

/// What to do about each provider that could not be answered for.
fn cause_lines(ctx: &Context, activity: &ConcurrentProviderActivity) -> String {
    let mut text = String::new();
    if let ConcurrentProviderActivity::Observed { undetermined, .. }
    | ConcurrentProviderActivity::NotDetermined { undetermined } = activity
    {
        for (provider, cause) in undetermined {
            let cause = ctx.messages.render(
                undetermined_cause_key(*cause),
                &params(&[("provider", provider.to_string())]),
            );
            text.push_str("  ");
            text.push_str(&cause);
            text.push('\n');
        }
    }
    text
}

/// What stopped a run: the sample was taken immediately before a command, so it
/// says that, not when the machine was read.
fn locks_at_halt(ctx: &Context, activity: &ConcurrentProviderActivity) -> String {
    let line = match activity {
        ConcurrentProviderActivity::Observed { providers, .. } => {
            let providers = providers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            ctx.messages.render(
                "migrate.locks_at_halt.held",
                &params(&[("providers", providers)]),
            )
        }
        ConcurrentProviderActivity::NotDetermined { undetermined } => {
            let providers = undetermined
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            ctx.messages.render(
                "migrate.locks_at_halt.not_determined",
                &params(&[("providers", providers)]),
            )
        }
        ConcurrentProviderActivity::NotChecked
        | ConcurrentProviderActivity::Unknowable
        | ConcurrentProviderActivity::NoneObserved => {
            return cause_lines(ctx, activity);
        }
    };
    format!("  {line}\n{}", cause_lines(ctx, activity))
}

/// Whether `status` and `list`, which are overviews and do not otherwise carry
/// the flag in text, show this answer: a held lock or one that could not be
/// determined is something to act on before trusting the rest (04's MUST). An
/// input that could not look, or no held lock seen, adds nothing to an overview.
#[must_use]
pub fn an_overview_shows(activity: &ConcurrentProviderActivity) -> bool {
    match activity {
        ConcurrentProviderActivity::Observed { .. }
        | ConcurrentProviderActivity::NotDetermined { .. } => true,
        ConcurrentProviderActivity::NotChecked
        | ConcurrentProviderActivity::Unknowable
        | ConcurrentProviderActivity::NoneObserved => false,
    }
}

/// What to tell a person about each cause: what happened, and what to do.
fn undetermined_cause_key(cause: UndeterminedCause) -> &'static str {
    match cause {
        UndeterminedCause::Unresolved => "concurrency.cause.unresolved",
        UndeterminedCause::UnexpectedShape => "concurrency.cause.unexpected_shape",
        UndeterminedCause::OverBound => "concurrency.cause.over_bound",
        UndeterminedCause::Unreadable => "concurrency.cause.unreadable",
        UndeterminedCause::Changed => "concurrency.cause.changed",
        UndeterminedCause::ProviderBroken => "concurrency.cause.provider_broken",
    }
}

/// `migrate` in execute mode, after the plan: how the run ended, the gate's
/// refusals, what became of each step, and a read site's refusal.
///
/// Every sentence is the catalogue's, keyed by an exhaustive `match` over the
/// typed outcome, so a new variant is a compile error here rather than an
/// identifier in front of a person (F-20). The gate's refusals are rendered
/// from the gate's own typed list for this plan — the report keeps them only
/// as cleaned documents — and only by step number and kind, so no plan text
/// reaches this view; `--json` carries their fields, cleaned.
pub fn run_report(ctx: &Context, plan: &MigrationPlan, report: &RunReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out);
    let _ = writeln!(out, "{}", label(ctx, "migrate.execution_heading"));
    let _ = writeln!(out, "  {}", outcome_line(ctx, &report.outcome));
    for basis in &report.receipt.check_bases {
        let _ = writeln!(out, "  {}", label(ctx, basis_key(*basis)));
    }
    // Which provider and why, not only that a lock stopped the run.
    if let Some(activity) = &report.provider_locks_at_halt {
        out.push_str(&locks_at_halt(ctx, activity));
    }
    if matches!(report.outcome, RunOutcome::Refused { .. }) {
        for refusal in execution_refusals(plan).refusals() {
            let _ = writeln!(out, "    - {}", gate_refusal_line(ctx, refusal));
        }
        // What a person can do now, after the reasons: the plan above is the
        // product of this version (pass 10, truth sweep H5).
        let _ = writeln!(out);
        let _ = writeln!(out, "  {}", label(ctx, "migrate.by_hand"));
    }
    if !report.records.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", label(ctx, "migrate.steps_heading"));
        for record in &report.records {
            let _ = writeln!(
                out,
                "  {}. {}: {}",
                record.index,
                label(ctx, step_key(record.kind)),
                disposition_text(ctx, &record.disposition)
            );
        }
    }
    if let Some(refusal) = &report.refusal {
        let _ = writeln!(out, "  {}", site_refusal_line(ctx, refusal));
    }
    // What every run that handed a mutating step over prints, whatever its
    // outcome (04, "Undoing a migration"; slice 5, D16): the snapshot it took
    // first and the command that plans the way back - a partial success is
    // precisely when it is needed.
    if let Some(run_id) = &report.receipt.run_id {
        if let Some(snapshot) = &report.receipt.snapshot_file {
            let _ = writeln!(
                out,
                "  {}",
                ctx.messages.render(
                    "migrate.undo.snapshot",
                    &params(&[("snapshot", snapshot.clone())])
                )
            );
        }
        let _ = writeln!(
            out,
            "  {}",
            ctx.messages.render(
                "migrate.undo.command",
                &params(&[("run_id", run_id.clone())])
            )
        );
    }
    // What went wrong with the run's own history (slice 4, D8). Never an offer
    // to restore: a run whose record is not known to be durable has none.
    let remedy = match report.history_error {
        // Not known to be durable: the marker may be the only trace left, so
        // nothing here suggests removing it (slice 4 review, security 1).
        Some(ErrorId::Io) => {
            let key = match report.receipt.record_read_back {
                Some(ReadBackFailure::Failed) => "migrate.history.read_back_failed",
                Some(ReadBackFailure::Disagreed) => "migrate.history.read_back_disagreed",
                None => "migrate.history.not_durable",
            };
            let _ = writeln!(out, "  {}", label(ctx, key));
            "migrate.history.marker_is_the_only_trace"
        }
        Some(_) => {
            let key = if report.record_written {
                "migrate.history.marker_not_cleared"
            } else {
                "migrate.history.marker_not_cleared_no_record"
            };
            let _ = writeln!(out, "  {}", label(ctx, key));
            "migrate.history.marker_left"
        }
        None => "migrate.history.marker_left",
    };
    if let Some(run_id) = &report.marker_left {
        let _ = writeln!(
            out,
            "  {}",
            ctx.messages
                .render(remedy, &params(&[("run_id", run_id.clone())]))
        );
    }
    out
}

fn outcome_line(ctx: &Context, outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Completed => label(ctx, "migrate.outcome.completed"),
        RunOutcome::Refused { refusals } => ctx.messages.render(
            "migrate.outcome.refused",
            &params(&[("count", refusals.to_string())]),
        ),
        RunOutcome::Halted { step, reason } => ctx.messages.render(
            "migrate.outcome.halted",
            &params(&[
                ("step", step.to_string()),
                ("reason", halt_text(ctx, reason)),
            ]),
        ),
        RunOutcome::PartialSuccess {
            step,
            reason,
            unchecked,
        } => {
            let line = ctx.messages.render(
                "migrate.outcome.partial_success",
                &params(&[
                    ("step", step.to_string()),
                    ("reason", halt_text(ctx, reason)),
                ]),
            );
            if unchecked.is_empty() {
                line
            } else {
                format!("{line} {}", unchecked_list(ctx, unchecked))
            }
        }
        RunOutcome::CompletedWithUnchecked {
            unchecked,
            source_kept,
        } => {
            let key = if *source_kept {
                "migrate.outcome.completed_with_unchecked_source_kept"
            } else {
                "migrate.outcome.completed_with_unchecked"
            };
            format!("{} {}", label(ctx, key), unchecked_list(ctx, unchecked))
        }
    }
}

/// What could not be told, as a sentence. Never empty in a record that reaches
/// here; identifiers and validated names only.
fn unchecked_list(ctx: &Context, unchecked: &[UncheckedEntry]) -> String {
    let lines: Vec<String> = unchecked
        .iter()
        .map(|entry| {
            let check = label(ctx, destination_check_key(entry.check));
            let cause = label(ctx, unchecked_key(entry.cause));
            match &entry.executable {
                Some(executable) => ctx.messages.render(
                    "migrate.unchecked.about_executable",
                    &params(&[
                        ("check", check),
                        ("executable", shown(executable.as_str())),
                        ("cause", cause),
                    ]),
                ),
                None => ctx.messages.render(
                    "migrate.unchecked.about_package",
                    &params(&[("check", check), ("cause", cause)]),
                ),
            }
        })
        .collect();
    ctx.messages.render(
        "migrate.unchecked.list",
        &params(&[("list", lines.join("; "))]),
    )
}

fn destination_check_key(value: DestinationCheck) -> &'static str {
    check_key(match value {
        DestinationCheck::ProviderIntegrityCheck => CheckKind::ProviderIntegrityCheck,
        DestinationCheck::ExecutablesOwnedByDestination => CheckKind::ExecutablesOwnedByDestination,
        DestinationCheck::NoCrossProviderLinkage => CheckKind::NoCrossProviderLinkage,
        DestinationCheck::LivenessProbe => CheckKind::LivenessProbe,
    })
}

/// The catalogue key for what a check that held rests on. Exhaustive, so a basis
/// cannot reach a reader without its own sentence (R-25 finding 15).
fn basis_key(value: macportsbrew_domain::CheckBasis) -> &'static str {
    use macportsbrew_domain::CheckBasis;
    match value {
        CheckBasis::RecordedFileList => "migrate.basis.recorded_file_list",
        CheckBasis::GeneratedFileList => "migrate.basis.generated_file_list",
        CheckBasis::ReferencesExamined => "migrate.basis.references_examined",
        CheckBasis::NoLoadCommands => "migrate.basis.no_load_commands",
    }
}

fn unchecked_key(value: UncheckedCause) -> &'static str {
    match value {
        UncheckedCause::NotObserved => "migrate.unchecked.not_observed",
        UncheckedCause::NoCuratedProbe => "migrate.unchecked.no_curated_probe",
        UncheckedCause::NoExecutableToProbe => "migrate.unchecked.no_executable_to_probe",
        UncheckedCause::OwnershipNotTold => "migrate.unchecked.ownership_not_told",
        UncheckedCause::MalformedFile => "migrate.unchecked.malformed_file",
        UncheckedCause::ReadFailed => "migrate.unchecked.read_failed",
        UncheckedCause::FileListNotKnown => "migrate.unchecked.file_list_not_known",
        UncheckedCause::ListsOutsidePrefix => "migrate.unchecked.lists_outside_prefix",
        UncheckedCause::ListOverCap => "migrate.unchecked.list_over_cap",
        UncheckedCause::StatFailed => "migrate.unchecked.stat_failed",
        UncheckedCause::DependenciesNotTold => "migrate.unchecked.dependencies_not_told",
        UncheckedCause::EntryLeavesOwner => "migrate.unchecked.entry_leaves_owner",
        UncheckedCause::OwnerNotNamed => "migrate.unchecked.owner_not_named",
        UncheckedCause::DyldEnvironmentNotModelled => {
            "migrate.unchecked.dyld_environment_not_modelled"
        }
        UncheckedCause::FallbackUnderOtherPrefix => "migrate.unchecked.fallback_under_other_prefix",
        UncheckedCause::ProbeVersionNotQualified => "migrate.unchecked.probe_version_not_qualified",
        UncheckedCause::ProbeAsRoot => "migrate.unchecked.probe_as_root",
        UncheckedCause::ProbeLeafRefused => "migrate.unchecked.probe_leaf_refused",
        UncheckedCause::ProbeArgvNotTheRows => "migrate.unchecked.probe_argv_not_the_rows",
        UncheckedCause::ProbeArgvNotPermitted => "migrate.unchecked.probe_argv_not_permitted",
        UncheckedCause::ProbeEntryNotThePackages => {
            "migrate.unchecked.probe_entry_not_the_packages"
        }
        UncheckedCause::ProbeTargetNotThePackages => {
            "migrate.unchecked.probe_target_not_the_packages"
        }
        UncheckedCause::ProbeTargetModeRefused => "migrate.unchecked.probe_target_mode_refused",
        UncheckedCause::ProbeProgramExcluded => "migrate.unchecked.probe_program_excluded",
        UncheckedCause::ProbeTargetIsEnvScript => "migrate.unchecked.probe_target_is_env_script",
        UncheckedCause::ProbeTargetChanged => "migrate.unchecked.probe_target_changed",
        UncheckedCause::ProbeNotStarted => "migrate.unchecked.probe_not_started",
        UncheckedCause::ProbeTimedOut => "migrate.unchecked.probe_timed_out",
        UncheckedCause::ProbeLeftAProcess => "migrate.unchecked.probe_left_a_process",
        UncheckedCause::ProbeOutputOverCap => "migrate.unchecked.probe_output_over_cap",
        UncheckedCause::ProbeEndNotRead => "migrate.unchecked.probe_end_not_read",
        UncheckedCause::HeldVersionNotTold => "migrate.unchecked.held_version_not_told",
        UncheckedCause::FileNotExamined => "migrate.unchecked.file_not_examined",
        UncheckedCause::SpellingsDisagree => "migrate.unchecked.spellings_disagree",
        UncheckedCause::UnderUndetectedPrefix => "migrate.unchecked.under_undetected_prefix",
        UncheckedCause::RpathUnresolved => "migrate.unchecked.rpath_unresolved",
        UncheckedCause::InterpreterResolvedAtRunTime => {
            "migrate.unchecked.interpreter_resolved_at_run_time"
        }
        UncheckedCause::UnreadableFile => "migrate.unchecked.unreadable_file",
        UncheckedCause::WalkOverBound => "migrate.unchecked.walk_over_bound",
    }
}

fn check_failure_key(value: CheckFailure) -> &'static str {
    match value {
        CheckFailure::PathMissing => "migrate.check_failure.path_missing",
        CheckFailure::PathDangling => "migrate.check_failure.path_dangling",
        CheckFailure::DependencyMissing => "migrate.check_failure.dependency_missing",
        CheckFailure::NoInstallationRecord => "migrate.check_failure.no_installation_record",
        CheckFailure::NoPlacedEntry => "migrate.check_failure.no_placed_entry",
        CheckFailure::AnotherPackagesEntry => "migrate.check_failure.another_packages_entry",
        CheckFailure::EntryOfNoPackage => "migrate.check_failure.entry_of_no_package",
        CheckFailure::MoreThanOneVersion => "migrate.check_failure.more_than_one_version",
        CheckFailure::ActiveRecordDiffers => "migrate.check_failure.active_record_differs",
        CheckFailure::OwnerVersionDiffers => "migrate.check_failure.owner_version_differs",
        CheckFailure::LinksAnotherProvider => "migrate.check_failure.links_another_provider",
        CheckFailure::LinkPresentBeforeTheRun => {
            "migrate.check_failure.link_present_before_the_run"
        }
        CheckFailure::ProbeFailed => "migrate.check_failure.probe_failed",
    }
}

fn disposition_text(ctx: &Context, disposition: &Disposition) -> String {
    match disposition {
        Disposition::Verified { evidence } => ctx.messages.render(
            "migrate.disposition.verified",
            &params(&[("count", evidence.len().to_string())]),
        ),
        Disposition::VerifiedWithUnchecked {
            evidence,
            unchecked,
        } => ctx.messages.render(
            "migrate.disposition.verified_with_unchecked",
            &params(&[
                ("count", evidence.len().to_string()),
                ("unchecked", unchecked.len().to_string()),
            ]),
        ),
        Disposition::SourceKeptUnchecked => label(ctx, "migrate.disposition.source_kept_unchecked"),
        Disposition::NotPerformedInThisBuild => {
            label(ctx, "migrate.disposition.not_performed_in_this_build")
        }
        Disposition::SnapshotTaken => label(ctx, "migrate.disposition.snapshot_taken"),
        Disposition::RecordPendingReadBack => {
            label(ctx, "migrate.disposition.record_pending_read_back")
        }
        Disposition::NotDispatchedMutating => {
            label(ctx, "migrate.disposition.not_dispatched_mutating")
        }
        Disposition::Performed { ends } => ctx.messages.render(
            "migrate.disposition.performed",
            &params(&[("count", ends.len().to_string())]),
        ),
        Disposition::Halted { reason, .. } => ctx.messages.render(
            "migrate.disposition.halted",
            &params(&[("reason", halt_text(ctx, reason))]),
        ),
        Disposition::NotReached => label(ctx, "migrate.disposition.not_reached"),
        Disposition::NothingToChange => label(ctx, "migrate.disposition.nothing_to_change"),
        Disposition::Resolved {
            executables,
            path_differs,
        } => {
            let text = ctx.messages.render(
                "migrate.disposition.resolved",
                &params(&[(
                    "executables",
                    executables
                        .iter()
                        .map(|e| shown(e.as_str()))
                        .collect::<Vec<_>>()
                        .join(", "),
                )]),
            );
            if *path_differs {
                format!("{text}; {}", label(ctx, "migrate.path_differs"))
            } else {
                text
            }
        }
    }
}

/// A command position as a person counts it: the halt reason counts from 0.
fn command_number(command: usize) -> String {
    (command + 1).to_string()
}

fn halt_text(ctx: &Context, reason: &HaltReason) -> String {
    let command = |id: &str, n: usize| {
        ctx.messages
            .render(id, &params(&[("command", command_number(n))]))
    };
    match reason {
        HaltReason::ManualReview { step } => ctx.messages.render(
            "migrate.halt.manual_review",
            &params(&[("step", step.to_string())]),
        ),
        HaltReason::UnexecutedMutation => label(ctx, "migrate.halt.unexecuted_mutation"),
        HaltReason::DestinationCheckFailed {
            check,
            executable,
            cause,
        } => {
            let check = label(ctx, destination_check_key(*check));
            let cause = label(ctx, check_failure_key(*cause));
            match executable {
                Some(executable) => ctx.messages.render(
                    "migrate.halt.destination_check_failed_executable",
                    &params(&[
                        ("check", check),
                        ("executable", shown(executable.as_str())),
                        ("cause", cause),
                    ]),
                ),
                None => ctx.messages.render(
                    "migrate.halt.destination_check_failed",
                    &params(&[("check", check), ("cause", cause)]),
                ),
            }
        }
        HaltReason::SnapshotNotTaken => label(ctx, "migrate.halt.snapshot_not_taken"),
        HaltReason::NotPerformedInThisBuild => {
            label(ctx, "migrate.halt.not_performed_in_this_build")
        }
        HaltReason::SiteUnavailable { command: n } => command("migrate.halt.site_unavailable", *n),
        HaltReason::SiteRefused { command: n } => command("migrate.halt.site_refused", *n),
        HaltReason::TransportFailed { command: n, error } => ctx.messages.render(
            "migrate.halt.transport_failed",
            &params(&[
                ("command", command_number(*n)),
                ("code", error.exit_code().to_string()),
            ]),
        ),
        HaltReason::Expectation { command: n, error } => ctx.messages.render(
            "migrate.halt.expectation",
            &params(&[
                ("command", command_number(*n)),
                ("why", label(ctx, expectation_key(*error))),
            ]),
        ),
        HaltReason::VerificationFailed { command: n, cause } => ctx.messages.render(
            "migrate.halt.verification_failed",
            &params(&[
                ("command", command_number(*n)),
                ("cause", label(ctx, failure_key(*cause))),
            ]),
        ),
        HaltReason::ElevationNotNone { command: n } => {
            command("migrate.halt.elevation_not_none", *n)
        }
        HaltReason::Unevaluable {
            check: Some(check),
            why,
        } => ctx.messages.render(
            "migrate.halt.unevaluable_check",
            &params(&[
                ("check", label(ctx, check_key(*check))),
                ("why", label(ctx, unevaluable_key(*why))),
            ]),
        ),
        HaltReason::Unevaluable { check: None, why } => ctx.messages.render(
            "migrate.halt.unevaluable",
            &params(&[("why", label(ctx, unevaluable_key(*why)))]),
        ),
        HaltReason::RecordsDoNotMatchPlan => label(ctx, "migrate.halt.records_do_not_match_plan"),
        HaltReason::MutationFailed { command: n } => command("migrate.halt.mutation_failed", *n),
        HaltReason::MutationRefused { command: n } => command("migrate.halt.mutation_refused", *n),
        HaltReason::MutatingStepCarriesVerification => {
            label(ctx, "migrate.halt.mutating_step_carries_verification")
        }
        HaltReason::PreconditionFailed { command: n, why } => ctx.messages.render(
            "migrate.halt.precondition_failed",
            &params(&[
                ("command", command_number(*n)),
                ("why", label(ctx, precondition_key(*why))),
            ]),
        ),
        HaltReason::StateChanged { fact } => ctx.messages.render(
            "migrate.halt.state_changed",
            &params(&[("fact", label(ctx, state_fact_key(*fact)))]),
        ),
        HaltReason::ResolutionMismatch {
            executable,
            observed,
            path_differs,
        } => {
            let text = ctx.messages.render(
                "migrate.halt.resolution_mismatch",
                &params(&[
                    ("executable", shown(executable.as_str())),
                    ("observed", label(ctx, observed_key(*observed))),
                    // Quoted when the name needs it (security review, M-1).
                    ("check", shown(&executable.command_v())),
                ]),
            );
            if *path_differs {
                format!("{text}; {}", label(ctx, "migrate.path_differs"))
            } else {
                text
            }
        }
    }
}

fn observed_key(value: macportsbrew_application::ObservedWinner) -> &'static str {
    use macportsbrew_application::ObservedWinner;
    match value {
        ObservedWinner::NotOnPath => "migrate.observed.not_on_path",
        ObservedWinner::AnotherProvider => "migrate.observed.another_provider",
        ObservedWinner::AnotherPackage => "migrate.observed.another_package",
        ObservedWinner::NotAuthoritative => "migrate.observed.not_authoritative",
        ObservedWinner::NotAProviderFile => "migrate.observed.not_a_provider_file",
    }
}

fn precondition_key(why: Precondition) -> &'static str {
    match why {
        Precondition::NoProvider => "migrate.precondition.no_provider",
        Precondition::LockLost => "migrate.precondition.lock_lost",
        Precondition::ProviderLockHeld => "migrate.precondition.provider_lock_held",
        Precondition::ProviderLocksNotDetermined => {
            "migrate.precondition.provider_locks_not_determined"
        }
        Precondition::ConfigurationUnreadable => "migrate.precondition.configuration_unreadable",
        Precondition::ConfigurationDrift => "migrate.precondition.configuration_drift",
        Precondition::WrongProviderToken => "migrate.precondition.wrong_provider_token",
        Precondition::DestinationNotReverified => "migrate.precondition.destination_not_reverified",
        Precondition::WrongProgramToken => "migrate.precondition.wrong_program_token",
        Precondition::WrongConsentToken => "migrate.precondition.wrong_consent_token",
        Precondition::DependentsAppeared => "migrate.precondition.dependents_appeared",
        Precondition::DependentsUnreadable => "migrate.precondition.dependents_unreadable",
        Precondition::RemovalNotCleared => "migrate.precondition.removal_not_cleared",
    }
}

fn state_fact_key(fact: StateFact) -> &'static str {
    match fact {
        StateFact::ProviderState => "migrate.state_fact.provider_state",
        StateFact::ProviderLocation => "migrate.state_fact.provider_location",
        StateFact::ProviderCapability => "migrate.state_fact.provider_capability",
        StateFact::SourcePackage => "migrate.state_fact.source_package",
        StateFact::DestinationPackage => "migrate.state_fact.destination_package",
        StateFact::ReverseDependency => "migrate.state_fact.reverse_dependency",
        StateFact::Classification => "migrate.state_fact.classification",
        StateFact::PlanDiffers => "migrate.state_fact.plan_differs",
    }
}

fn expectation_key(value: ExpectationError) -> &'static str {
    match value {
        ExpectationError::StepNotInPlan => "migrate.expectation.step_not_in_plan",
        ExpectationError::CommandNotInStep => "migrate.expectation.command_not_in_step",
        ExpectationError::NotAVerificationStep => "migrate.expectation.not_a_verification_step",
        ExpectationError::PlaceholderCommand => "migrate.expectation.placeholder_command",
        ExpectationError::NotAProviderCommand => "migrate.expectation.not_a_provider_command",
        ExpectationError::UnrecognisedCheck => "migrate.expectation.unrecognised_check",
        ExpectationError::SuccessUnknown => "migrate.expectation.success_unknown",
        ExpectationError::WrongProvider => "migrate.expectation.wrong_provider",
        ExpectationError::SemanticNotValidForStep => {
            "migrate.expectation.semantic_not_valid_for_step"
        }
        ExpectationError::NoDestinationName => "migrate.expectation.no_destination_name",
        ExpectationError::UnsafePackageName => "migrate.expectation.unsafe_package_name",
        ExpectationError::ArgvDoesNotNameDestination => {
            "migrate.expectation.argv_does_not_name_destination"
        }
        ExpectationError::ArgvNamesAPackage => "migrate.expectation.argv_names_a_package",
    }
}

fn failure_key(value: FailureCause) -> &'static str {
    match value {
        FailureCause::DidNotFinish => "migrate.failure.did_not_finish",
        FailureCause::Truncated => "migrate.failure.truncated",
        FailureCause::NonZeroExit => "migrate.failure.non_zero_exit",
        FailureCause::EmptyOutput => "migrate.failure.empty_output",
        FailureCause::NameAbsent => "migrate.failure.name_absent",
        FailureCause::NamePresent => "migrate.failure.name_present",
        FailureCause::ActiveNotReported => "migrate.failure.active_not_reported",
        FailureCause::OutputShapeUnknown => "migrate.failure.output_shape_unknown",
    }
}

fn unevaluable_key(value: Unevaluable) -> &'static str {
    match value {
        Unevaluable::NoEvaluationForStepKind => "migrate.unevaluable.no_evaluation_for_step_kind",
        Unevaluable::NoCommand => "migrate.unevaluable.no_command",
        Unevaluable::NoCheck => "migrate.unevaluable.no_check",
        Unevaluable::CheckHasNoEvaluation => "migrate.unevaluable.check_has_no_evaluation",
        Unevaluable::NoPassingRead => "migrate.unevaluable.no_passing_read",
        Unevaluable::MissingRead => "migrate.unevaluable.missing_read",
        Unevaluable::PresenceBeforeUnknown => "migrate.unevaluable.presence_before_unknown",
        Unevaluable::PresentBeforeTheRun => "migrate.unevaluable.present_before_the_run",
        Unevaluable::ActiveAloneAfterAnInstall => {
            "migrate.unevaluable.active_alone_after_an_install"
        }
        Unevaluable::NotCertifiedHere => "migrate.unevaluable.not_certified_here",
        Unevaluable::ResolutionNotObserved => "migrate.unevaluable.resolution_not_observed",
        Unevaluable::WinnerIndexUnknown => "migrate.unevaluable.winner_index_unknown",
        Unevaluable::ContractIncomplete => "migrate.unevaluable.contract_incomplete",
        Unevaluable::AnswersDoNotMatchQuestions => {
            "migrate.unevaluable.answers_do_not_match_questions"
        }
    }
}

fn check_key(value: CheckKind) -> &'static str {
    match value {
        CheckKind::ProviderReportsActive => "migrate.check.provider_reports_active",
        CheckKind::ProviderIntegrityCheck => "migrate.check.provider_integrity_check",
        CheckKind::ExecutablesOwnedByDestination => {
            "migrate.check.executables_owned_by_destination"
        }
        CheckKind::LivenessProbe => "migrate.check.liveness_probe",
        CheckKind::LivenessProbeSkipped => "migrate.check.liveness_probe_skipped",
        CheckKind::NoCrossProviderLinkage => "migrate.check.no_cross_provider_linkage",
        CheckKind::PackageAbsent => "migrate.check.package_absent",
        CheckKind::PackageNewlyPresent => "migrate.check.package_newly_present",
        CheckKind::ResolvesTo => "migrate.check.resolves_to",
        CheckKind::Unknown => "migrate.check.unknown",
    }
}

fn steps_text(steps: &[u32]) -> String {
    steps
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn gate_refusal_line(ctx: &Context, refusal: &ExecutionRefusal) -> String {
    let step = |id: &str, step: u32| {
        ctx.messages
            .render(id, &params(&[("step", step.to_string())]))
    };
    let steps = |id: &str, steps: &[u32]| {
        ctx.messages
            .render(id, &params(&[("steps", steps_text(steps))]))
    };
    match refusal {
        ExecutionRefusal::SchemaVersionNotThisBuilds { found, expected } => ctx.messages.render(
            "migrate.refusal.schema_version_not_this_builds",
            &params(&[
                ("found", found.to_string()),
                ("expected", expected.to_string()),
            ]),
        ),
        ExecutionRefusal::Ordering => label(ctx, "migrate.refusal.ordering"),
        ExecutionRefusal::StepIndicesNotSequential => {
            label(ctx, "migrate.refusal.step_indices_not_sequential")
        }
        ExecutionRefusal::EmptyPlan => label(ctx, "migrate.refusal.empty_plan"),
        ExecutionRefusal::NoSnapshotBeforeFirstMutation { step: s } => {
            step("migrate.refusal.no_snapshot_before_first_mutation", *s)
        }
        ExecutionRefusal::NoRecordHistoryAtEnd => {
            label(ctx, "migrate.refusal.no_record_history_at_end")
        }
        ExecutionRefusal::MoreThanOneSnapshotBefore { steps: s } => {
            steps("migrate.refusal.more_than_one_snapshot_before", s)
        }
        ExecutionRefusal::MoreThanOneRecordHistory { steps: s } => {
            steps("migrate.refusal.more_than_one_record_history", s)
        }
        ExecutionRefusal::DestinationContractIncomplete { step: s } => {
            step("migrate.refusal.destination_contract_incomplete", *s)
        }
        ExecutionRefusal::ProbeIsNotTheTables { step: s } => {
            step("migrate.refusal.probe_is_not_the_tables", *s)
        }
        ExecutionRefusal::ManualReview { step: s } => step("migrate.refusal.manual_review", *s),
        ExecutionRefusal::Placeholder { steps: s } => steps("migrate.refusal.placeholder", s),
        ExecutionRefusal::UnrecognisedCheck { steps: s } => {
            steps("migrate.refusal.unrecognised_check", s)
        }
        ExecutionRefusal::CheckNotEvaluableInThisBuild { step: s, check } => ctx.messages.render(
            "migrate.refusal.check_not_evaluable_in_this_build",
            &params(&[
                ("step", s.to_string()),
                ("check", label(ctx, check_key(CheckKind::from(check)))),
            ]),
        ),
        ExecutionRefusal::VerificationAssertsNothing { step: s } => {
            step("migrate.refusal.verification_asserts_nothing", *s)
        }
        ExecutionRefusal::UnknownSuccess { steps: s } => {
            steps("migrate.refusal.unknown_success", s)
        }
        ExecutionRefusal::CommandOnStepThePlannerWritesNoneOn { step: s } => step(
            "migrate.refusal.command_on_step_the_planner_writes_none_on",
            *s,
        ),
        ExecutionRefusal::CommandIsNotThePlannersRead { step: s } => {
            step("migrate.refusal.command_is_not_the_planners_read", *s)
        }
        ExecutionRefusal::CheckHasNoAnsweringRead { step: s, check } => ctx.messages.render(
            "migrate.refusal.check_has_no_answering_read",
            &params(&[
                ("step", s.to_string()),
                ("check", label(ctx, check_key(CheckKind::from(check)))),
            ]),
        ),
        ExecutionRefusal::Expectation { step: s, error } => ctx.messages.render(
            "migrate.refusal.expectation",
            &params(&[
                ("step", s.to_string()),
                ("why", label(ctx, expectation_key(*error))),
            ]),
        ),
        ExecutionRefusal::SameProviderOnBothSides => {
            label(ctx, "migrate.refusal.same_provider_on_both_sides")
        }
        ExecutionRefusal::ElevationRequired { steps: s } => {
            steps("migrate.refusal.elevation_required", s)
        }
        ExecutionRefusal::ElevationUnknown { steps: s } => {
            steps("migrate.refusal.elevation_unknown", s)
        }
        ExecutionRefusal::MutationNotInThisBuild { step: s } => {
            step("migrate.refusal.mutation_not_in_this_build", *s)
        }
        ExecutionRefusal::PlanNotDryRunOnly => label(ctx, "migrate.refusal.plan_not_dry_run_only"),
        ExecutionRefusal::ProviderConfiguration { step: s, provider } => ctx.messages.render(
            "migrate.refusal.provider_configuration",
            &params(&[("step", s.to_string()), ("provider", provider.to_string())]),
        ),
        ExecutionRefusal::MutationIsNotThePlannersCommand { step: s } => {
            step("migrate.refusal.mutation_is_not_the_planners_command", *s)
        }
        ExecutionRefusal::MutationNotVerifiedAfter { step: s } => {
            step("migrate.refusal.mutation_not_verified_after", *s)
        }
        // Every executable name echoed goes through `shown` (SR2-N6).
        ExecutionRefusal::PrimaryNeedsShim {
            step: s,
            executables,
        } => ctx.messages.render(
            "migrate.refusal.primary_needs_shim",
            &params(&[
                ("step", s.to_string()),
                (
                    "executables",
                    executables
                        .iter()
                        .map(|e| shown(e.as_str()))
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ]),
        ),
        ExecutionRefusal::PrimaryRefused {
            step: s,
            reasons,
            package,
        } => {
            let mut why: Vec<String> = package
                .iter()
                .map(|r| label(ctx, primary_reason_key(*r)))
                .collect();
            why.extend(reasons.iter().map(|(e, r)| {
                ctx.messages.render(
                    "primary.refused_executable",
                    &params(&[
                        ("executable", shown(e.as_str())),
                        ("reason", label(ctx, primary_reason_key(*r))),
                    ]),
                )
            }));
            ctx.messages.render(
                "migrate.refusal.primary_refused",
                &params(&[("step", s.to_string()), ("reasons", why.join("; "))]),
            )
        }
        ExecutionRefusal::PrimaryDecisionMissing => {
            label(ctx, "migrate.refusal.primary_decision_missing")
        }
        ExecutionRefusal::ExecutableListsDisagree { step: s } => {
            step("migrate.refusal.executable_lists_disagree", *s)
        }
        ExecutionRefusal::RetentionDisagreesWithSteps => {
            label(ctx, "migrate.refusal.retention_disagrees_with_steps")
        }
        ExecutionRefusal::EntryDisagreesWithOwnership => {
            label(ctx, "migrate.refusal.entry_disagrees_with_ownership")
        }
    }
}

/// A read site's refusal, by its kind and the values it quotes, which the
/// report keeps cleaned (home redacted, controls escaped).
fn site_refusal_line(ctx: &Context, refusal: &RenderedRefusal) -> String {
    let value = |name: &str| refusal.values.get(name).cloned().unwrap_or_default();
    let step = refusal.step.to_string();
    match refusal.refusal {
        SiteRefusalKind::NotAProviderCommand => ctx.messages.render(
            "migrate.site.not_a_provider_command",
            &params(&[("step", step)]),
        ),
        SiteRefusalKind::UnsafePrefix => ctx.messages.render(
            "migrate.site.unsafe_prefix",
            &params(&[("step", step), ("prefix", value("prefix"))]),
        ),
        SiteRefusalKind::ProgramDisagrees => ctx.messages.render(
            "migrate.site.program_disagrees",
            &params(&[
                ("step", step),
                ("planned", value("planned")),
                ("derived", value("derived")),
            ]),
        ),
        SiteRefusalKind::NotAPermittedRead => ctx.messages.render(
            "migrate.site.not_a_permitted_read",
            &params(&[("step", step), ("argv", value("argv"))]),
        ),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_overview_shows_only_what_there_is_to_act_on() {
        use macportsbrew_domain::{ProviderId, UndeterminedCause as C};
        use std::collections::{BTreeMap, BTreeSet};
        use ConcurrentProviderActivity as A;
        let a = ProviderId::new("a");
        assert!(an_overview_shows(&A::Observed {
            providers: BTreeSet::from([a.clone()]),
            undetermined: BTreeMap::new(),
        }));
        assert!(an_overview_shows(&A::NotDetermined {
            undetermined: BTreeMap::from([(a, C::Changed)]),
        }));
        for quiet in [A::NoneObserved, A::Unknowable, A::NotChecked] {
            assert!(!an_overview_shows(&quiet), "{quiet:?}");
        }
    }

    /// An empty list renders no dangling `when read: `, in either catalogue.
    #[test]
    fn an_empty_executable_list_leaves_no_dangling_clause() {
        for locale in ["en", "pt-BR"] {
            let messages =
                crate::i18n::Messages::for_locale(&crate::i18n::resolve(Some(locale), None));
            let none = messages.render(
                "verification.executables_owned_by_destination_none",
                &std::collections::BTreeMap::new(),
            );
            assert!(!none.trim_end().ends_with(':'), "{locale}: {none}");
            assert!(!none.contains("{executables}"), "{locale}: {none}");
        }
    }

    #[test]
    fn an_empty_list_renders_its_own_line() {
        let ctx = context();
        let line = super::verification_line(
            &ctx,
            &VerificationCheck::ExecutablesOwnedByDestination {
                executables: Vec::new(),
            },
        );
        assert!(!line.trim_end().ends_with(':'), "{line}");
    }

    #[test]
    fn a_plan_word_is_quoted_unless_no_shell_would_read_it_specially() {
        use super::shell_word;
        assert_eq!(shell_word("/opt/local/bin/port"), "/opt/local/bin/port");
        assert_eq!(shell_word("--versions"), "--versions");
        assert_eq!(shell_word("python@3.12"), "python@3.12");
        assert_eq!(
            shell_word("/opt/x $(touch y)/bin/port"),
            "'/opt/x $(touch y)/bin/port'"
        );
        assert_eq!(shell_word("a;b"), "'a;b'");
        assert_eq!(shell_word("it's"), "'it'\\''s'");
        assert_eq!(shell_word(""), "''");
        assert_eq!(shell_word("=ls"), "'=ls'");
        assert_eq!(shell_word("a=b"), "a=b");
    }
    use super::*;
    use crate::executor::{RenderedRefusal, RunReport, SiteRefusalKind};
    use clap::Parser;
    use macportsbrew_application::StepRecord;
    use macportsbrew_domain::ErrorId;

    /// A context over the committed live capture; nothing here reads this
    /// machine. A capture, not a recording: a replayed source row cannot answer
    /// the service question, so no plan is built from one (DP-032, part D).
    fn context() -> Context {
        context_in("en")
    }

    /// [`context`], rendering in `language`.
    fn context_in(language: &str) -> Context {
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/snapshots/both-providers-intel-macos26-live.json"
        );
        let cli = super::super::Cli::parse_from([
            "macportsbrew",
            "--language",
            language,
            "--from-snapshot",
            fixture,
            "--today",
            "2026-09-02",
            "status",
        ]);
        Context::build(&cli, &mut Vec::new()).expect("the capture builds a context")
    }

    /// One instance of every refusal the execution gate can give.
    ///
    /// `position` is an exhaustive `match`, so a new variant fails to compile
    /// here until it is added to the list; the test below checks that every
    /// position is filled exactly once (spec-guardian, part D review).
    fn every_gate_refusal() -> Vec<ExecutionRefusal> {
        use macportsbrew_domain::{ExpectationError, VerificationCheck};
        fn position(refusal: &ExecutionRefusal) -> usize {
            match refusal {
                ExecutionRefusal::SchemaVersionNotThisBuilds { .. } => 0,
                ExecutionRefusal::Ordering => 1,
                ExecutionRefusal::StepIndicesNotSequential => 2,
                ExecutionRefusal::EmptyPlan => 3,
                ExecutionRefusal::NoSnapshotBeforeFirstMutation { .. } => 4,
                ExecutionRefusal::NoRecordHistoryAtEnd => 5,
                ExecutionRefusal::MoreThanOneSnapshotBefore { .. } => 6,
                ExecutionRefusal::MoreThanOneRecordHistory { .. } => 7,
                ExecutionRefusal::ManualReview { .. } => 8,
                ExecutionRefusal::Placeholder { .. } => 9,
                ExecutionRefusal::UnrecognisedCheck { .. } => 10,
                ExecutionRefusal::CheckNotEvaluableInThisBuild { .. } => 11,
                ExecutionRefusal::VerificationAssertsNothing { .. } => 12,
                ExecutionRefusal::UnknownSuccess { .. } => 13,
                ExecutionRefusal::CommandOnStepThePlannerWritesNoneOn { .. } => 14,
                ExecutionRefusal::CommandIsNotThePlannersRead { .. } => 15,
                ExecutionRefusal::Expectation { .. } => 16,
                ExecutionRefusal::SameProviderOnBothSides => 17,
                ExecutionRefusal::ElevationRequired { .. } => 18,
                ExecutionRefusal::ElevationUnknown { .. } => 19,
                ExecutionRefusal::MutationNotInThisBuild { .. } => 20,
                ExecutionRefusal::PlanNotDryRunOnly => 21,
                ExecutionRefusal::ProviderConfiguration { .. } => 22,
                ExecutionRefusal::MutationIsNotThePlannersCommand { .. } => 23,
                ExecutionRefusal::MutationNotVerifiedAfter { .. } => 24,
                ExecutionRefusal::CheckHasNoAnsweringRead { .. } => 25,
                ExecutionRefusal::PrimaryNeedsShim { .. } => 26,
                ExecutionRefusal::PrimaryRefused { .. } => 27,
                ExecutionRefusal::PrimaryDecisionMissing => 28,
                ExecutionRefusal::ExecutableListsDisagree { .. } => 29,
                ExecutionRefusal::DestinationContractIncomplete { .. } => 30,
                ExecutionRefusal::ProbeIsNotTheTables { .. } => 31,
                ExecutionRefusal::RetentionDisagreesWithSteps => 32,
                ExecutionRefusal::EntryDisagreesWithOwnership => 33,
            }
        }
        const VARIANTS: usize = 34;
        let all = vec![
            ExecutionRefusal::SchemaVersionNotThisBuilds {
                found: 2,
                expected: 1,
            },
            ExecutionRefusal::Ordering,
            ExecutionRefusal::StepIndicesNotSequential,
            ExecutionRefusal::EmptyPlan,
            ExecutionRefusal::NoSnapshotBeforeFirstMutation { step: 2 },
            ExecutionRefusal::NoRecordHistoryAtEnd,
            ExecutionRefusal::MoreThanOneSnapshotBefore { steps: vec![1, 4] },
            ExecutionRefusal::MoreThanOneRecordHistory { steps: vec![7, 8] },
            ExecutionRefusal::ManualReview { step: 3 },
            ExecutionRefusal::Placeholder { steps: vec![2] },
            ExecutionRefusal::UnrecognisedCheck { steps: vec![3] },
            ExecutionRefusal::CheckNotEvaluableInThisBuild {
                step: 4,
                check: VerificationCheck::ProviderReportsActive,
            },
            ExecutionRefusal::VerificationAssertsNothing { step: 3 },
            ExecutionRefusal::UnknownSuccess { steps: vec![2, 6] },
            ExecutionRefusal::CommandOnStepThePlannerWritesNoneOn { step: 1 },
            ExecutionRefusal::CommandIsNotThePlannersRead { step: 3 },
            ExecutionRefusal::Expectation {
                step: 3,
                error: ExpectationError::NoDestinationName,
            },
            ExecutionRefusal::SameProviderOnBothSides,
            ExecutionRefusal::ElevationRequired { steps: vec![2] },
            ExecutionRefusal::ElevationUnknown { steps: vec![6] },
            ExecutionRefusal::MutationNotInThisBuild { step: 2 },
            ExecutionRefusal::PlanNotDryRunOnly,
            ExecutionRefusal::ProviderConfiguration {
                step: 2,
                provider: ProviderId::new("macports"),
            },
            ExecutionRefusal::MutationIsNotThePlannersCommand { step: 2 },
            ExecutionRefusal::MutationNotVerifiedAfter { step: 6 },
            ExecutionRefusal::CheckHasNoAnsweringRead {
                step: 5,
                check: VerificationCheck::PackageAbsent,
            },
            ExecutionRefusal::PrimaryNeedsShim {
                step: 4,
                executables: vec![macportsbrew_domain::ExecutableName::parse("htop").unwrap()],
            },
            ExecutionRefusal::PrimaryRefused {
                step: 4,
                reasons: [(
                    macportsbrew_domain::ExecutableName::parse("m4").unwrap(),
                    macportsbrew_domain::PrimaryReason::NonProviderEntryWins,
                )]
                .into_iter()
                .collect(),
                package: None,
            },
            ExecutionRefusal::PrimaryDecisionMissing,
            ExecutionRefusal::ExecutableListsDisagree { step: 5 },
            ExecutionRefusal::DestinationContractIncomplete { step: 3 },
            ExecutionRefusal::ProbeIsNotTheTables { step: 3 },
            ExecutionRefusal::RetentionDisagreesWithSteps,
            ExecutionRefusal::EntryDisagreesWithOwnership,
        ];
        let mut filled = [false; VARIANTS];
        for refusal in &all {
            let at = position(refusal);
            assert!(!filled[at], "variant {at} listed twice");
            filled[at] = true;
        }
        assert!(
            filled.iter().all(|f| *f),
            "a variant is missing: {filled:?}"
        );
        all
    }

    #[test]
    fn every_gate_refusal_is_a_catalogue_sentence_in_every_shipped_locale() {
        // `run_report` renders the gate's refusals for the plan in front of it,
        // and no plan this build writes reaches most of them; so each variant
        // is rendered directly, in English and in Brazilian Portuguese.
        let refusals = every_gate_refusal();
        let en = context_in("en");
        let pt = context_in("pt-BR");
        let mut seen_en = Vec::new();
        for refusal in &refusals {
            let english = gate_refusal_line(&en, refusal);
            let portuguese = gate_refusal_line(&pt, refusal);
            for (tag, line) in [("en", &english), ("pt-BR", &portuguese)] {
                assert!(
                    !line.trim().is_empty(),
                    "{tag}: {refusal:?} renders nothing"
                );
                for raw in ["migrate.", "{", "}", "refusal."] {
                    assert!(!line.contains(raw), "{tag}: {raw:?} in {line:?}");
                }
            }
            assert_ne!(english, portuguese, "{refusal:?} is not translated");
            assert!(
                !seen_en.contains(&english),
                "{refusal:?} shares its sentence with another refusal: {english:?}"
            );
            seen_en.push(english);
        }
        assert!(
            en.messages.missing().is_empty(),
            "{:?}",
            en.messages.missing()
        );
        assert!(
            pt.messages.missing().is_empty(),
            "{:?}",
            pt.messages.missing()
        );
        // The values a refusal quotes reach the sentence.
        let schema = gate_refusal_line(&en, &refusals[0]);
        assert!(schema.contains('2') && schema.contains('1'), "{schema}");
        let steps = gate_refusal_line(&pt, &refusals[6]);
        assert!(steps.contains('1') && steps.contains('4'), "{steps}");
        let provider = gate_refusal_line(&pt, &refusals[22]);
        assert!(provider.contains("macports"), "{provider}");
    }

    /// R-25 finding 1: a list generated from the disk cannot notice a missing
    /// file, so its sentence says so and never claims every file is present, in
    /// either locale.
    #[test]
    fn the_generated_basis_never_renders_a_completeness_claim() {
        let en = include_str!("../../../../locales/en.toml");
        let pt = include_str!("../../../../locales/pt-BR.toml");
        let value = |text: &str, key: &str| {
            text.lines()
                .find(|l| l.starts_with(&format!("\"{key}\"")))
                .map(str::to_owned)
                .expect(key)
        };
        let generated = "migrate.basis.generated_file_list";
        let english = value(en, generated);
        assert!(!english.contains("every file"), "{english}");
        assert!(english.contains("would not be noticed"), "{english}");
        let portuguese = value(pt, generated);
        assert!(!portuguese.contains("todos os arquivos"), "{portuguese}");
        assert!(portuguese.contains("não seria notado"), "{portuguese}");
    }

    /// One thing a `VERIFY_DESTINATION` could not tell.
    fn unchecked_entry() -> macportsbrew_domain::UncheckedEntry {
        macportsbrew_domain::UncheckedEntry {
            check: macportsbrew_domain::DestinationCheck::LivenessProbe,
            executable: Some(macportsbrew_domain::ExecutableName::parse("htop").unwrap()),
            cause: macportsbrew_domain::UncheckedCause::NoCuratedProbe,
        }
    }

    /// Every halt reason the run loop can record.
    fn every_halt() -> Vec<HaltReason> {
        let mut out = vec![
            HaltReason::ManualReview { step: 9 },
            HaltReason::UnexecutedMutation,
            HaltReason::NotPerformedInThisBuild,
            HaltReason::SiteUnavailable { command: 0 },
            HaltReason::SiteRefused { command: 0 },
            HaltReason::TransportFailed {
                command: 0,
                error: ErrorId::ProviderTimeout,
            },
            HaltReason::ElevationNotNone { command: 1 },
            HaltReason::RecordsDoNotMatchPlan,
        ];
        for error in [
            ExpectationError::StepNotInPlan,
            ExpectationError::CommandNotInStep,
            ExpectationError::NotAVerificationStep,
            ExpectationError::PlaceholderCommand,
            ExpectationError::NotAProviderCommand,
            ExpectationError::UnrecognisedCheck,
            ExpectationError::SuccessUnknown,
            ExpectationError::WrongProvider,
            ExpectationError::SemanticNotValidForStep,
            ExpectationError::NoDestinationName,
            ExpectationError::UnsafePackageName,
            ExpectationError::ArgvDoesNotNameDestination,
            ExpectationError::ArgvNamesAPackage,
        ] {
            out.push(HaltReason::Expectation { command: 0, error });
        }
        for cause in [
            FailureCause::DidNotFinish,
            FailureCause::Truncated,
            FailureCause::NonZeroExit,
            FailureCause::EmptyOutput,
            FailureCause::NameAbsent,
            FailureCause::NamePresent,
            FailureCause::ActiveNotReported,
            FailureCause::OutputShapeUnknown,
        ] {
            out.push(HaltReason::VerificationFailed { command: 0, cause });
        }
        let whys = [
            Unevaluable::NoEvaluationForStepKind,
            Unevaluable::NoCommand,
            Unevaluable::NoCheck,
            Unevaluable::CheckHasNoEvaluation,
            Unevaluable::NoPassingRead,
            Unevaluable::MissingRead,
            Unevaluable::PresenceBeforeUnknown,
            Unevaluable::PresentBeforeTheRun,
            Unevaluable::ActiveAloneAfterAnInstall,
        ];
        let checks = [
            CheckKind::ProviderReportsActive,
            CheckKind::ProviderIntegrityCheck,
            CheckKind::ExecutablesOwnedByDestination,
            CheckKind::LivenessProbe,
            CheckKind::LivenessProbeSkipped,
            CheckKind::NoCrossProviderLinkage,
            CheckKind::PackageAbsent,
            CheckKind::PackageNewlyPresent,
            CheckKind::Unknown,
        ];
        for (why, check) in whys.iter().zip(checks.iter()) {
            out.push(HaltReason::Unevaluable {
                check: Some(*check),
                why: *why,
            });
            out.push(HaltReason::Unevaluable {
                check: None,
                why: *why,
            });
        }
        // Work order 16 part H: the destination's answers and what they halt.
        for why in [
            Unevaluable::ContractIncomplete,
            Unevaluable::AnswersDoNotMatchQuestions,
        ] {
            out.push(HaltReason::Unevaluable { check: None, why });
        }
        for (check, cause) in [
            (
                macportsbrew_domain::DestinationCheck::ProviderIntegrityCheck,
                macportsbrew_domain::CheckFailure::NoInstallationRecord,
            ),
            (
                macportsbrew_domain::DestinationCheck::ExecutablesOwnedByDestination,
                macportsbrew_domain::CheckFailure::AnotherPackagesEntry,
            ),
            (
                macportsbrew_domain::DestinationCheck::NoCrossProviderLinkage,
                macportsbrew_domain::CheckFailure::LinksAnotherProvider,
            ),
            (
                macportsbrew_domain::DestinationCheck::LivenessProbe,
                macportsbrew_domain::CheckFailure::ProbeFailed,
            ),
        ] {
            out.push(HaltReason::DestinationCheckFailed {
                check,
                executable: None,
                cause,
            });
        }
        out
    }

    #[test]
    fn every_sentence_of_a_run_report_comes_from_the_catalogue() {
        // S5 owed this: a run's report rendered through the catalogue, with
        // no identifier and no placeholder reaching a person. A run past the
        // gate is unreachable from the binary, so this renders one directly.
        let ctx = context();
        let plan = macportsbrew_application::build_plan(
            &ctx.snapshot,
            &ctx.policy,
            &macportsbrew_application::AnalysisOptions {
                today: ctx.today.clone(),
                ..Default::default()
            },
            &macportsbrew_application::PlanRequest {
                package: "htop".into(),
                to: ProviderId::new("macports"),
                source: macportsbrew_application::SourceFate::Remove,
            },
            &macportsbrew_adapters::registry::known_provider_ids(),
        )
        .expect("a plan");
        let mut records = Vec::new();
        for (i, reason) in every_halt().into_iter().enumerate() {
            let index = u32::try_from(i).expect("small");
            records.push(StepRecord {
                index,
                kind: StepKind::VerifyDestination,
                disposition: Disposition::Halted {
                    ends: Vec::new(),
                    reason,
                    evidence: Vec::new(),
                },
            });
        }
        for disposition in [
            Disposition::Verified {
                evidence: Vec::new(),
            },
            Disposition::NotPerformedInThisBuild,
            Disposition::NotDispatchedMutating,
            Disposition::NotReached,
            Disposition::VerifiedWithUnchecked {
                evidence: Vec::new(),
                unchecked: vec![unchecked_entry()],
            },
            Disposition::SourceKeptUnchecked,
        ] {
            records.push(StepRecord {
                index: 0,
                kind: StepKind::SnapshotBefore,
                disposition,
            });
        }
        let mut outcomes = vec![
            RunOutcome::Completed,
            RunOutcome::Refused { refusals: 1 },
            RunOutcome::CompletedWithUnchecked {
                unchecked: vec![unchecked_entry()],
                source_kept: true,
            },
            RunOutcome::CompletedWithUnchecked {
                unchecked: vec![unchecked_entry()],
                source_kept: false,
            },
        ];
        for reason in every_halt() {
            outcomes.push(RunOutcome::Halted {
                step: 3,
                reason: reason.clone(),
            });
            outcomes.push(RunOutcome::PartialSuccess {
                step: 3,
                reason: reason.clone(),
                unchecked: Vec::new(),
            });
            outcomes.push(RunOutcome::PartialSuccess {
                step: 3,
                reason,
                unchecked: vec![unchecked_entry()],
            });
        }
        let mut text = String::new();
        for (kind, values) in [
            (SiteRefusalKind::NotAProviderCommand, vec![]),
            (SiteRefusalKind::UnsafePrefix, vec![("prefix", "/x")]),
            (
                SiteRefusalKind::ProgramDisagrees,
                vec![("planned", "/a/p"), ("derived", "/b/p")],
            ),
            (SiteRefusalKind::NotAPermittedRead, vec![("argv", "a b")]),
        ] {
            for outcome in &outcomes {
                let report = RunReport {
                    provider_locks_at_halt: None,
                    outcome: outcome.clone(),
                    records: records.clone(),
                    refusal: Some(RenderedRefusal {
                        step: 3,
                        refusal: kind,
                        values: values.iter().map(|(k, v)| (*k, (*v).to_string())).collect(),
                        text: String::new(),
                    }),
                    gate_refusals: Vec::new(),
                    history_error: None,
                    marker_left: None,
                    record_written: false,
                    receipt: crate::executor::RunReceipt::default(),
                };
                text.push_str(&run_report(&ctx, &plan, &report));
            }
        }
        assert!(
            ctx.messages.missing().is_empty(),
            "{:?}",
            ctx.messages.missing()
        );
        for raw in ["migrate.", "{", "}", "_"] {
            assert!(!text.contains(raw), "{raw:?} reached the user:\n{text}");
        }
    }

    #[test]
    fn echoed_names_go_through_escape_hostile() {
        // SR2-N6: every executable name the primary decision and its refusals
        // echo goes through `shown`. A hostile character never becomes a name
        // (the class `ExecutableName` shares with capture), so what can reach
        // a line is a name a shell might read specially but a terminal shows
        // as written: each must appear verbatim, and no line may carry a
        // hostile character unescaped.
        use macportsbrew_domain::{
            escape_hostile, ExecutableName, PrimaryDecision, PrimaryReason, CHARACTER_SAMPLES,
        };
        for &(c, class) in CHARACTER_SAMPLES {
            if class.is_some() {
                assert!(
                    ExecutableName::parse(&format!("a{c}b")).is_err(),
                    "{:?} became an executable name",
                    c.escape_unicode().to_string()
                );
            }
        }
        let odd = ["$(id)", "a b", "x`y`", "naïve", "c++", "x;y"];
        let names: std::collections::BTreeSet<ExecutableName> = odd
            .iter()
            .map(|n| ExecutableName::parse(n).expect("admissible"))
            .collect();
        let ctx = context();
        let mut lines = Vec::new();
        for decision in [
            PrimaryDecision::NothingToChange {
                executables: names.clone(),
                path_used: Vec::new(),
            },
            PrimaryDecision::Refused {
                executables: names.clone(),
                reasons: names
                    .iter()
                    .map(|n| (n.clone(), PrimaryReason::NonProviderEntryWins))
                    .collect(),
                package: None,
                path_used: Vec::new(),
            },
        ] {
            let mut out = String::new();
            primary_lines(&ctx, &decision, &mut out);
            lines.push(out);
        }
        lines.push(gate_refusal_line(
            &ctx,
            &ExecutionRefusal::PrimaryNeedsShim {
                step: 4,
                executables: names.iter().cloned().collect(),
            },
        ));
        lines.push(gate_refusal_line(
            &ctx,
            &ExecutionRefusal::PrimaryRefused {
                step: 4,
                reasons: names
                    .iter()
                    .map(|n| (n.clone(), PrimaryReason::PrimaryNeedsShim))
                    .collect(),
                package: None,
            },
        ));
        for text in &lines {
            for line in text.lines() {
                assert_eq!(
                    escape_hostile(line),
                    line,
                    "a hostile character in:\n{line}"
                );
            }
            let line = text;
            for name in odd {
                assert!(
                    line.contains(name),
                    "{name:?} is not shown as written:\n{line}"
                );
            }
        }
    }

    #[test]
    fn a_command_v_check_quotes_a_name_a_shell_would_read() {
        // Security review of F-3, M-1: `reason.verify_resolution` and
        // `migrate.halt.resolution_mismatch` tell a person to run `command -v`.
        // The name class admits `;`, `$`, a backquote and spaces, so a name
        // such as `x;y` or `$(id)` must reach the line quoted, one check per
        // name, in both shipped locales.
        use macportsbrew_domain::{command_v_checks, ExecutableName, Reason};
        let names: Vec<ExecutableName> = ["x;y", "$(id)", "htop"]
            .iter()
            .map(|n| ExecutableName::parse(n).unwrap())
            .collect();
        for language in ["en", "pt-BR"] {
            let ctx = context_in(language);
            let reason = ctx.messages.render_reason(
                &Reason::new("reason.verify_resolution").with("checks", &command_v_checks(&names)),
            );
            let mut lines = vec![reason.clone()];
            for name in &names {
                lines.push(halt_text(
                    &ctx,
                    &HaltReason::ResolutionMismatch {
                        executable: name.clone(),
                        observed: macportsbrew_application::ObservedWinner::NotOnPath,
                        path_differs: false,
                    },
                ));
            }
            assert!(
                reason.contains("`command -v 'x;y'`"),
                "{language}: {reason}"
            );
            assert!(
                reason.contains("`command -v '$(id)'`"),
                "{language}: {reason}"
            );
            assert!(reason.contains("`command -v htop`"), "{language}: {reason}");
            for line in &lines {
                for unquoted in ["command -v x;y", "command -v $(id)", "command -v x;y, "] {
                    assert!(!line.contains(unquoted), "{language}: {line}");
                }
                assert!(
                    !line.contains('{'),
                    "{language}: a placeholder left: {line}"
                );
            }
            assert!(
                lines[1].contains("`command -v 'x;y'`"),
                "{language}: {}",
                lines[1]
            );
            assert!(
                lines[2].contains("`command -v '$(id)'`"),
                "{language}: {}",
                lines[2]
            );
        }
    }
}
