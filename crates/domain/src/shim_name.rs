// SPDX-License-Identifier: Apache-2.0

//! The names a layer-4 shim may carry (`docs/passes/16-plans/I.md` D5, A8).
//!
//! Two classes, both allowlists: a shim's executable leaf, and the destination
//! package component of a stable path. Neither names a provider.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Longest admitted name, in bytes: the macOS `NAME_MAX`.
pub const MAX_SHIM_NAME_BYTES: usize = 255;

/// Why a candidate is not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShimNameRefusal {
    /// The empty string.
    Empty,
    /// Longer than [`MAX_SHIM_NAME_BYTES`].
    TooLong,
    /// A byte outside the class.
    OutsideClass,
    /// Starts with `.`.
    LeadingDot,
    /// Starts with `-`.
    LeadingDash,
    /// `.` or `..`.
    DotOrDotDot,
}

impl fmt::Display for ShimNameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Empty => "empty",
            Self::TooLong => "longer than 255 bytes",
            Self::OutsideClass => "outside the admitted character class",
            Self::LeadingDot => "starts with `.`",
            Self::LeadingDash => "starts with `-`",
            Self::DotOrDotDot => "is `.` or `..`",
        };
        f.write_str(text)
    }
}

fn shim_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
}

fn component_byte(b: u8) -> bool {
    shim_byte(b) || b == b'@'
}

/// A shim executable name: one leaf, `[A-Za-z0-9._+-]`, 1–255 bytes, no
/// leading `.` or `-`, not `.` or `..`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ShimName(String);

impl ShimName {
    /// Parses a candidate, refusing anything outside the class.
    pub fn parse(raw: &str) -> Result<Self, ShimNameRefusal> {
        check_shim(raw)?;
        Ok(Self(raw.to_string()))
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ShimName {
    type Error = ShimNameRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ShimName> for String {
    fn from(value: ShimName) -> Self {
        value.0
    }
}

impl fmt::Display for ShimName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn check_shim(raw: &str) -> Result<(), ShimNameRefusal> {
    if raw.is_empty() {
        return Err(ShimNameRefusal::Empty);
    }
    if raw.len() > MAX_SHIM_NAME_BYTES {
        return Err(ShimNameRefusal::TooLong);
    }
    if raw == "." || raw == ".." {
        return Err(ShimNameRefusal::DotOrDotDot);
    }
    if raw.starts_with('.') {
        return Err(ShimNameRefusal::LeadingDot);
    }
    if raw.starts_with('-') {
        return Err(ShimNameRefusal::LeadingDash);
    }
    if !raw.bytes().all(shim_byte) {
        return Err(ShimNameRefusal::OutsideClass);
    }
    Ok(())
}

/// The destination package component of a stable path. Same class as a shim
/// name, plus `@` (A8), so `python@3.12` is admitted. `/`, `..`, a leading
/// `-`, whitespace and control characters stay refused.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DestinationComponent(String);

impl DestinationComponent {
    /// Parses a candidate.
    pub fn parse(raw: &str) -> Result<Self, ShimNameRefusal> {
        if raw.is_empty() {
            return Err(ShimNameRefusal::Empty);
        }
        if raw.len() > MAX_SHIM_NAME_BYTES {
            return Err(ShimNameRefusal::TooLong);
        }
        if raw == "." || raw == ".." || raw.contains("..") {
            return Err(ShimNameRefusal::DotOrDotDot);
        }
        if raw.starts_with('.') {
            return Err(ShimNameRefusal::LeadingDot);
        }
        if raw.starts_with('-') {
            return Err(ShimNameRefusal::LeadingDash);
        }
        if !raw.bytes().all(component_byte) {
            return Err(ShimNameRefusal::OutsideClass);
        }
        Ok(Self(raw.to_string()))
    }

    /// The component.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DestinationComponent {
    type Error = ShimNameRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<DestinationComponent> for String {
    fn from(value: DestinationComponent) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shim_name_admits_the_class() {
        assert!(ShimName::parse("git").is_ok());
        assert!(ShimName::parse("python3.12").is_ok());
    }

    #[test]
    fn a_shim_name_refuses_empty() {
        assert_eq!(ShimName::parse(""), Err(ShimNameRefusal::Empty));
    }

    #[test]
    fn a_shim_name_refuses_too_long() {
        assert_eq!(
            ShimName::parse(&"a".repeat(256)),
            Err(ShimNameRefusal::TooLong)
        );
    }

    #[test]
    fn a_shim_name_refuses_a_leading_dot() {
        assert_eq!(ShimName::parse(".hidden"), Err(ShimNameRefusal::LeadingDot));
    }

    #[test]
    fn a_shim_name_refuses_a_leading_dash() {
        assert_eq!(ShimName::parse("-rf"), Err(ShimNameRefusal::LeadingDash));
    }

    #[test]
    fn a_shim_name_refuses_dot_and_dot_dot() {
        assert_eq!(ShimName::parse("."), Err(ShimNameRefusal::DotOrDotDot));
        assert_eq!(ShimName::parse(".."), Err(ShimNameRefusal::DotOrDotDot));
    }

    #[test]
    fn a_shim_name_refuses_a_byte_outside_the_class() {
        assert_eq!(ShimName::parse("a/b"), Err(ShimNameRefusal::OutsideClass));
        assert_eq!(ShimName::parse("a b"), Err(ShimNameRefusal::OutsideClass));
        assert_eq!(ShimName::parse("a\nb"), Err(ShimNameRefusal::OutsideClass));
        assert_eq!(ShimName::parse("a\0b"), Err(ShimNameRefusal::OutsideClass));
        assert_eq!(
            ShimName::parse("a\u{1b}b"),
            Err(ShimNameRefusal::OutsideClass)
        );
        assert_eq!(ShimName::parse("git@x"), Err(ShimNameRefusal::OutsideClass));
    }

    #[test]
    fn a_destination_component_admits_at_and_refuses_a_path() {
        assert!(DestinationComponent::parse("python@3.12").is_ok());
        assert_eq!(
            DestinationComponent::parse("a/b"),
            Err(ShimNameRefusal::OutsideClass)
        );
        assert_eq!(
            DestinationComponent::parse("-x"),
            Err(ShimNameRefusal::LeadingDash)
        );
        assert_eq!(
            DestinationComponent::parse("a..b"),
            Err(ShimNameRefusal::DotOrDotDot)
        );
        assert_eq!(
            DestinationComponent::parse(".hidden"),
            Err(ShimNameRefusal::LeadingDot)
        );
        assert_eq!(DestinationComponent::parse(""), Err(ShimNameRefusal::Empty));
        assert_eq!(
            DestinationComponent::parse(&"a".repeat(256)),
            Err(ShimNameRefusal::TooLong)
        );
        assert_eq!(
            DestinationComponent::parse("."),
            Err(ShimNameRefusal::DotOrDotDot)
        );
        assert_eq!(
            DestinationComponent::parse(".."),
            Err(ShimNameRefusal::DotOrDotDot)
        );
    }
}
