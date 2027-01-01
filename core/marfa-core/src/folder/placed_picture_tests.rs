use super::test_support::{ScannedDir, changed_elsewhere, landed, scanned_folder_with};
use super::*;

struct Trip {
    dir: ScannedDir,
    folder: Folder,
    note: String,
    picture: String,
}

fn trip() -> Trip {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        None,
    );
    std::fs::create_dir(dir.path().join("Trips")).unwrap();
    std::fs::write(dir.path().join("Trips/image.png"), [7, 7, 5]).unwrap();
    std::fs::write(
        dir.path().join("Trips/A.md"),
        "---\ntitle: A\n---\n![](image.png)\n",
    )
    .unwrap();
    folder.scan().unwrap();
    let (note, picture) = (
        landed(&folder, "Trips/A.md"),
        landed(&folder, "Trips/image.png"),
    );
    folder.pull().unwrap();
    let trip = Trip {
        dir,
        folder,
        note,
        picture,
    };
    trip.sent();
    trip
}

impl Trip {
    fn sent(&self) {
        let conn = self.folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
    }

    fn placed_elsewhere(&self, path: &str) {
        let mut edge = self
            .folder
            .placement(&self.picture)
            .unwrap()
            .unwrap()
            .as_wire();
        edge.properties.insert("path".into(), path.into());
        edge.version += 1;
        crate::store::put_server_edge(&self.folder.core.conn().unwrap(), &edge).unwrap();
    }

    fn moved(&self, from: &str, to: &str) {
        let to = self.dir.path().join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(self.dir.path().join(from), to).unwrap();
    }

    fn says(&self, body: &str) {
        let note = self.dir.path().join("Trips/A.md");
        let text = std::fs::read_to_string(&note).unwrap();
        std::fs::write(&note, text.replacen("![](image.png)", body, 1)).unwrap();
    }

    fn rests_at(&self, path: &str, case: &str) {
        for _ in 0..2 {
            self.folder.pull().unwrap();
            self.folder.scan().unwrap();
            let edge = self.folder.placement(&self.picture).unwrap();
            assert_eq!(
                placement::placed_path(edge.as_ref()).as_deref(),
                Some(path),
                "{case}"
            );
            let bound = state::bound_to_item(&self.folder.core.conn().unwrap(), &self.picture);
            assert_eq!(bound.unwrap().unwrap().path, path, "{case}");
            assert!(self.dir.path().join(path).exists(), "{case}");
        }
    }
}

#[test]
fn a_text_changed_elsewhere_moves_a_picture_only_from_where_it_is_placed() {
    let trip = trip();
    changed_elsewhere(&trip.folder, &trip.note, "![](photos/image.png)");
    trip.rests_at("Trips/photos/image.png", "the text moves it");

    // The device slept while the text moved it again and a person then moved the file.
    trip.sent();
    changed_elsewhere(&trip.folder, &trip.note, "![](other/image.png)");
    trip.placed_elsewhere("Pictures/image.png");
    trip.rests_at("Pictures/image.png", "a later placement");

    trip.sent();
    changed_elsewhere(&trip.folder, &trip.note, "words ![](other/image.png)");
    trip.rests_at("Pictures/image.png", "words alone");
}

#[test]
fn a_note_moved_alone_takes_its_picture_and_one_moved_with_its_picture_leaves_it() {
    for (note, picture, rests) in [
        ("Work/A.md", None, "Work/image.png"),
        (
            "Work/A.md",
            Some("Pictures/image.png"),
            "Pictures/image.png",
        ),
        ("Work/A.md", Some("Zoo/image.png"), "Zoo/image.png"),
    ] {
        let trip = trip();
        trip.moved("Trips/A.md", note);
        if let Some(picture) = picture {
            trip.moved("Trips/image.png", picture);
        }
        trip.folder.scan().unwrap();
        trip.rests_at(rests, rests);
    }
}

#[test]
fn a_text_put_back_elsewhere_takes_a_picture_back() {
    let trip = trip();
    trip.moved("Trips/image.png", "Pictures/image.png");
    trip.says("![](../Pictures/image.png)");
    trip.folder.scan().unwrap();
    trip.rests_at("Pictures/image.png", "moved with its text");
    trip.sent();
    changed_elsewhere(&trip.folder, &trip.note, "![](image.png)");
    trip.rests_at("Trips/image.png", "the text put back");
}

#[test]
fn a_picture_shown_twice_in_a_note_moves_once_both_embeds_name_its_new_path() {
    for elsewhere in [false, true] {
        let trip = trip();
        let says = |body: &str, whole: &str| {
            trip.sent();
            if elsewhere {
                changed_elsewhere(&trip.folder, &trip.note, whole);
            } else {
                trip.says(body);
                trip.folder.scan().unwrap();
            }
        };
        let (old, new) = ("![](image.png)", "![](photos/image.png)");
        says(&format!("{old}\n{old}"), &format!("{old}\n{old}"));
        trip.rests_at("Trips/image.png", "shown twice");
        says(new, &format!("{new}\n{old}"));
        trip.rests_at("Trips/image.png", "one embed changed");
        says(new, &format!("{new}\n{new}"));
        trip.rests_at("Trips/photos/image.png", "both changed");
    }
}
