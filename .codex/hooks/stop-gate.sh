#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# GENERATED FILE - do not edit.
#
# Generated from .claude/hooks/stop-gate.sh by scripts/generate-codex-layer.sh.
# `.claude/` is the source of truth (DP-018); edit there and regenerate.
# A `validate.sh` stage fails when this file and its source disagree.
#
# Stop. The definition-of-done gate.
#
# Anthropic's own guidance for agentic coding is "give Claude a way to check its
# work". Prose in a prompt is not a way; a hook that refuses to let the turn end
# is. A block hands the reason back to the agent, which then fixes the problem
# instead of reporting success. The form is the documented one: exit 0 with
# {"decision":"block","reason":...} on stdout for Claude Code. (Exit 2 with the
# reason on stderr was used before 2026-10-18; a stderr text that reads like a
# missing-file report is treated as a non-blocking error, and compiler output
# often does.) Under GitHub Actions the same script exits 1 after the block so
# the Repository gate step fails (SE-116). The reason is also written to
# stderr, for the log.
#
# Rules for what belongs here:
#   - Only objective, machine-checkable failures block. Judgement calls warn.
#   - It must run in seconds on this repository's current size.
#   - Every check maps to a line in docs/spec/07-quality-and-testing.md or
#     docs/spec/10-first-pass-work-order.md. If it maps to nothing, it does not
#     belong here.
#
# Escape hatch: MPB_SKIP_STOP_GATE=1 disables it. Using it is a decision to
# report unverified work, and the report must say so.
#
# Loop guard: Claude Code tells a Stop hook when it is re-entering after a
# block (stop_hook_active) and stops honouring the hook after a number of
# consecutive blocks (eight by default; CLAUDE_CODE_STOP_HOOK_BLOCK_CAP). This
# gate blocks again deliberately - the agent is expected to fix the failure,
# and the cap is the loop guard - but it says so in the message, because a
# turn that ends under the cap has ended with the gate failing.

set -uo pipefail
# shellcheck source=lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"
# lib.sh sets -e. This gate collects failures and decides at the end, and an
# unexpected failing command under -e would exit 1, which is a non-blocking
# status: the turn would end unchecked (tooling recheck 2026-10-18, item 5).
set +e

ROOT="${CLAUDE_PROJECT_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
# Fail closed. This used to be `|| exit 0`, which meant a bad CLAUDE_PROJECT_DIR
# skipped the entire gate silently - the same defect the Cargo.toml branch below
# already reasons about, in the one place that decides whether the gate runs.
if ! cd "$ROOT"; then
  echo "MacPortsBrew stop gate: cannot enter '$ROOT', so no check ran. That is not" >&2
  echo "the same as passing. Fix CLAUDE_PROJECT_DIR and try again." >&2
  mpb_block "MacPortsBrew stop gate: cannot enter '$ROOT', so no check ran. That is not the same as passing. Fix CLAUDE_PROJECT_DIR and try again."
  mpb_stop_exit_after_block
fi

# The escape hatch leaves a trace. It is legitimate - a gate with none gets
# deleted wholesale the first time it is wrong - but a silent skip is
# indistinguishable from a pass to the human watching, and the obligation to
# disclose it fell entirely on the report the agent writes itself.
if [ "${MPB_SKIP_STOP_GATE:-0}" = "1" ]; then
  mpb_message "Stop gate skipped: MPB_SKIP_STOP_GATE=1. Nothing was verified this turn, and the end-of-pass report must say so."
  exit 0
fi

# The gate does not depend on its input, so unreadable input is not a reason
# to skip it; it only loses the re-entry flag.
INPUT="$(cat 2>/dev/null || true)"
REENTRY="$(mpb_json_field "$INPUT" "stop_hook_active" 2>/dev/null || true)"

fail=()
warn=()

# 1. Every internal Markdown link resolves. Agents navigate by these.
while IFS= read -r file; do
  while IFS= read -r raw; do
    target="${raw%%#*}"
    case "$target" in http*|mailto:*|"") continue ;; esac
    [ -e "$(dirname "$file")/$target" ] || fail+=("Broken link: $file -> $target")
  done < <(grep -oE '\]\([^)]+\)' "$file" 2>/dev/null | sed -E 's/^\]\(//; s/\)$//' || true)
done < <(find . -name '*.md' -not -path './.git/*' -not -path './target/*' 2>/dev/null)

# 2. Anything the agent configured must parse.
while IFS= read -r f; do
  python3 -m json.tool "$f" >/dev/null 2>&1 || fail+=("Invalid JSON: $f")
done < <(find .claude .github -name '*.json' 2>/dev/null)

while IFS= read -r f; do
  bash -n "$f" 2>/dev/null || fail+=("Shell syntax error: $f")
done < <(find .claude -name '*.sh' 2>/dev/null)

# 3. The foundation pass's hard boundary, grep-checkable by design
#    (docs/spec/10-first-pass-work-order.md: "grep finds no install/uninstall/
#    sudo/shell-write code path in the binary").
#    What is scanned is a path question and what is excluded is a content
#    question, and the two are separate.
#
#    Scanned: crates/*/src (and a flat src/, and every build.rs - `cargo build`
#    runs those). A hit anywhere under one of those is a hit, including under a
#    directory called tests/ inside src/: Rust compiles any module into the
#    binary regardless of the directory's name, so `crates/cli/src/tests/` is
#    shipped code and is scanned.
#
#    Not scanned: crates/*/tests, the integration-test directories. Cargo
#    builds those into separate test binaries that `cargo build` does not
#    produce and no release carries, so a mutating subcommand named there as
#    test data is not a mutating code path in the binary. That is the exemption
#    the message below points at, and it is why a fixture naming one belongs in
#    crates/*/tests or in a data file rather than in src/.
#
#    The exclusions - a match on a comment line - apply to the matched line's
#    *content*, never to its path: a hit in
#    crates/application/src/planner.rs is still a hit.
#    The foundation pass refines this against the real crate layout (step 21).
#    The workspace keeps one crate per layer under crates/<layer>/src; a
#    flat src/ is scanned too so the check does not depend on the layout.
scan_paths=()
[ -d src ] && scan_paths+=(src)
[ -f build.rs ] && scan_paths+=(build.rs)
for d in crates/*/src; do [ -d "$d" ] && scan_paths+=("$d"); done
for b in crates/*/build.rs; do [ -f "$b" ] && scan_paths+=("$b"); done
if [ ${#scan_paths[@]} -gt 0 ]; then
  mutating='"[^"]*\b(install|uninstall|reinstall|upgrade|link|unlink|selfupdate|activate|deactivate)\b[^"]*"'
  # Two exemptions, pass 16 part H (SE-113), both in one file,
  # crates/adapters/src/process/probe.rs. Each is re-derived from the source
  # on every run and can only remove a hit: a fact that cannot be established
  # leaves the exemption off, and a command that fails is a failure. Every
  # value handed to awk is one number - macOS awk rejects a newline in a `-v`
  # value and dies, which would drop every hit.
  #
  # (a) The probe's unit tests, both scans: every hit in
  #     crates/adapters/src/process/probe/tests.rs while its first line is the
  #     SPDX comment and its second is exactly `#![cfg(test)]`. An inner
  #     attribute in that position cannot sit inside a string or a comment,
  #     and it makes the whole file test-only however any module declares it -
  #     the compiler holds the boundary, not this script's reading of text. An
  #     inline `mod tests {` boundary was tried first and refused: a
  #     multi-line string can carry its two lines (SE-113).
  # (b) The one line `    "osascript",` in probe.rs, token scan only, while
  #     it sits in the EXCLUDED_LEAVES list - the programs the probe refuses
  #     to run - whose every line is one lowercase name, and probe.rs names
  #     that list exactly twice: its declaration, and the refusal line
  #     `    EXCLUDED_LEAVES.iter().any(|base| {`.
  probe_rs='crates/adapters/src/process/probe.rs'
  probe_tests='crates/adapters/src/process/probe/tests.rs'
  probe_tests_exempt=no
  leaves_from=0
  leaves_to=0
  if [ -f "$probe_tests" ]; then
    head2="$(awk 'NR <= 2' "$probe_tests")"; head2_rc=$?
    if [ "$head2_rc" -ne 0 ]; then
      fail+=("The probe tests exemption could not read probe/tests.rs (awk exit $head2_rc). That is not the same as passing.")
    elif [ "$head2" = "$(printf '%s\n%s' '// SPDX-License-Identifier: Apache-2.0' '#![cfg(test)]')" ]; then
      probe_tests_exempt=yes
    fi
  fi
  if [ -f "$probe_rs" ]; then
    starts="$(grep -nxF 'const EXCLUDED_LEAVES: &[&str] = &[' "$probe_rs")"; starts_rc=$?
    refs="$(grep -oE '\bEXCLUDED_LEAVES\b' "$probe_rs")"; refs_rc=$?
    refusal="$(grep -cxF '    EXCLUDED_LEAVES.iter().any(|base| {' "$probe_rs")"; refusal_rc=$?
    if [ "$starts_rc" -gt 1 ] || [ "$refs_rc" -gt 1 ] || [ "$refusal_rc" -gt 1 ]; then
      fail+=("The refusal-list exemption could not read probe.rs (grep exit $starts_rc/$refs_rc/$refusal_rc). That is not the same as passing.")
    elif [ "$starts_rc" -eq 0 ] && [ "$(printf '%s\n' "$starts" | wc -l | tr -d ' ')" = 1 ] \
         && [ "$(printf '%s\n' "$refs" | wc -l | tr -d ' ')" = 2 ] && [ "$refusal" = 1 ]; then
      from="${starts%%:*}"
      to="$(awk -v s="$from" 'NR <= s { next } $0 == "];" { print NR; ok = 1; exit } $0 !~ /^    "[a-z][a-z0-9_.+-]*",$/ { exit } END { if (!ok) print 0 }' "$probe_rs")"; to_rc=$?
      if [ "$to_rc" -ne 0 ] || ! grep -qxE '[0-9]+' <<< "$to"; then
        fail+=("The refusal-list exemption could not read probe.rs (awk exit $to_rc). That is not the same as passing.")
      elif [ "$to" -gt 0 ]; then
        leaves_from="$from"
        leaves_to="$to"
      fi
    fi
  fi
  # exempt_hits <scan> <hits>: prints the hits no exemption covers. It
  # can only remove: every hit it does not name is printed unchanged.
  exempt_hits() {
    local scan="$1" h p rest n c
    while IFS= read -r h; do
      [ -z "$h" ] && continue
      p="${h%%:*}"; rest="${h#*:}"; n="${rest%%:*}"; c="${rest#*:}"
      if [ "$p" = "$probe_tests" ] && [ "$probe_tests_exempt" = yes ]; then
        continue
      fi
      if [ "$scan" = token ] && [ -n "${shim_link_hit:-}" ] && [ "$h" = "$shim_link_hit" ]; then
        continue
      fi
      if [ "$scan" = token ] && [ "$p" = "$probe_rs" ] && [ "$c" = '    "osascript",' ] \
         && [ "$leaves_to" -gt 0 ] && [ "$n" -gt "$leaves_from" ] && [ "$n" -lt "$leaves_to" ]; then
        continue
      fi
      printf '%s\n' "$h"
    done <<< "$2"
  }
  # A hit is dropped as a comment only when its line starts with `//` (which
  # covers `///` and `//!`): that is Rust's only line comment. A line starting
  # with `#` is an attribute and can carry a statement after it, so it is
  # scanned like any other (pass 16 part I, D14 review).
  # Each scan in this block is captured whole, then filtered. Under pipefail,
  # `| head -1 | grep -q .` is false when grep exits 2 (an unreadable file) or
  # a stage takes SIGPIPE (more hits than a pipe holds), and a hit then passed.
  # grep's 1 is "no match"; anything above it means the scan did not run.
  # Every scan below reads files by name. macOS grep -R does not follow a
  # symlink, so a link under src/ would hide its target from every scan
  # locally while CI's GNU grep follows it: refuse one outright (pass 16 part
  # I, D14 review). And code is compiled only where it lives: `include!`
  # pulls a file's code in as tokens and `#[path]` builds a file as another
  # module, so either can compile the shim's link writer, or a file outside
  # src/ that no scan reads, into a module the scans attribute elsewhere.
  # Every code `include!` is refused (`include_str!` and `include_bytes!`
  # embed text, not code, and stay allowed), and so is every `#[path]` but
  # the one shape this tree uses: a bare sibling `<name>_tests.rs` literal on
  # one line. Whitespace is tolerated wherever Rust tolerates it, a
  # `cfg_attr` carrying `path =` is caught, and an attribute split across
  # lines is caught by its `path = "` line (pass 16 part I, D14 review).
  links_raw="$(find "${scan_paths[@]}" -type l 2>/dev/null)"; links_rc=$?
  if [ "$links_rc" -ne 0 ]; then
    fail+=("The symlink check could not walk every directory under src/ (find exit $links_rc), so it did not run. That is not the same as passing.")
  elif [ -n "$links_raw" ]; then
    fail+=("A symbolic link sits under src/ or is build.rs. The scans read files by name and macOS grep does not follow a link, so its target would go unscanned. Replace it with the file.")
  fi
  reach_raw="$(grep -RInE '\binclude[[:space:]]*!|#[[:space:]]*!?[[:space:]]*\[[[:space:]]*path\b|\bcfg_attr\b[^]]*\bpath[[:space:]]*=|^[[:space:]]*path[[:space:]]*=[[:space:]]*"' "${scan_paths[@]}" 2>/dev/null)"; reach_rc=$?
  if [ "$reach_rc" -gt 1 ]; then
    fail+=("The include!/#[path] check could not read every file under src/ or build.rs (grep exit $reach_rc), so it did not run. That is not the same as passing.")
  else
    reach_hits="$(printf '%s\n' "$reach_raw" \
       | awk -F: '{ line=$0; sub(/^[^:]*:[^:]*:/, "", line); sub(/\r$/, "", line); if (line ~ /^[[:space:]]*\/\//) next; if (line ~ /^[[:space:]]*#\[path = "[a-z0-9_]+_tests\.rs"\][[:space:]]*$/) next; if (length(line)) print }')"; reach_filter_rc=$?
    if [ "$reach_filter_rc" -ne 0 ]; then
      fail+=("The include!/#[path] filter failed (exit $reach_filter_rc), so the check's hits are unknown. That is not the same as passing.")
    elif [ -n "$reach_hits" ]; then
      fail+=("An include! or a #[path] other than a sibling <name>_tests.rs sits under src/ or build.rs. Code is compiled where it lives, so every scan reads it under its own path; the shim's link writer in particular lives in crates/adapters/src/shim/link.rs and nowhere else (pass 16 part I, D14).")
    fi
  fi
  mutating_raw="$(grep -RInE "$mutating" "${scan_paths[@]}" 2>/dev/null)"; mutating_rc=$?
  if [ "$mutating_rc" -gt 1 ]; then
    fail+=("The mutating-literal scan could not read every file under src/ or build.rs (grep exit $mutating_rc), so it did not run. That is not the same as passing.")
  fi
  mutating_hits="$(printf '%s\n' "$mutating_raw" \
     | awk -F: '{ line=$0; sub(/^[^:]*:[^:]*:/, "", line); if (line !~ /^[[:space:]]*\/\//) print }')"; mutating_filter_rc=$?
  if [ "$mutating_filter_rc" -ne 0 ]; then
    fail+=("The mutating-literal comment filter failed (exit $mutating_filter_rc), so the scan's hits are unknown. That is not the same as passing.")
  fi
  if ! mutating_hits="$(exempt_hits mutating "$mutating_hits")"; then
    fail+=("The mutating-literal exemption filter failed, so the hits it would have printed are unknown. That is not the same as passing.")
  fi
  if [ -n "$mutating_hits" ]; then
    fail+=("A provider-mutating subcommand literal appears in src/ or build.rs. The foundation pass ships no mutating code path - see docs/spec/10-first-pass-work-order.md. If this is a plan type, model it as data rather than a command string; if it is a test, it belongs under crates/<crate>/tests/, which is not shipped and not scanned, or in the one exempt test file this gate names (crates/adapters/src/process/probe/tests.rs, test-only by its own `#![cfg(test)]`; SE-113). And if you are relaxing this guard because the executor pass has begun: 04-migration-and-safety.md:201 is a MUST requiring a single-instance lock and a check for a concurrently running brew or port before anything mutates. Nothing implements it. This guard going away is the moment that MUST gets lost - see the obligations list in docs/schemas/plan.v1.md.")
  fi
  # The elevation program is the one token admitted, and only by path: under
  # crates/adapters/src/process/, where the process executor names it as its
  # allowlist entry (INV-06; pass 16 part J). Decided on the path grep prints,
  # as a prefix with its trailing slash, so a sibling processes/ or another
  # crate's process/ is not admitted. Every other token is refused everywhere,
  # process/ included, with the one exception (c) below. `soft_link` is the
  # standard library's deprecated alias for the same call, refused with it
  # (pass 16 part I, D14), and so are the syscall numbers that reach the same
  # calls without naming them (`\bsymlink\b` does not match `SYS_symlink`, `_`
  # being a word character). The rest of the uid and gid family is refused
  # beside `setuid`. A syscall named by its bare number cannot be caught by a
  # word scan; that limit is recorded with D14's (SE-115).
  token_list='doas|launchctl|symlink|symlinkat|soft_link|SYS_symlink|SYS_symlinkat|SYS_setuid|setuid|seteuid|setreuid|setresuid|setgid|setegid|setregid|setresgid|SYS_seteuid|SYS_setreuid|SYS_setresuid|SYS_setgid|SYS_setegid|SYS_setregid|SYS_setresgid|osascript|AuthorizationExecuteWithPrivileges'
  token_raw="$(grep -RInE "\\b($token_list)\\b" "${scan_paths[@]}" 2>/dev/null)"; token_rc=$?
  if [ "$token_rc" -gt 1 ]; then
    fail+=("The elevation, service-control and symlink token scan could not read every file under src/ or build.rs (grep exit $token_rc), so it did not run. That is not the same as passing.")
  fi
  token_hits="$(printf '%s\n' "$token_raw" \
     | awk -F: '{ line=$0; sub(/^[^:]*:[^:]*:/, "", line); if (line !~ /^[[:space:]]*\/\//) print }')"; token_filter_rc=$?
  if [ "$token_filter_rc" -ne 0 ]; then
    fail+=("The token-scan comment filter failed (exit $token_filter_rc), so the scan's hits are unknown. That is not the same as passing.")
  fi
  # (c) The layer-4 shim's link writer, token scan only (pass 16 part I, D14;
  #     a shim is a symlink by spec 05). Exactly one hit is admitted: in
  #     crates/adapters/src/shim/link.rs, while that file has exactly
  #     $shim_link_pinned hit(s) of this scan in non-comment code, that hit's
  #     line starts with the call `std::os::unix::fs::symlink(` and names no
  #     token of this scan or the elevation program but that one, once, and
  #     the file names neither `macro_rules` nor `include` anywhere, as a
  #     word, so the line cannot be a macro body expanded elsewhere or text
  #     pulled in from another file (Rust allows whitespace, and a line
  #     break, before a macro's `!`, so the bare words are refused). A second hit, a hit of any other shape, a second token on the
  #     line or either macro leaves the exemption off, and every hit in the
  #     file is reported. Nothing else is admitted, there or at any other
  #     path: symlinkat, soft_link, setuid, launchctl and osascript stay
  #     refused in link.rs too. What the gate cannot see is reach: a function
  #     wrapping the call can be called from anywhere in its crate. Holding
  #     that is the I-9 tripwire's and review's, not the gate's (D14, SE-115).
  shim_link='crates/adapters/src/shim/link.rs'
  shim_link_pinned=1
  shim_link_hit=''
  shim_link_lines="$(printf '%s\n' "$token_hits" | awk -F: -v p="$shim_link" '$1 == p')"; shim_link_rc=$?
  if [ "$shim_link_rc" -ne 0 ]; then
    fail+=("The shim link exemption could not filter the token scan's hits (awk exit $shim_link_rc). That is not the same as passing.")
  elif [ -n "$shim_link_lines" ] && [ "$(printf '%s\n' "$shim_link_lines" | wc -l | tr -d ' ')" = "$shim_link_pinned" ]; then
    shim_c="${shim_link_lines#*:}"; shim_c="${shim_c#*:}"
    shim_tokens="$(grep -oE "\\b($token_list|sudo)\\b" <<< "$shim_c" | wc -l | tr -d ' ')"
    shim_reach="$(grep -cE '\b(macro_rules|include)\b' "$shim_link" 2>/dev/null)"; shim_reach_rc=$?
    if [ "$shim_reach_rc" -gt 1 ]; then
      fail+=("The shim link exemption could not read $shim_link (grep exit $shim_reach_rc). That is not the same as passing.")
    elif grep -qE '^[[:space:]]*std::os::unix::fs::symlink\(' <<< "$shim_c" && [ "$shim_tokens" = 1 ] && [ "$shim_reach" = 0 ]; then
      shim_link_hit="$shim_link_lines"
    fi
  fi
  if ! token_hits="$(exempt_hits token "$token_hits")"; then
    fail+=("The token-scan exemption filter failed, so the hits it would have printed are unknown. That is not the same as passing.")
  fi
  if [ -n "$token_hits" ]; then
    fail+=("An elevation, service-control or symlink token appears in non-comment code under src/ or build.rs. INV-06 / INV-19: nothing here elevates or controls services, and the one symlink call admitted is the shim link writer's, in crates/adapters/src/shim/link.rs, of its pinned shape (pass 16 part I, D14).")
  fi
  # Captured whole: under pipefail, `| head -1 | grep -q .` is false when grep
  # exits 2 (an unreadable file) or a stage takes SIGPIPE, and a hit passes.
  elevation_raw="$(grep -RInE '\bsudo\b' "${scan_paths[@]}" 2>/dev/null)"; elevation_rc=$?
  if [ "$elevation_rc" -gt 1 ]; then
    fail+=("The elevation-program scan could not read every file under src/ or build.rs (grep exit $elevation_rc), so it did not run. That is not the same as passing.")
  fi
  elevation_hits="$(printf '%s\n' "$elevation_raw" \
     | awk -F: -v admitted='crates/adapters/src/process/' 'index($1, admitted) != 1' \
     | awk -F: '{ line=$0; sub(/^[^:]*:[^:]*:/, "", line); if (line !~ /^[[:space:]]*\/\//) print }')"
  if [ -n "$elevation_hits" ]; then
    fail+=("The elevation program is named in non-comment code outside crates/adapters/src/process/. INV-06: only the process executor names it, as its allowlist entry; nothing else names the program or its path.")
  fi
fi

# 4. Once there is a crate, the gate runs the real validation rather than only
#    the documentation checks. Formatting and lint always; the test suite when
#    code or tests changed, or when MPB_GATE_FULL=1. Anything slower than this
#    belongs in CI, which stays the authority
#    (docs/spec/07-quality-and-testing.md).
#    `--locked`: a gate must never rewrite Cargo.lock as a side effect
#    (supply chain, 04-migration-and-safety.md). Output is captured in
#    variables, never in a predictable file under a shared /tmp.
#    The checks themselves live in scripts/validate.sh - one implementation,
#    three entry points (07-quality-and-testing.md). The gate only decides
#    how much of it to run: --quick (format, lint, layering, SPDX, licences,
#    i18n parity) on every turn end; the test suite only when MPB_GATE_FULL=1,
#    because commit-gate.sh runs it before every commit (SE-093).
# Whether this turn touched anything the code checks cover.
#
# The working tree alone is not the answer: this repository commits mid-turn, so
# an edit under `crates/` followed by a commit leaves a clean tree, and a check
# keyed on `git status` reads that as "nothing changed". A committed change is
# still a change this turn made. So: uncommitted work *or* anything committed
# since the previous position of HEAD.
#
# `scripts` and `.claude` are in the pathspec because they are the gates
# themselves, which `AGENTS.md` lists first under "dangerous to change". An edit
# to `validate.sh` that runs no checks is the shape of defect this whole gate
# exists to refuse.
touched_paths() {
  local spec=(crates src tests fixtures locales data scripts .claude Cargo.lock Cargo.toml)
  command -v git >/dev/null 2>&1 || { echo unknown; return; }
  git rev-parse --git-dir >/dev/null 2>&1 || { echo unknown; return; }
  if [ -n "$(git status --porcelain -- "${spec[@]}" 2>/dev/null | head -1)" ]; then
    echo yes; return
  fi
  # `HEAD@{1}` is where HEAD was before the most recent move. Absent on a fresh
  # clone or a repository with no reflog, in which case say so rather than
  # guessing "no".
  if git rev-parse --verify --quiet 'HEAD@{1}' >/dev/null 2>&1; then
    if [ -n "$(git diff --name-only 'HEAD@{1}' HEAD -- "${spec[@]}" 2>/dev/null | head -1)" ]; then
      echo yes; return
    fi
    echo no; return
  fi
  echo unknown
}

if [ -f Cargo.toml ] && [ -x scripts/validate.sh ]; then
  # Prefer ~/.cargo/bin; also admit rust-docker / Actions (SE-117). Cargo-absent
  # constructed cases override via MPB_GATE_PATH_PREFIX so an empty HOME can
  # still hide the toolchain (test-hooks).
  PATH="${MPB_GATE_PATH_PREFIX:-$HOME/.cargo/bin:/usr/local/cargo/bin}:$PATH"
  touched="$(touched_paths)"
  if command -v cargo >/dev/null 2>&1; then
    # Since 2026-10-03 (SE-093) the turn-end gate runs --quick only; the test
    # suite and the fixture matrix run before every `git commit`
    # (commit-gate.sh), which is where "every commit passes validate.sh"
    # binds. Running them here held a turn hostage to work a subagent was
    # still doing. MPB_GATE_FULL=1 still asks for them.
    run_tests="${MPB_GATE_FULL:-0}"
    mode=--quick
    [ "$run_tests" = "1" ] && mode=default
    if ! validate_out="$(scripts/validate.sh "$mode" 2>&1)"; then
      # Redact the home path before this reaches the transcript: the same rule
      # `doctor --report` follows in docs/spec/06-cli-and-ux.md, applied to the
      # agent's own output. Drop TAP-passing constructed cases so the paste is
      # the failure, not sixty green planted drifts (mpb_validate_failure_tail).
      fail+=("scripts/validate.sh $mode fails:"$'\n'"$(mpb_validate_failure_tail "$validate_out" 60)")
    fi
  else
    # A warning here, and the previous pass concluded from it that this machine
    # had no toolchain - which was false, and the report said so as fact. The
    # gate must not be able to pass while the checks it exists to run did not
    # run at all (F-20).
    #
    # Scoped to a change that needs them, so a documentation turn on a machine
    # without a toolchain is not held hostage to one. A change under `crates/`,
    # `tests/`, `fixtures/`, `locales/`, `data/` or `Cargo.lock` needs them, and
    # that is the same set the mode decision uses above.
    # `MPB_GATE_FULL=1` is an explicit request for the tests. Honouring it only
    # when they can run, and warning otherwise, would answer "run everything"
    # with silence.
    if [ "$touched" != "no" ] || [ "${MPB_GATE_FULL:-0}" = "1" ]; then
      fail+=("cargo is not on PATH, and this turn changed code, tests, fixtures, \
locales or data. The checks that would have run did not run - which is not the \
same as passing. Install the pinned toolchain, or say plainly in the turn's \
report that nothing was verified.")
    else
      warn+=("cargo is not on PATH; the code checks did not run. No code changed \
this turn, so nothing is blocked - but do not report anything as verified.")
    fi
  fi
else
  # The other half of the same defect: if this is not a Rust workspace, or
  # `validate.sh` is not executable, the block above is skipped entirely and the
  # gate exits 0 having checked nothing at all. Being in the wrong directory
  # looks exactly like a clean turn.
  if [ ! -f Cargo.toml ]; then
    warn+=("no Cargo.toml here; the stop gate ran no code checks. If you expected \
it to, the working directory is wrong.")
  elif [ ! -x scripts/validate.sh ]; then
    fail+=("scripts/validate.sh is not executable, so the one implementation of \
\"valid\" did not run. Restore its mode rather than working around it.")
  fi
fi

# 5. Specification changes must be recorded, not just made. This warns rather
#    than blocks: only the agent can tell a typo from a material deviation.
if command -v git >/dev/null 2>&1 && git rev-parse --git-dir >/dev/null 2>&1; then
  changed_spec="$(git status --porcelain -- docs/spec prompts 2>/dev/null | head -1)"
  changed_evo="$(git status --porcelain -- docs/spec-evolution.md 2>/dev/null | head -1)"
  if [ -n "$changed_spec" ] && [ -z "$changed_evo" ]; then
    warn+=("docs/spec/ or prompts/ changed but docs/spec-evolution.md did not. If the change was material, record it now (see the entry format at the top of that file). If it was a typo, say so in your report.")
  fi
fi

if [ ${#fail[@]} -gt 0 ]; then
  printf 'MacPortsBrew stop gate - the turn cannot end with these unresolved:\n' >&2
  printf '  %s\n' "${fail[@]}" >&2
  if [ ${#warn[@]} -gt 0 ]; then
    printf 'Warnings:\n' >&2
    printf '  %s\n' "${warn[@]}" >&2
  fi
  printf 'Fix them, or explain in your report why each is acceptable and rerun with MPB_SKIP_STOP_GATE=1.\n' >&2
  if [ "$REENTRY" = "true" ]; then
    printf 'This is a repeated block. Claude Code ends the turn anyway after %s consecutive blocks; a turn that ends that way has ended with the gate failing, and the report must say so.\n' "${CLAUDE_CODE_STOP_HOOK_BLOCK_CAP:-8}" >&2
  fi
  reason="$(printf 'MacPortsBrew stop gate - the turn cannot end with these unresolved:\n'; printf '  %s\n' "${fail[@]}"; printf 'Fix them, or explain in your report why each is acceptable and rerun with MPB_SKIP_STOP_GATE=1.\n')"
  [ "$REENTRY" = "true" ] && reason="$reason"$'\n'"This is a repeated block; Claude Code ends the turn anyway after ${CLAUDE_CODE_STOP_HOOK_BLOCK_CAP:-8} consecutive blocks, and the report must say so."
  mpb_block "$reason"
  mpb_stop_exit_after_block
fi

# Warnings must not prolong the turn (additionalContext on Stop would), so
# they go to the human as a systemMessage and to the log on stderr.
if [ ${#warn[@]} -gt 0 ]; then
  printf 'MacPortsBrew stop gate - warnings:\n' >&2
  printf '  %s\n' "${warn[@]}" >&2
  mpb_message "MacPortsBrew stop gate warnings:"$'\n'"$(printf '  %s\n' "${warn[@]}")"
fi

exit 0
