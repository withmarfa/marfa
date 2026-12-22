//! The moves between an item's states, and the writes an item in the bin takes.

use crate::edges::OnDelete;

/// Whether an item in `from` may move to `to` (`items/transition`). A move to the state the item is in is not one.
pub fn moves(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("active", "archived" | "trashed")
            | ("archived", "active" | "trashed")
            | ("trashed", "active")
    )
}

/// A write by what it does to the item it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// An edit, a delete, or a write of the item's tags or an extension namespace.
    Item,
    /// An edge from the item.
    EdgeFrom,
    /// An edge to the item, of a type with this `cascade_on_delete`.
    EdgeTo(OnDelete),
}

/// Whether an item in `state` refuses `write` as it refuses a write to an item that is not there (`items/write-in-bin`, `edges/create-end-in-bin`).
/// An item in the bin takes only a part that arrives late (`edges/parts-late-accepted`).
pub fn bin_refuses(state: &str, write: Write) -> bool {
    state == "trashed" && write != Write::EdgeTo(OnDelete::WithHosts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [&str; 4] = ["active", "archived", "trashed", "revoked"];

    #[test]
    fn the_graph_holds_five_moves() {
        let held: Vec<(&str, &str)> = STATES
            .iter()
            .flat_map(|from| STATES.iter().map(move |to| (*from, *to)))
            .filter(|(from, to)| moves(from, to))
            .collect();
        assert_eq!(
            held,
            [
                ("active", "archived"),
                ("active", "trashed"),
                ("archived", "active"),
                ("archived", "trashed"),
                ("trashed", "active"),
            ]
        );
    }

    #[test]
    fn an_item_in_the_bin_takes_only_a_part_arriving_late() {
        let writes = [
            Write::Item,
            Write::EdgeFrom,
            Write::EdgeTo(OnDelete::Orphan),
            Write::EdgeTo(OnDelete::Cascade),
            Write::EdgeTo(OnDelete::Block),
            Write::EdgeTo(OnDelete::WithHosts),
        ];
        for state in ["active", "archived"] {
            assert!(writes.iter().all(|write| !bin_refuses(state, *write)));
        }
        let taken: Vec<Write> = writes
            .into_iter()
            .filter(|write| !bin_refuses("trashed", *write))
            .collect();
        assert_eq!(taken, [Write::EdgeTo(OnDelete::WithHosts)]);
    }
}
