use super::walk::{changed_at, within_settle};
use super::*;

#[cfg(unix)]
#[test]
fn a_large_walk_keeps_descriptors_available() {
    // Names the file the child writes once it has run to its end, so a
    // filter that matches no test cannot pass as a clean exit.
    const CHILD: &str = "MARFA_TEST_LARGE_WALK_CHILD";
    let Some(marker) = std::env::var_os(CHILD) else {
        let scratch = tempfile::tempdir().unwrap();
        let marker = scratch.path().join("ran");
        let output = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 128; exec \"$@\"", "large-walk"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "folder::walk_tests::a_large_walk_keeps_descriptors_available",
                "--nocapture",
            ])
            .env(CHILD, &marker)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            marker.exists(),
            "the child exited cleanly without running the walk, so its test \
             filter matches no test\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for at in 0..256 {
        std::fs::write(root.join(format!("note-{at}.md")), "original note").unwrap();
    }
    let directory = Directory::open(&root).unwrap();
    let mut walked = Walked::default();
    walk(
        &root,
        &root,
        &directory,
        &Lists::new(&[], &[]).unwrap(),
        &mut walked,
    );
    let readable = walked
        .opened
        .values()
        .filter(|captured| captured.read().is_ok())
        .count();
    let root_present = Directory::open(&root).is_ok();
    assert_eq!(
        (walked.opened.len(), readable, root_present),
        (256, 256, true)
    );
    drop(walked);
    let mut ended = std::process::Command::new("true").spawn().unwrap();
    let gone = ended.id();
    ended.wait().unwrap();
    for at in 0..256 {
        let child = root.join(format!("child-{at}"));
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("note.md"), "original note").unwrap();
        std::fs::write(child.join(format!(".marfa-{gone}-0.tmp")), "unfinished").unwrap();
    }
    let mut walked = Walked::default();
    walk(
        &root,
        &root,
        &directory,
        &Lists::new(&[], &[]).unwrap(),
        &mut walked,
    );
    assert_eq!(walked.opened.len(), 512);
    assert_eq!(walked.left.len(), 256);
    for captured in walked.opened.values() {
        assert_eq!(captured.read().unwrap(), b"original note");
    }
    for (route, name) in &walked.left {
        route.open().unwrap().unlink(name).unwrap();
    }
    assert!(Directory::open(&root).is_ok());
    std::fs::write(marker, "ran").unwrap();
}

#[test]
fn a_walk_refuses_replaced_children_and_reads_restored_originals() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let child = root.join("child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("note.md"), "original").unwrap();
    let directory = Directory::open(&root).unwrap();
    let mut walked = Walked::default();
    walk(
        &root,
        &root,
        &directory,
        &Lists::new(&[], &[]).unwrap(),
        &mut walked,
    );
    let captured = &walked.opened[&child.join("note.md")];
    assert_eq!(captured.read().unwrap(), b"original");
    std::fs::rename(&child, root.join("original")).unwrap();
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("note.md"), "replacement").unwrap();
    assert!(captured.read().is_err());
    std::fs::rename(&child, root.join("replacement")).unwrap();
    std::fs::rename(root.join("original"), &child).unwrap();
    assert_eq!(captured.read().unwrap(), b"original");
    std::fs::rename(child.join("note.md"), child.join("original.md")).unwrap();
    std::fs::write(child.join("note.md"), "replacement file").unwrap();
    assert!(captured.read().is_err());
    assert_eq!(
        std::fs::read(root.join("replacement/note.md")).unwrap(),
        b"replacement"
    );
}

#[test]
fn reopened_identity_requires_a_known_nonzero_birth_time() {
    assert!(same_birth(Some(1), Some(1)));
    assert!(!same_birth(Some(1), Some(2)));
    assert!(!same_birth(None, None));
    assert!(!same_birth(Some(0), Some(0)));
    assert!(require_birth(Some(1)).is_ok());
    assert_eq!(
        require_birth(None).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    assert_eq!(
        require_birth(Some(0)).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
}

#[test]
fn a_binary_changed_after_walking_waits_for_settling() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("file.bin");
    std::fs::write(&path, b"original").unwrap();
    let directory = Directory::open(&root).unwrap();
    let mut walked = Walked::default();
    walk(
        &root,
        &root,
        &directory,
        &Lists::new(&[], &[]).unwrap(),
        &mut walked,
    );
    let captured = &walked.opened[&path];
    let settle = Duration::from_millis(200);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let settled = loop {
        if let Some(bytes) = captured.read_settled(Some(settle)).unwrap() {
            break bytes;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(settled, b"original".to_vec());
    while {
        std::fs::write(&path, b"still writing").unwrap();
        captured.read_settled(Some(settle)).unwrap().is_some()
    } {
        assert!(std::time::Instant::now() < deadline);
    }
}

#[test]
fn a_file_is_judged_at_the_stat_and_not_later() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("file.bin");
    std::fs::write(&path, b"still writing").unwrap();
    let directory = Directory::open(&root).unwrap();
    let mut walked = Walked::default();
    walk(
        &root,
        &root,
        &directory,
        &Lists::new(&[], &[]).unwrap(),
        &mut walked,
    );
    let captured = &walked.opened[&path];
    let changed = changed_at(&captured.metadata.borrow()).unwrap();
    let settle = Duration::from_millis(100);
    captured.looked.set((changed, changed));
    std::thread::sleep(settle * 2);
    assert!(
        captured.changed_within(settle),
        "time spent since the stat counted as the file being quiet"
    );
    captured.looked.set((changed + settle, changed + settle));
    assert!(!captured.changed_within(settle));
}

#[test]
fn a_change_is_measured_from_before_the_stat() {
    let settle = Duration::from_millis(250);
    let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let millis = Duration::from_millis;
    let at = |before: Duration, after: Duration| {
        within_settle(changed, changed + before, changed + after, settle)
    };
    assert!(at(millis(0), millis(0)));
    assert!(at(millis(249), millis(10_000)));
    assert!(!at(millis(250), millis(250)));
    let during = |after: SystemTime| within_settle(changed, changed - millis(5), after, settle);
    assert!(during(changed + millis(5)));
    assert!(during(changed));
    assert!(!during(changed - millis(1)));
}

#[test]
fn a_file_without_birth_identity_makes_its_parent_inventory_incomplete() {
    let root = Path::new("root");
    let child = root.join("child");
    let mut complete = Walked::default();
    assert!(complete.file_birth(root, &child, Some(1)));
    assert!(!complete.passed_over("child/old-name.md"));
    assert!(!complete.incomplete());
    for birth in [None, Some(0)] {
        let mut partial = Walked::default();
        assert!(!partial.file_birth(root, &child, birth));
        assert!(partial.passed_over("child/old-name.md"));
        assert_eq!(partial.directories[0].flag, "unreadable");
        assert!(!partial.passed_over("elsewhere/note.md"));
        assert!(
            partial.incomplete(),
            "an unresolved move can start outside the unread subtree"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_name_that_vanishes_as_the_walk_lists_it_is_a_problem_only_where_the_lists_would_take_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("Work")).unwrap();
    let directory = Directory::open(&root).unwrap();
    let problems = |include: &[&str], vanishes: &str| {
        std::fs::write(root.join(vanishes), "").unwrap();
        let _vanish = crate::fault::fail_on_this_thread(&format!("vanish-once-listed:{vanishes}"));
        let include: Vec<String> = include.iter().map(|line| line.to_string()).collect();
        let mut walked = Walked::default();
        let lists = Lists::new(&include, &[]).unwrap();
        walk(&root, &root, &directory, &lists, &mut walked);
        assert!(!root.join(vanishes).exists());
        let flagged = walked.directories.into_iter().map(|dir| dir.path);
        flagged.collect::<Vec<_>>()
    };
    for vanishes in ["a.txt", "Work/a.txt"] {
        assert!(problems(&["/Work/Notes/"], vanishes).is_empty());
    }
    assert_eq!(problems(&["/Work/Notes/", "/a.txt"], "a.txt"), [""]);
    assert_eq!(problems(&["/Work/Notes/", "*.txt"], "Work/a.txt"), ["Work"]);
    let kept = "Work/.marfa-kept-0.tmp";
    assert_eq!(problems(&["/Work/Notes/"], kept), ["Work"]);
}
