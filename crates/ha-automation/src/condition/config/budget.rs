//! Shared preflight for caller-supplied condition and script values.

use super::{ConfigError, PathPart};
use ha_core::draft_input::{DraftInput, DraftKind, DraftObject};
use std::{iter::Enumerate, slice};

const MAX_DRAFT_CONTAINER_DEPTH: usize = 32;

/// Check the draft's container depth before inspecting or copying its contents.
///
/// Objects and arrays count, starting with the root at depth one. `prefix`
/// locates the input in the caller's data and does not spend depth.
pub fn check_draft_depth(input: &DraftInput, prefix: &[PathPart]) -> Result<(), ConfigError> {
    let Some(root) = Children::of(input) else {
        return Ok(());
    };
    // Keep an iterator per open container rather than queuing every sibling.
    let mut stack = vec![(root, None)];
    while let Some((siblings, _)) = stack.last_mut() {
        let Some((edge, child)) = siblings.next() else {
            stack.pop();
            continue;
        };
        let Some(children) = Children::of(child) else {
            continue;
        };
        if stack.len() == MAX_DRAFT_CONTAINER_DEPTH {
            let path = prefix
                .iter()
                .cloned()
                .chain(
                    stack
                        .iter()
                        .filter_map(|(_, edge)| *edge)
                        .chain(std::iter::once(edge))
                        .map(Edge::into_path_part),
                )
                .collect();
            return Err(ConfigError::Unsupported {
                path,
                feature: format!("draft nesting exceeds {MAX_DRAFT_CONTAINER_DEPTH} containers"),
            });
        }
        stack.push((children, Some(edge)));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Edge<'a> {
    Index(usize),
    Key(&'a str),
}

impl Edge<'_> {
    fn into_path_part(self) -> PathPart {
        match self {
            Self::Index(index) => PathPart::Index(index),
            Self::Key(key) => PathPart::Key(key.into()),
        }
    }
}

enum Children<'a> {
    Array(Enumerate<slice::Iter<'a, DraftInput>>),
    Object(&'a DraftObject, usize),
}

impl<'a> Children<'a> {
    fn of(value: &'a DraftInput) -> Option<Self> {
        match value.kind() {
            DraftKind::Array(list) => Some(Self::Array(list.iter().enumerate())),
            DraftKind::Object(map) => Some(Self::Object(map, 0)),
            _ => None,
        }
    }

    fn next(&mut self) -> Option<(Edge<'a>, &'a DraftInput)> {
        match self {
            Self::Array(entries) => entries
                .next()
                .map(|(index, value)| (Edge::Index(index), value)),
            Self::Object(entries, index) => {
                let (key, value) = entries.get_index(*index)?;
                *index += 1;
                Some((Edge::Key(key), value))
            }
        }
    }
}
