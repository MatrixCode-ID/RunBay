//! Parent validation and a tolerant, ordered view of saved groups.

use std::collections::{HashMap, HashSet};

use super::{Group, Groups};

/// A group in preorder, with its display depth and effective parent.
pub(crate) struct GroupNode<'a> {
    pub group: &'a Group,
    pub depth: usize,
    pub parent: Option<&'a str>,
}

impl Groups {
    /// Rejects missing parents and cyclic parent links in group writes.
    pub fn validate_parents(&self) -> Result<(), String> {
        let parents = self.parent_indices();
        for (index, group) in self.groups.iter().enumerate() {
            if group.parent_id.is_some() && parents[index].is_none() {
                return Err(format!(
                    "Group '{}' has a missing parent or a cyclic parent link.",
                    group.name
                ));
            }
        }
        Ok(())
    }

    fn parent_indices(&self) -> Vec<Option<usize>> {
        let indices: HashMap<_, _> = self
            .groups
            .iter()
            .enumerate()
            .map(|(index, group)| (group.id.as_str(), index))
            .collect();
        let raw: Vec<_> = self
            .groups
            .iter()
            .map(|group| {
                group
                    .parent_id
                    .as_deref()
                    .filter(|id| *id != group.id)
                    .and_then(|id| indices.get(id).copied())
            })
            .collect();
        raw.iter()
            .enumerate()
            .map(|(index, &parent)| {
                let mut next = parent;
                let mut seen = HashSet::new();
                while let Some(ancestor) = next {
                    if ancestor == index {
                        return None;
                    }
                    if !seen.insert(ancestor) {
                        break;
                    }
                    next = raw[ancestor];
                }
                parent
            })
            .collect()
    }

    /// Lists groups in preorder, keeping siblings in stored order.
    pub(crate) fn preorder(&self) -> Vec<GroupNode<'_>> {
        let mut children: HashMap<_, Vec<_>> = HashMap::new();
        for (index, parent) in self.parent_indices().into_iter().enumerate() {
            children.entry(parent).or_default().push(index);
        }
        let mut pending = Vec::new();
        if let Some(roots) = children.get(&None) {
            pending.extend(roots.iter().rev().map(|&index| (index, None, 0)));
        }
        let mut ordered = Vec::with_capacity(self.groups.len());
        while let Some((index, parent, depth)) = pending.pop() {
            let group = &self.groups[index];
            ordered.push(GroupNode {
                group,
                depth,
                parent,
            });
            if let Some(branch) = children.get(&Some(index)) {
                pending.extend(
                    branch
                        .iter()
                        .rev()
                        .map(|&child| (child, Some(group.id.as_str()), depth + 1)),
                );
            }
        }
        ordered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preorder_keeps_sibling_order_and_repairs_view_only() {
        let groups: Groups = serde_json::from_value(serde_json::json!({
            "groups": [
                {"id":"second","name":"Second child","parentId":"parent"},
                {"id":"old","name":"Legacy root"},
                {"id":"parent","name":"Parent"},
                {"id":"first","name":"First child","parentId":"parent"},
                {"id":"leaf","name":"Leaf","parentId":"first"},
                {"id":"missing","name":"Missing parent","parentId":"absent"},
                {"id":"cycle-a","name":"Cycle A","parentId":"cycle-b"},
                {"id":"cycle-b","name":"Cycle B","parentId":"cycle-a"},
                {"id":"self","name":"Self","parentId":"self"},
                {"id":"outside","name":"Outside the cycle","parentId":"cycle-a"}
            ]
        }))
        .unwrap();
        assert!(groups.validate_parents().is_err());
        let order: Vec<_> = groups
            .preorder()
            .into_iter()
            .map(|node| (node.group.id.as_str(), node.depth))
            .collect();
        assert_eq!(
            order,
            [
                ("old", 0),
                ("parent", 0),
                ("second", 1),
                ("first", 1),
                ("leaf", 2),
                ("missing", 0),
                ("cycle-a", 0),
                ("outside", 1),
                ("cycle-b", 0),
                ("self", 0)
            ]
        );
        assert_eq!(groups.groups[5].parent_id.as_deref(), Some("absent"));
        assert!(
            serde_json::to_value(&groups).unwrap()["groups"][1]
                .get("parentId")
                .is_none()
        );
        let mut valid = groups.clone();
        valid.groups.truncate(5);
        assert!(valid.validate_parents().is_ok());
        valid.groups[2].parent_id = Some("leaf".into());
        assert!(valid.validate_parents().is_err());
    }
}
