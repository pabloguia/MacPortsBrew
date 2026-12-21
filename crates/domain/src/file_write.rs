// SPDX-License-Identifier: Apache-2.0

//! Layer-4 file writes as plan data (`docs/passes/16-plans/I.md` D2, A3).
//!
//! A write has no program and no argv. The reverse of a create or a replace
//! is data on the forward step, never a step of its own.

use crate::shim_name::ShimName;
use serde::{Deserialize, Serialize};

/// Which kind of plan carries the writes. Rule 6 of `check_ordering` applies
/// only to [`Self::Restore`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlanPurpose {
    /// A migration, the default when the field is absent.
    #[default]
    Migrate,
    /// A restore of an earlier run.
    Restore,
    /// `env --revert`.
    Revert,
}

/// The slot a shim write found when the plan was built.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "slot")]
pub enum ShimSlot {
    /// Nothing at the path.
    Absent,
    /// A shim this tool recorded, pointing at `target`.
    RecordedShim {
        /// The recorded target.
        target: String,
    },
}

/// The shell file's state when the plan was built. No byte outside the
/// markers is kept: only the digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "state")]
pub enum ShellFileState {
    /// The file does not exist.
    Absent,
    /// The file exists, identified without its contents.
    Present {
        /// SHA-256 of the whole file, hex.
        sha256: String,
        /// Mode bits.
        mode: u32,
        /// Link count; a write refuses anything but 1.
        nlink: u64,
        /// Owner uid.
        owner: u32,
        /// Device.
        dev: u64,
        /// Inode.
        ino: u64,
    },
}

/// What a create or a replace undoes. Held on the forward step (A3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "reverse")]
pub enum WriteReverse {
    /// Remove the link only while `read_link` equals what was written.
    RemoveShim {
        /// The target that was written.
        expect: String,
    },
    /// Put the previous target back, after the target checks.
    RestoreShim {
        /// The target to restore.
        from: String,
    },
    /// Remove the block this write added.
    RemoveBlock,
    /// Put the previous block back.
    RestoreBlock {
        /// The block as it was.
        previous: String,
    },
}

/// One `WRITE_SHIM` step's write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShimWrite {
    /// Exact path of the slot.
    pub path: String,
    /// The executable name.
    pub name: ShimName,
    /// `CREATE`, `REPLACE` or `REMOVE`.
    pub operation: ShimOperation,
    /// Slot state the plan expects.
    pub slot: ShimSlot,
    /// Directories this write creates, digested with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<String>,
    /// The reverse, on a create or a replace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse: Option<WriteReverse>,
}

/// The three operations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "operation")]
pub enum ShimOperation {
    /// Create a link at an absent slot.
    Create {
        /// The planned target.
        target: String,
    },
    /// Replace a recorded link.
    Replace {
        /// The target the slot must still hold.
        from: String,
        /// The planned target.
        target: String,
    },
    /// Remove a recorded link.
    Remove {
        /// The target the slot must still hold.
        expect: String,
    },
}

/// One `WRITE_PATH_BLOCK` step's write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathBlockWrite {
    /// Exact path of the shell file.
    pub path: String,
    /// `CREATE`, `REPLACE` or `REMOVE`.
    pub operation: BlockOperation,
    /// The file as planned.
    pub planned: ShellFileState,
    /// Block text before, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_before: Option<String>,
    /// Block text after, when there will be one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_after: Option<String>,
    /// Zero-context preview. Only lines this tool owns.
    pub preview: String,
    /// The reverse, on a create or a replace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse: Option<WriteReverse>,
}

/// Block operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlockOperation {
    /// Add a block.
    Create,
    /// Replace the block.
    Replace,
    /// Remove the block.
    Remove,
}

fn slot_matches_operation(w: &ShimWrite) -> bool {
    match (&w.operation, &w.slot) {
        (ShimOperation::Create { .. }, ShimSlot::Absent) => true,
        (ShimOperation::Replace { from, .. }, ShimSlot::RecordedShim { target }) => from == target,
        (ShimOperation::Remove { expect }, ShimSlot::RecordedShim { target }) => expect == target,
        _ => false,
    }
}

/// Whether `path` is an absolute path with no empty, `.` or `..` component
/// and no control byte. Comparison is by these components, never by a
/// filesystem walk: the domain does not touch the machine.
#[must_use]
pub fn admitted_write_path(path: &str) -> bool {
    if path.len() < 2 || !path.starts_with('/') || path.ends_with('/') {
        return false;
    }
    path.split('/').skip(1).all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.bytes().any(|b| b < 0x20 || b == 0x7f)
    })
}

/// The write a layer-4 step carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "write")]
pub enum FileWrite {
    /// A shim.
    Shim(ShimWrite),
    /// The managed `PATH` block.
    PathBlock(PathBlockWrite),
}

impl FileWrite {
    /// The path written.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Shim(w) => &w.path,
            Self::PathBlock(w) => &w.path,
        }
    }

    /// Whether this is a create or a replace.
    #[must_use]
    pub fn is_create_or_replace(&self) -> bool {
        match self {
            Self::Shim(w) => !matches!(w.operation, ShimOperation::Remove { .. }),
            Self::PathBlock(w) => w.operation != BlockOperation::Remove,
        }
    }

    /// Whether this is a remove.
    #[must_use]
    pub fn is_remove(&self) -> bool {
        !self.is_create_or_replace()
    }

    /// A create or replace must carry the reverse D2 names for that
    /// operation; a remove carries none.
    #[must_use]
    pub fn reverse_matches_operation(&self) -> bool {
        match self {
            Self::Shim(w) => match (&w.operation, w.reverse.as_ref()) {
                (ShimOperation::Create { target }, Some(WriteReverse::RemoveShim { expect })) => {
                    expect == target
                }
                (
                    ShimOperation::Replace { from, .. },
                    Some(WriteReverse::RestoreShim { from: restored }),
                ) => restored == from,
                (ShimOperation::Remove { .. }, None) => true,
                _ => false,
            },
            Self::PathBlock(w) => match (w.operation, w.reverse.as_ref()) {
                (BlockOperation::Create, Some(WriteReverse::RemoveBlock)) => true,
                (BlockOperation::Replace, Some(WriteReverse::RestoreBlock { previous })) => {
                    w.block_before.as_ref() == Some(previous)
                }
                (BlockOperation::Remove, None) => true,
                _ => false,
            },
        }
    }

    /// Paths a write names are absolute, free of `.` and `..`, and a shim's
    /// path ends with its admitted name. The writer still re-derives the path
    /// from the shim directory; this refuses a plan that already disagrees.
    #[must_use]
    pub fn paths_are_admitted(&self) -> bool {
        match self {
            Self::Shim(w) => {
                admitted_write_path(&w.path)
                    && w.path.rsplit('/').next() == Some(w.name.as_str())
                    && w.directories.iter().all(|d| {
                        admitted_write_path(d)
                            && w.path.starts_with(d)
                            && w.path.as_bytes().get(d.len()) == Some(&b'/')
                    })
                    && slot_matches_operation(w)
                    && match &w.operation {
                        ShimOperation::Create { target } => admitted_write_path(target),
                        ShimOperation::Replace { from, target } => {
                            admitted_write_path(from) && admitted_write_path(target)
                        }
                        ShimOperation::Remove { expect } => admitted_write_path(expect),
                    }
                    && match &w.slot {
                        ShimSlot::Absent => true,
                        ShimSlot::RecordedShim { target } => admitted_write_path(target),
                    }
                    && match &w.reverse {
                        None => true,
                        Some(WriteReverse::RemoveShim { expect }) => admitted_write_path(expect),
                        Some(WriteReverse::RestoreShim { from }) => admitted_write_path(from),
                        Some(WriteReverse::RemoveBlock | WriteReverse::RestoreBlock { .. }) => {
                            false
                        }
                    }
            }
            Self::PathBlock(w) => admitted_write_path(&w.path),
        }
    }
}
