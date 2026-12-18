//! Pure functions that turn the host store into tree items.

use std::collections::{HashMap, HashSet};

use gpui_kit::SharedString;
use gpui_kit::component::tree::TreeItem;

use super::{GroupId, Host, HostGroup, HostId, HostNode};

/// Case-insensitive match on name, host or user.
pub fn matches_query(host: &Host, query: &str) -> bool {
    matches_host(host, &query.trim().to_lowercase())
}

fn matches_host(host: &Host, query: &str) -> bool {
    query.is_empty()
        || [&host.name, &host.address, &host.user]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
}

#[derive(Default)]
struct Children<'a> {
    groups: Vec<&'a HostGroup>,
    hosts: Vec<&'a Host>,
}

type Tree<'a> = HashMap<Option<GroupId>, Children<'a>>;

fn by_parent<'a>(groups: &'a [HostGroup], hosts: &'a [Host]) -> Tree<'a> {
    let mut tree = Tree::new();
    for group in groups {
        tree.entry(group.parent).or_default().groups.push(group);
    }
    for host in hosts {
        tree.entry(host.group).or_default().hosts.push(host);
    }
    for children in tree.values_mut() {
        children
            .groups
            .sort_unstable_by_key(|group| (group.sort_order, group.id));
        children
            .hosts
            .sort_unstable_by_key(|host| (host.sort_order, host.id));
    }
    tree
}

/// Build the nested tree. Each level lists its subgroups first, then the
/// hosts that belong to it; hosts with no group sit at the root beside
/// the top-level groups. A non-empty query keeps the matching hosts and
/// the matching groups with everything in them, drops the groups left
/// without either, and expands what remains; otherwise `expanded` decides
/// which groups are open.
pub fn host_tree_items(
    groups: &[HostGroup],
    hosts: &[Host],
    query: &str,
    expanded: &HashSet<GroupId>,
) -> Vec<TreeItem> {
    let query = query.trim().to_lowercase();
    items_under(
        &mut by_parent(groups, hosts),
        None,
        &query,
        !query.is_empty(),
        expanded,
    )
}

fn items_under(
    tree: &mut Tree<'_>,
    parent: Option<GroupId>,
    query: &str,
    filtering: bool,
    expanded: &HashSet<GroupId>,
) -> Vec<TreeItem> {
    let Some(children) = tree.remove(&parent) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for group in children.groups {
        let matched = query.is_empty() || group.name.to_lowercase().contains(query);
        let nested = items_under(
            tree,
            Some(group.id),
            if matched { "" } else { query },
            filtering,
            expanded,
        );
        if !matched && nested.is_empty() {
            continue;
        }
        items.push(
            TreeItem::new(HostNode::Group(group.id).id(), group.name.clone())
                .expanded(filtering || expanded.contains(&group.id))
                .children(nested),
        );
    }
    items.extend(
        children
            .hosts
            .into_iter()
            .filter(|host| matches_host(host, query))
            .map(|host| TreeItem::new(HostNode::Host(host.id).id(), host.name.clone())),
    );
    items
}

/// Enter connects the first matching host, excluding hosts shown only
/// because their group matched.
pub fn first_matching_host(groups: &[HostGroup], hosts: &[Host], query: &str) -> Option<HostId> {
    fn first(tree: &mut Tree<'_>, parent: Option<GroupId>, query: &str) -> Option<HostId> {
        let children = tree.remove(&parent)?;
        children
            .groups
            .into_iter()
            .find_map(|group| first(tree, Some(group.id), query))
            .or_else(|| {
                children
                    .hosts
                    .into_iter()
                    .find(|host| matches_host(host, query))
                    .map(|host| host.id)
            })
    }
    first(
        &mut by_parent(groups, hosts),
        None,
        &query.trim().to_lowercase(),
    )
}

/// Groups flattened depth first, each labelled by its full path (e.g.
/// `生产 / 数据库`), for the group pickers in the forms. An excluded group is
/// skipped along with everything below it, which is how the rename dialog
/// keeps a group from being moved into its own subtree.
pub fn group_options(groups: &[HostGroup], excluded: &[GroupId]) -> Vec<(GroupId, SharedString)> {
    let mut options = Vec::with_capacity(groups.len());
    let excluded = excluded.iter().copied().collect();
    collect_group_options(
        &mut by_parent(groups, &[]),
        None,
        "",
        &excluded,
        &mut options,
    );
    options
}

fn collect_group_options(
    tree: &mut Tree<'_>,
    parent: Option<GroupId>,
    prefix: &str,
    excluded: &HashSet<GroupId>,
    options: &mut Vec<(GroupId, SharedString)>,
) {
    let Some(children) = tree.remove(&parent) else {
        return;
    };
    for group in children.groups {
        if excluded.contains(&group.id) {
            continue;
        }
        let path = if prefix.is_empty() {
            group.name.to_string()
        } else {
            format!("{prefix} / {}", group.name)
        };
        let path = SharedString::from(path);
        options.push((group.id, path.clone()));
        collect_group_options(tree, Some(group.id), &path, excluded, options);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{AuthKind, GroupDraft, HostDraft, HostStore};

    fn all_groups(store: &HostStore) -> HashSet<GroupId> {
        store.groups().iter().map(|g| g.id).collect()
    }

    fn labels(items: &[TreeItem]) -> Vec<String> {
        items.iter().map(|item| item.label.to_string()).collect()
    }

    #[test]
    fn node_id_round_trips() {
        for node in [HostNode::Group(GroupId(7)), HostNode::Host(HostId(42))] {
            assert_eq!(HostNode::parse(&node.id()), Some(node));
        }
        assert_eq!(HostNode::parse("x:1"), None);
        assert_eq!(HostNode::parse("s:abc"), None);
    }

    #[test]
    fn empty_query_keeps_every_group_and_host() {
        let store = HostStore::seed();
        let items = host_tree_items(store.groups(), store.hosts(), "", &all_groups(&store));
        assert_eq!(items.len(), 3);
        let total: usize = items.iter().map(|g| g.children.len()).sum();
        assert_eq!(total, 6);
        assert!(items.iter().all(|g| g.is_expanded()));
    }

    #[test]
    fn collapsed_groups_follow_the_expanded_set() {
        let store = HostStore::seed();
        let items = host_tree_items(store.groups(), store.hosts(), "", &HashSet::new());
        assert!(items.iter().all(|g| !g.is_expanded()));
    }

    #[test]
    fn query_matches_host_and_user_case_insensitively() {
        let store = HostStore::seed();
        let by_host = host_tree_items(store.groups(), store.hosts(), "10.0.9", &HashSet::new());
        let names: Vec<_> = by_host
            .iter()
            .flat_map(|g| g.children.iter().map(|c| c.label.to_string()))
            .collect();
        assert_eq!(names, ["staging-api", "qa-runner"]);

        let by_user = host_tree_items(store.groups(), store.hosts(), "POSTGRES", &HashSet::new());
        assert_eq!(by_user.len(), 1);
        assert_eq!(by_user[0].children[0].label.as_ref(), "db-01");
    }

    #[test]
    fn query_drops_groups_without_matches_and_expands_the_rest() {
        let store = HostStore::seed();
        let items = host_tree_items(store.groups(), store.hosts(), "dev", &HashSet::new());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label.as_ref(), "开发");
        assert!(items[0].is_expanded());
    }

    /// 生产 / 数据库 with one host each, plus a host at the root.
    fn nested_store() -> HostStore {
        let mut store = HostStore::empty();
        let production = store.insert_group_unnotified(GroupDraft::new("生产", None));
        let databases = store.insert_group_unnotified(GroupDraft::new("数据库", Some(production)));
        for (name, group) in [
            ("web-01", Some(production)),
            ("db-01", Some(databases)),
            ("jump", None),
        ] {
            store.insert_unnotified(HostDraft::new(
                name,
                "10.0.0.1",
                22,
                "root",
                AuthKind::NoPassword,
                group,
            ));
        }
        store
    }

    #[test]
    fn subgroups_nest_and_ungrouped_hosts_sit_at_the_root() {
        let store = nested_store();
        let items = host_tree_items(store.groups(), store.hosts(), "", &all_groups(&store));
        // A top-level group, then the host that belongs to no group.
        assert_eq!(labels(&items), ["生产", "jump"]);
        // Inside 生产: the subgroup first, then its own host.
        assert_eq!(labels(&items[0].children), ["数据库", "web-01"]);
        assert_eq!(labels(&items[0].children[0].children), ["db-01"]);
    }

    #[test]
    fn a_match_deep_in_the_tree_keeps_its_whole_ancestor_chain() {
        let store = nested_store();
        let items = host_tree_items(store.groups(), store.hosts(), "db-01", &HashSet::new());
        assert_eq!(labels(&items), ["生产"]);
        assert!(items[0].is_expanded());
        assert_eq!(labels(&items[0].children), ["数据库"]);
        assert!(items[0].children[0].is_expanded());
        assert_eq!(labels(&items[0].children[0].children), ["db-01"]);
    }

    #[test]
    fn group_options_are_depth_first_and_skip_an_excluded_subtree() {
        let mut store = HostStore::empty();
        let production = store.insert_group_unnotified(GroupDraft::new("生产", None));
        let databases = store.insert_group_unnotified(GroupDraft::new("数据库", Some(production)));
        store.insert_group_unnotified(GroupDraft::new("只读副本", Some(databases)));
        store.insert_group_unnotified(GroupDraft::new("测试", None));

        let paths: Vec<_> = group_options(store.groups(), &[])
            .into_iter()
            .map(|(_, path)| path.to_string())
            .collect();
        assert_eq!(
            paths,
            ["生产", "生产 / 数据库", "生产 / 数据库 / 只读副本", "测试"]
        );

        // Renaming 数据库: neither it nor its children may become its parent.
        let mut excluded = store.descendant_groups(databases);
        excluded.push(databases);
        let paths: Vec<_> = group_options(store.groups(), &excluded)
            .into_iter()
            .map(|(_, path)| path.to_string())
            .collect();
        assert_eq!(paths, ["生产", "测试"]);
    }

    #[test]
    fn a_query_matching_a_group_lists_all_of_it() {
        let store = nested_store();
        let items = host_tree_items(store.groups(), store.hosts(), "生产", &HashSet::new());
        assert_eq!(labels(&items), ["生产"]);
        assert!(items[0].is_expanded());
        assert_eq!(labels(&items[0].children), ["数据库", "web-01"]);
        assert!(items[0].children[0].is_expanded());
        assert_eq!(labels(&items[0].children[0].children), ["db-01"]);

        // A subgroup: its ancestors for the way there, but not their hosts.
        let items = host_tree_items(store.groups(), store.hosts(), "数据库", &HashSet::new());
        assert_eq!(labels(&items), ["生产"]);
        assert_eq!(labels(&items[0].children), ["数据库"]);
        assert_eq!(labels(&items[0].children[0].children), ["db-01"]);
    }

    #[test]
    fn enter_connects_the_first_host_the_query_matches_as_the_tree_lists_them() {
        let store = nested_store();
        let id = |name: &str| store.hosts().iter().find(|h| h.name == name).unwrap().id;
        // In the tree, 数据库's db-01 comes before 生产's own web-01.
        assert_eq!(
            first_matching_host(store.groups(), store.hosts(), "-01"),
            Some(id("db-01"))
        );
        assert_eq!(
            first_matching_host(store.groups(), store.hosts(), "  Db-01  "),
            Some(id("db-01"))
        );
        assert_eq!(
            first_matching_host(store.groups(), store.hosts(), "   "),
            Some(id("db-01"))
        );
        // Hosts listed only because their group matched are not chosen.
        assert_eq!(
            first_matching_host(store.groups(), store.hosts(), "生产"),
            None
        );
    }

    #[test]
    fn a_query_matching_only_a_root_host_drops_every_group() {
        let store = nested_store();
        let items = host_tree_items(store.groups(), store.hosts(), "jump", &HashSet::new());
        assert_eq!(labels(&items), ["jump"]);
    }
}
