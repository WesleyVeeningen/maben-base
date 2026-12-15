//! Folders inside folders: connection groups and the folders tables are kept in. Ported from ConnectionTests.

use std::collections::{BTreeMap, BTreeSet};

use base_core::folders::{natural_cmp, ConnectionTree, FolderList, FolderPath, Row};
use base_core::ConnectionConfig;

fn set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|k| k.to_string()).collect()
}

fn text<T>(rows: &[Row<T>], name: impl Fn(&T) -> String) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            Row::Folder(f) => {
                format!("{}{} {} {}", "  ".repeat(f.depth()), if f.open { "v" } else { ">" }, f.name(), f.count)
            }
            Row::Item(item, depth) => format!("{}{}", "  ".repeat(*depth), name(item)),
        })
        .collect()
}

fn tables(rows: &[Row<&&str>]) -> Vec<String> {
    text(rows, |t| t.to_string())
}

#[test]
fn names_sort_the_way_explorer_does() {
    // As Finder's localizedStandardCompare puts them, measured on the Mac.
    let mut names = vec!["X", "Zeta", "Beta 10", "Éclair", "beta 2", "x", "alpha", "a10b", "a9b"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, ["a9b", "a10b", "alpha", "beta 2", "Beta 10", "Éclair", "x", "X", "Zeta"]);
}

#[test]
fn a_group_with_slashes_is_a_group_inside_a_group() {
    assert_eq!(FolderPath::parts("Clients/Acme"), ["Clients", "Acme"]);
    assert_eq!(FolderPath::parts(" Clients / Acme //"), ["Clients", "Acme"]);
    assert_eq!(FolderPath::parts("Clients"), ["Clients"], "a group from before groups could be inside groups");
    assert!(FolderPath::parts(" / ").is_empty());
    assert_eq!(FolderPath::tidy("/Clients /  Acme\n/"), "Clients/Acme");
    assert_eq!(FolderPath::key(&["Clients".into(), "ACME".into()]), "clients/acme");
    // A file from someone else can't make the list step in without end: the rest stays one name.
    let deep = FolderPath::parts(&(1..=40).map(|n| n.to_string()).collect::<Vec<_>>().join("/"));
    assert_eq!(deep.len(), FolderPath::MAX_DEPTH);
    assert_eq!(deep.last().unwrap(), &(6..=40).map(|n| n.to_string()).collect::<Vec<_>>().join("/"));
    assert_eq!(FolderPath::parts(&FolderPath::tidy(&deep.join("/"))), deep, "and it reads back the same");
    let c = ConnectionConfig { group: " Clients / Acme/".into(), ..Default::default() };
    assert_eq!(c.group_path(), ["Clients", "Acme"]);
}

#[test]
fn the_connection_list_is_a_tree_of_groups() {
    let c = |name: &str, group: &str| ConnectionConfig { name: name.into(), group: group.into(), ..Default::default() };
    let all = [
        c("Zeta", "Clients/Acme"),
        c("Local", ""),
        c("Beta 10", "Clients/Beta"),
        c("Beta 2", "clients/beta"),
        c("Intake", "Clients"),
        c("Alpha", "Clients/Acme"),
        c("Own", "Work"),
        c("Deep", "Clients/Acme/EU"),
    ];
    let names = |rows: &[Row<&ConnectionConfig>]| text(rows, |c| c.name.clone());
    // Without a group first, then each group: its own connections, then the groups inside it. Names sort the way
    // Explorer does, and capitals don't make a second group.
    assert_eq!(
        names(&ConnectionTree::rows(&all, "", &BTreeSet::new())),
        [
            "Local",
            "v Clients 6",
            "  Intake",
            "  v Acme 3",
            "    Alpha",
            "    Zeta",
            "    v EU 1",
            "      Deep",
            "  v Beta 2",
            "    Beta 2",
            "    Beta 10",
            "v Work 1",
            "  Own",
        ]
    );
    // A closed group hides what is in it and still counts it.
    assert_eq!(
        names(&ConnectionTree::rows(&all, "", &set(&["clients/acme", "work"]))),
        ["Local", "v Clients 6", "  Intake", "  > Acme 3", "  v Beta 2", "    Beta 2", "    Beta 10", "> Work 1"]
    );
    // A search opens closed groups, and keeps the groups a match is inside.
    assert_eq!(
        names(&ConnectionTree::rows(&all, "deep", &set(&["clients", "clients/acme"]))),
        ["v Clients 1", "  v Acme 1", "    v EU 1", "      Deep"]
    );
    assert_eq!(
        names(&ConnectionTree::rows(&all, "acme", &BTreeSet::new())),
        ["v Clients 3", "  v Acme 3", "    Alpha", "    Zeta", "    v EU 1", "      Deep"]
    );
    let groups: Vec<Vec<String>> = ConnectionTree::groups(&all);
    assert_eq!(
        groups,
        [
            vec!["Clients"],
            vec!["Clients", "Acme"],
            vec!["Clients", "Acme", "EU"],
            vec!["Clients", "Beta"],
            vec!["Work"]
        ]
    );
    let ids: BTreeSet<String> = ConnectionTree::rows(&all, "", &BTreeSet::new()).iter().map(|r| r.id()).collect();
    assert_eq!(ids.len(), 13, "every row has its own id");
}

#[test]
fn moving_a_group_takes_what_is_inside_along() {
    let p = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(FolderPath::moved("Acme", &p(&["Acme"]), &p(&["Clients", "Acme"])).as_deref(), Some("Clients/Acme"));
    assert_eq!(
        FolderPath::moved("acme/EU", &p(&["Acme"]), &p(&["Clients", "Acme"])).as_deref(),
        Some("Clients/Acme/EU")
    );
    assert_eq!(
        FolderPath::moved("Clients/Acme/EU", &p(&["Clients", "Acme"]), &p(&["Acme Inc"])).as_deref(),
        Some("Acme Inc/EU")
    );
    assert_eq!(
        FolderPath::moved("Acme Inc", &p(&["Acme"]), &p(&["X"])),
        None,
        "a name that only starts the same is another group"
    );
    assert_eq!(FolderPath::moved("Clients", &p(&["Clients", "Acme"]), &p(&["X"])), None);
    assert_eq!(FolderPath::moved("", &p(&["Acme"]), &p(&["X"])), None);
}

#[test]
fn tables_are_shown_in_the_folders_you_made() {
    let mut list = FolderList::default();
    assert!(list.is_empty());
    let all = ["customers", "invoices", "old_invoices", "payments", "sessions"];
    assert_eq!(tables(&list.rows(&all, |t| t.to_string(), false)), all, "without folders the list is as it was");

    list.add(" Billing / Archive/");
    list.add("billing/archive"); // there already, in other capitals
    list.add("Empty");
    assert_eq!(list.folders(), ["Billing", "Billing/Archive", "Empty"]);
    list.move_to("invoices", "Billing");
    list.move_to("payments", "billing");
    list.move_to("old_invoices", "Billing/Archive");
    list.move_to("sessions", "Auth\n"); // a folder that wasn't there is made, without the line break
    assert_eq!(list.folder_of("sessions"), "Auth");
    assert_eq!(list.folder_of("customers"), "");
    // Folders first, each with what is in it; then what is in no folder. A folder shows when it is empty.
    assert_eq!(
        tables(&list.rows(&all, |t| t.to_string(), false)),
        [
            "v Auth 1",
            "  sessions",
            "v Billing 3",
            "  v Archive 1",
            "    old_invoices",
            "  invoices",
            "  payments",
            "v Empty 0",
            "customers",
        ]
    );
    assert_eq!(list.paths(), [vec!["Auth"], vec!["Billing"], vec!["Billing", "Archive"], vec!["Empty"]]);

    list.closed = set(&["billing"]);
    assert_eq!(
        tables(&list.rows(&all, |t| t.to_string(), false)),
        ["v Auth 1", "  sessions", "> Billing 3", "v Empty 0", "customers"]
    );
    // A search leaves out empty folders and opens the closed ones.
    assert_eq!(
        tables(&list.rows(&["invoices", "old_invoices"], |t| t.to_string(), true)),
        ["v Billing 2", "  v Archive 1", "    old_invoices", "  invoices"]
    );

    list.move_to("payments", "");
    assert_eq!(list.folder_of("payments"), "");
    assert_eq!(list.items().get("payments"), None);
    // A table that is gone from the database just isn't shown; its folder stays.
    assert_eq!(
        tables(&list.rows(&["customers"], |t| t.to_string(), false)),
        ["v Auth 0", "> Billing 0", "v Empty 0", "customers"]
    );
}

#[test]
fn renaming_and_removing_a_folder_keeps_every_table() {
    let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    };
    let mut list = FolderList::default();
    list.move_to("invoices", "Billing");
    list.move_to("old_invoices", "Billing/Archive");
    list.move_to("billing_notes", "Billing Notes");
    list.add("Billing/Archive/2019");
    list.closed = set(&["billing/archive", "billing notes"]);

    list.rename(&["Billing".into()], "Money/Billing");
    assert_eq!(
        list.items(),
        &map(&[
            ("invoices", "Money/Billing"),
            ("old_invoices", "Money/Billing/Archive"),
            ("billing_notes", "Billing Notes")
        ])
    );
    assert_eq!(
        list.paths(),
        [
            vec!["Billing Notes"],
            vec!["Money"],
            vec!["Money", "Billing"],
            vec!["Money", "Billing", "Archive"],
            vec!["Money", "Billing", "Archive", "2019"]
        ]
    );
    assert_eq!(list.closed, set(&["money/billing/archive", "billing notes"]), "closed folders stay closed");
    let before = list.clone();
    list.rename(&["Money".into()], " / ");
    assert_eq!(list, before, "an empty name isn't a rename");

    // Removing a folder takes the folders inside it too; what was in them goes one folder up.
    list.remove(&["Money".into(), "Billing".into()]);
    assert_eq!(
        list.items(),
        &map(&[("invoices", "Money"), ("old_invoices", "Money"), ("billing_notes", "Billing Notes")])
    );
    assert_eq!(list.paths(), [vec!["Billing Notes"], vec!["Money"]]);
    assert_eq!(list.closed, set(&["billing notes"]));
    list.remove(&["Money".into()]);
    assert_eq!(list.items(), &map(&[("billing_notes", "Billing Notes")]));
    list.remove(&["Billing Notes".into()]);
    assert!(list.is_empty());
}
