use std::path::Path;
use std::sync::OnceLock;

use marfa_rules::pattern::{self, Line, dot_names};
use regex::{Regex, RegexSet};
use unicode_normalization::UnicodeNormalization;

use crate::Result;
use crate::error::CoreError;

const STATE: &[&str] = &[".marfa"];

const JUNK: &[&str] = &[
    ".DS_Store",
    "Thumbs.db",
    "._*",
    ".Spotlight-V100",
    ".Trashes",
    // A class, because a gitignore line loses a trailing `\r` as whitespace.
    "Icon[\r]",
    "desktop.ini",
];

const SWAP: &[&str] = &[
    "*.swp",
    "*~",
    ".#*",
    // Escaped, because a gitignore line opening with `#` is a comment.
    "\\#*#",
    "~$*",
    "*.tmp",
    ".~lock.*#",
    "*___jb_tmp___",
    "*___jb_old___",
    "*.crswap",
    "*.crdownload",
    "*.part",
    "*.download",
];

const SECRETS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".git-credentials",
    "credentials",
    "*credentials.json",
    "credentials.db",
];

const PACKAGES: &[&str] = &[
    "app",
    "bundle",
    "pages",
    "numbers",
    "key",
    "photoslibrary",
    "xcodeproj",
    "rtfd",
];

pub struct Lists {
    machine: &'static Patterns,
    secrets: &'static Patterns,
    include: Patterns,
    dotted: Patterns,
    dotted_names: Vec<DotName>,
    ignore: Patterns,
    lines: (Vec<String>, Vec<String>),
    // None where an `include` line can match in any directory.
    starts: Option<Vec<Vec<String>>>,
}

struct Patterns {
    original: Lines,
    folded: Lines,
}

struct Lines {
    set: RegexSet,
    lines: Vec<Line>,
}

impl Lines {
    fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn matched(&self, path: &str, is_dir: bool) -> Option<&Line> {
        self.set
            .matches(path)
            .into_iter()
            .rev()
            .map(|at| &self.lines[at])
            .find(|line| !line.is_only_dir || is_dir)
    }
}

struct DotName {
    original: Regex,
    folded: Regex,
}

impl DotName {
    fn is_match(&self, name: &str) -> bool {
        self.original.is_match(name) || self.folded.is_match(&marfa_rules::names::folded(name))
    }
}

impl Lists {
    pub fn new(include: &[String], ignore: &[String]) -> Result<Lists> {
        let owned = |lines: &[&str]| {
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        };
        let dotted: Vec<String> = include
            .iter()
            .filter(|line| line.trim_start().starts_with('!') || !dot_names(line).is_empty())
            .cloned()
            .collect();
        let mut dotted_names = Vec::new();
        for name in include
            .iter()
            .filter(|line| !line.trim_start().starts_with('!'))
            .flat_map(|line| dot_names(line))
        {
            let (original, folded) = pattern::name_regexes(&name).map_err(CoreError::Invalid)?;
            dotted_names.push(DotName { original, folded });
        }
        static BUILT_IN: OnceLock<(Patterns, Patterns)> = OnceLock::new();
        let (machine, secrets) = BUILT_IN.get_or_init(|| {
            (
                built("built-in", &owned(&[STATE, JUNK, SWAP].concat()))
                    .expect("the built-in lines are patterns"),
                built("built-in", &owned(SECRETS)).expect("the built-in lines are patterns"),
            )
        });
        let lines = (include.to_vec(), ignore.to_vec());
        let include = built("include", include)?;
        let starts = include
            .original
            .lines
            .iter()
            .filter(|line| !line.is_whitelist)
            .map(|line| Some(line.start.clone()).filter(|start| !start.is_empty()))
            .collect::<Option<Vec<_>>>()
            .filter(|_| !include.original.is_empty());
        Ok(Lists {
            machine,
            secrets,
            include,
            dotted: built("include", &dotted)?,
            dotted_names,
            ignore: built("ignore", ignore)?,
            lines,
            starts,
        })
    }

    pub(super) fn entering_all(&self) -> Option<Lists> {
        self.starts.as_ref()?;
        let lists = Lists::new(&self.lines.0, &self.lines.1).expect("the same lines compiled");
        Some(Lists {
            starts: None,
            ..lists
        })
    }

    pub(super) fn same_rules(&self, other: &Lists) -> bool {
        self.lines == other.lines
    }

    pub(super) fn wider(include: &[String]) -> Result<Lists> {
        let mut lines = vec!["*".to_string()];
        lines.extend(
            include
                .iter()
                .filter(|line| !line.trim_start().starts_with('!') && !dot_names(line).is_empty())
                .cloned(),
        );
        Lists::new(&lines, &[])
    }

    pub fn takes(&self, relative: &str) -> bool {
        let path: String = relative.nfc().collect();
        let folded = marfa_rules::names::folded(&path);
        if [self.machine, self.secrets, &self.ignore]
            .into_iter()
            .any(|list| hit(list, &path, &folded, false))
        {
            return false;
        }
        if !self.include.original.is_empty() && !hit(&self.include, &path, &folded, false) {
            return false;
        }
        let (name, directories) = path
            .rsplit_once('/')
            .map_or((path.as_str(), ""), |(dirs, name)| (name, dirs));
        if directories
            .split('/')
            .filter(|dir| dir.starts_with('.'))
            .any(|dir| !self.dotted_names.iter().any(|glob| glob.is_match(dir)))
        {
            return false;
        }
        !name.starts_with('.') || hit(&self.dotted, &path, &folded, false)
    }

    pub(super) fn secret(&self, relative: &str) -> bool {
        let path: String = relative.nfc().collect();
        hit(
            self.secrets,
            &path,
            &marfa_rules::names::folded(&path),
            false,
        )
    }

    pub(super) fn enters(&self, relative: &str) -> bool {
        let path: String = relative.nfc().collect();
        let folded = marfa_rules::names::folded(&path);
        let begins = |start: &Vec<String>| {
            start
                .iter()
                .zip(folded.split('/'))
                .all(|(name, at)| name == at)
        };
        if hit(self.machine, &path, &folded, true)
            || hit(&self.ignore, &path, &folded, true)
            || self
                .starts
                .as_ref()
                .is_some_and(|starts| !starts.iter().any(begins))
        {
            return false;
        }
        let name = path.rsplit('/').next().unwrap_or(&path);
        !name.starts_with('.') || self.dotted_names.iter().any(|glob| glob.is_match(name))
    }
}

pub(super) fn machine_name(name: &str) -> bool {
    static MACHINE: OnceLock<Patterns> = OnceLock::new();
    let machine = MACHINE.get_or_init(|| {
        let lines: Vec<String> = JUNK.iter().map(|line| line.to_string()).collect();
        built("built-in", &lines).expect("the built-in lines are patterns")
    });
    let name: String = name.nfc().collect();
    hit(machine, &name, &marfa_rules::names::folded(&name), false)
}

fn hit(list: &Patterns, path: &str, folded: &str, mut is_dir: bool) -> bool {
    let (mut path, mut folded) = (path, folded);
    loop {
        let matched = [
            list.original.matched(path, is_dir),
            list.folded.matched(folded, is_dir),
        ]
        .into_iter()
        .flatten()
        .max_by_key(|line| line.index);
        if let Some(line) = matched {
            return !line.is_whitelist;
        }
        let (Some((parent, _)), Some((folded_parent, _))) =
            (path.rsplit_once('/'), folded.rsplit_once('/'))
        else {
            return false;
        };
        (path, folded, is_dir) = (parent, folded_parent, true);
    }
}

fn built(list: &str, lines: &[String]) -> Result<Patterns> {
    let built = pattern::build_list(list, lines).map_err(CoreError::Invalid)?;
    let lines = |set: pattern::Set| Lines {
        set: set.set,
        lines: set.lines,
    };
    Ok(Patterns {
        original: lines(built.original),
        folded: lines(built.folded),
    })
}

pub(super) fn is_package_at(path: &Path, directory: &crate::directory::Directory) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    PACKAGES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
        || system::marks(extension, directory.file())
}

#[cfg(all(test, target_os = "macos"))]
fn is_package(path: &Path) -> bool {
    crate::directory::Directory::open(&path.canonicalize().unwrap())
        .is_ok_and(|directory| is_package_at(path, &directory))
}

pub(super) fn in_package(root: &crate::directory::Directory, relative: &str) -> bool {
    let mut directory = root.clone();
    let mut label = std::path::PathBuf::new();
    let mut names = relative.split('/').peekable();
    while let Some(name) = names.next() {
        if names.peek().is_none() {
            break;
        }
        label.push(name);
        let Ok(child) = directory.child(Path::new(name), false) else {
            return false;
        };
        if is_package_at(&label, &child) {
            return true;
        }
        directory = child;
    }
    false
}

#[cfg(target_os = "macos")]
mod system {
    use core_foundation::{base::TCFType, string::CFString};
    use std::ffi::{c_char, c_void};
    use xattr::FileExt;
    type Object = *const c_void;
    #[link(name = "UniformTypeIdentifiers", kind = "framework")]
    unsafe extern "C" {
        static UTTypePackage: Object;
        static UTTypeDirectory: Object;
    }
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Object;
        fn sel_registerName(name: *const c_char) -> Object;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    pub(super) fn marks(extension: &str, directory: &std::fs::File) -> bool {
        if directory
            .get_xattr("com.apple.FinderInfo")
            .ok()
            .flatten()
            .is_some_and(|info| info.len() >= 10 && info[8] & 0x20 != 0)
        {
            return true;
        }
        let extension = CFString::new(extension);
        // SAFETY: these are the Objective-C signatures declared by UTType.h.
        // CFString is toll-free bridged to NSString, and all autoreleased
        // objects stay inside this thread's pool until the conformance check.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let type_for: unsafe extern "C" fn(Object, Object, Object, Object) -> Object =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let conforms: unsafe extern "C" fn(Object, Object, Object) -> bool =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let kind = type_for(
                objc_getClass(c"UTType".as_ptr()),
                sel_registerName(c"typeWithFilenameExtension:conformingToType:".as_ptr()),
                extension.as_concrete_TypeRef().cast(),
                UTTypeDirectory,
            );
            let package = !kind.is_null()
                && conforms(
                    kind,
                    sel_registerName(c"conformsToType:".as_ptr()),
                    UTTypePackage,
                );
            objc_autoreleasePoolPop(pool);
            package
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub(super) fn marks(_extension: &str, _directory: &std::fs::File) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(include: &[&str], ignore: &[&str]) -> Lists {
        let owned = |lines: &[&str]| {
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        };
        Lists::new(&owned(include), &owned(ignore)).unwrap()
    }

    #[test]
    fn an_include_narrows_and_an_ignore_removes_even_from_it() {
        let narrowed = lists(&["Notes/", "*.txt"], &["Notes/drafts/"]);
        assert!(narrowed.takes("Notes/plan.md"));
        assert!(narrowed.takes("elsewhere/list.txt"));
        assert!(!narrowed.takes("elsewhere/plan.md"));
        assert!(!narrowed.takes("Notes/drafts/plan.md"));
        assert!(!narrowed.enters("Notes/drafts"));
        assert!(narrowed.takes("notes/Plan.md"));
        assert!(lists(&["Caf\u{e9}/"], &[]).takes("Cafe\u{301}/menu.md"));
    }

    #[test]
    fn an_include_reaches_a_dot_led_path_only_where_it_names_one() {
        let dotted = lists(&[".notes/", "*.md"], &[]);
        assert!(dotted.enters(".notes"));
        assert!(dotted.takes(".notes/a.md"));
        assert!(dotted.takes(".notes/deep/a.md"));
        assert!(!dotted.enters(".git"));
        assert!(!dotted.takes(".git/a.md"));
        assert!(!dotted.enters(".marfa"));
        assert!(!lists(&[".marfa/"], &[]).takes(".marfa/folder.yaml"));
    }

    #[test]
    fn an_include_enters_only_the_directories_its_lines_start_at() {
        let named = lists(
            &["/Notes/", "Caf\u{c9}/20\\*/*.md", "!Other/", "/one.md"],
            &[],
        );
        for path in ["Notes", "notes/Deep/er", "cafe\u{301}", "Caf\u{e9}/20*/x"] {
            assert!(named.enters(path), "{path:?}");
        }
        for path in [
            "Other",
            "Notes2",
            "Deep/Notes",
            "Caf\u{e9}/2026",
            "Notes/.git",
        ] {
            assert!(!named.enters(path), "{path:?}");
        }
        for line in [
            "*.md",
            "Notes",
            "Notes/",
            "**/x",
            "N*/x",
            "[N]otes/x",
            "{a,b}/x",
        ] {
            assert!(lists(&["/Notes/", line], &[]).enters("Other"), "{line:?}");
        }
        assert!(lists(&["", "# a comment"], &[]).enters("Other"));
    }

    #[test]
    fn every_directory_above_a_file_the_lists_take_is_entered() {
        let names = [
            "a", "A", "\u{e9}", "E\u{301}", "\u{df}", "SS", "\u{130}", "i\u{307}", "\u{3c2}",
            "\u{3a3}", "*", "]", ".n", "a b",
        ];
        let parts = [
            "a",
            "A",
            "\\a",
            "\u{e9}",
            "E\\\u{301}",
            "\u{df}",
            "ss",
            "\u{130}",
            "i\u{307}",
            "\u{3a3}",
            "\\*",
            "]",
            "[a",
            ".n",
            "a\\ b",
            "",
            "**",
            "*",
            "?",
            "[a-c]",
            "{a,\u{e9}}",
            "{a/a,b}",
        ];
        let mut state = 4476u32;
        let mut below = |bound: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as usize % bound
        };
        let (mut taken, mut unentered) = (0, 0);
        for _ in 0..800 {
            let include: Vec<String> = (0..=below(2))
                .map(|_| {
                    let opening = ["", "", "", "/", "!", "\\!"][below(6)];
                    let line: Vec<&str> =
                        (0..=below(3)).map(|_| parts[below(parts.len())]).collect();
                    format!("{opening}{}{}", line.join("/"), ["", "/"][below(2)])
                })
                .collect();
            let Ok(lists) = Lists::new(&include, &[]) else {
                continue;
            };
            for _ in 0..30 {
                let path: Vec<&str> = (0..=below(4)).map(|_| names[below(names.len())]).collect();
                let path = path.join("/");
                let left = path
                    .match_indices('/')
                    .map(|(at, _)| &path[..at])
                    .find(|directory| !lists.enters(directory));
                if lists.takes(&path) {
                    taken += 1;
                    assert_eq!(left, None, "{include:?} takes {path:?}");
                }
                unentered += usize::from(left.is_some_and(|left| !left.contains('.')));
            }
        }
        assert!(taken > 1_000 && unentered > 1_000, "{taken}, {unentered}");
    }

    #[test]
    fn a_wider_look_enters_what_the_folder_includes_and_everything_else() {
        let wider = Lists::wider(&["*.md".into(), ".notes/".into(), "!.notes/x".into()]).unwrap();
        assert!(wider.enters(".notes"));
        assert!(wider.takes(".notes/plan.md"));
        assert!(wider.takes(".notes/x"));
        assert!(wider.takes("photo.png"));
        assert!(!wider.enters(".git"));
        assert!(!wider.takes(".env"));
    }

    #[test]
    fn a_built_in_line_stands_whatever_the_lists_say() {
        let reaching = lists(&[".env", "*.pem", ".DS_Store", "*.swp", "*"], &[]);
        for path in [
            ".env",
            "deep/.env.local",
            "server.pem",
            "Server.PEM",
            "ssh/id_ed25519",
            "id_rsa.pub",
            "Deep/credentials",
            "gcloud/application_default_credentials.json",
            ".DS_Store",
            "._photo.jpg",
            "Icon\r",
            "desktop.ini",
            "note.md.swp",
            "note.md~",
            "~$report.docx",
            ".~lock.sheet.ods#",
            "draft.tmp",
            "#note.md#",
            "Deep/#note.md#",
            "notes.txt___jb_tmp___",
            "notes.txt___jb_old___",
            "page.html.crswap",
            "report.pdf.crdownload",
            "archive.zip.part",
            "movie.mov.download",
            "image.png.download/image.png",
        ] {
            assert!(!reaching.takes(path), "{path:?} was taken");
        }
        assert!(reaching.takes("note.md"));
        assert!(reaching.takes("Icon"));
        assert!(reaching.takes("#hashtag.md"));
        assert!(!reaching.enters("image.png.download"));
    }

    #[test]
    fn refuses_a_line_that_is_not_a_pattern() {
        let bad = vec!["a{b".to_string()];
        assert!(Lists::new(&bad, &[]).is_err());
        assert!(Lists::new(&[], &bad).is_err());
    }

    #[test]
    fn literal_folding_preserves_classes_and_escaped_metacharacters() {
        for pattern in ["[A-z]CAFÉ.md", "[Z-a]CAFÉ.md"] {
            let included = lists(&[pattern], &[]);
            assert!(included.takes("_Cafe\u{301}.md"));
            assert!(!included.takes("5Café.md"));
        }
        for (pattern, name) in [
            ("[]A-Z]CAFÉ.md", "]café.md"),
            ("[!A-Z]CAFÉ.md", "5café.md"),
            ("[CAFÉ.md", "[café.md"),
            (r"\[CAFÉ\].md", "[café].md"),
            (r"\?CAFÉ.md", "?café.md"),
            (r"\!CAFÉ.md", "!café.md"),
            (r"\#CAFÉ.md", "#café.md"),
            (r"\{CAFÉ\}.md", "{café}.md"),
            (r"\\CAFÉ.md", "\\café.md"),
            (r"CAFÉ.md\ ", "café.md "),
            ("\\J\u{30c}.md", "ǰ.md"),
            ("J\\\u{30c}.md", "ǰ.md"),
            ("{CAFÉ,ÉTÉ}.md", "été.md"),
        ] {
            assert!(lists(&[pattern], &[]).takes(name), "{pattern:?}, {name:?}");
        }
        assert!(Lists::new(&["[z-a]".into()], &[]).is_err());
        assert!(Lists::new(&[], &["[z-a]".into()]).is_err());
    }

    #[test]
    fn a_class_or_a_question_mark_matches_one_character_outside_ascii() {
        for (pattern, name, matches) in [
            ("caf[\u{e9}\u{e8}].md", "caf\u{e9}.md", true),
            ("caf[\u{e9}\u{e8}].md", "caf\u{e8}.md", true),
            ("caf[\u{e9}\u{e8}].md", "cafe.md", false),
            ("caf[\u{e0}-\u{ea}].md", "caf\u{e9}.md", true),
            ("caf[\u{e0}-\u{ea}].md", "caf\u{eb}.md", false),
            ("CAF[\u{c9}].md", "caf\u{e9}.md", true),
            ("caf[\u{e9}].md", "cafe\u{301}.md", true),
            ("caf[!\u{e9}].md", "caf\u{e8}.md", true),
            ("caf[!\u{e9}].md", "caf\u{e9}.md", false),
            ("caf?.md", "caf\u{e9}.md", true),
            ("caf?.md", "caf.md", false),
            (
                "\u{65e5}[\u{672c}]?.md",
                "\u{65e5}\u{672c}\u{8a9e}.md",
                true,
            ),
        ] {
            assert_eq!(
                !lists(&[], &[pattern]).takes(name),
                matches,
                "{pattern:?}, {name:?}"
            );
        }
        assert!(lists(&[".caf[\u{e9}]/"], &[]).enters(".caf\u{e9}"));
    }

    #[test]
    fn a_literal_matches_a_name_character_that_folds_with_it_and_a_wildcard_takes_one() {
        for (pattern, name) in [
            ("\u{c9}?.md", "\u{e9}\u{df}.md"),
            ("\u{c9}[\u{df}].md", "\u{e9}\u{df}.md"),
            ("\u{c9}[\u{df}].md", "\u{e9}\u{1e9e}.md"),
            ("\u{c9}*.md", "\u{e9}\u{df}\u{df}.md"),
            ("\u{c9}?.md", "\u{e9}\u{1e9e}.md"),
            ("S?.md", "\u{17f}\u{df}.md"),
            ("\u{17f}?.md", "S\u{df}.md"),
            ("\u{17f}", "S"),
            ("S", "\u{17f}"),
            ("K?", "\u{212a}x"),
            ("STRASSE.md", "Stra\u{df}e.md"),
            ("stra\u{df}e.md", "STRASSE.md"),
            ("\u{3a3}?", "\u{3c2}x"),
        ] {
            assert!(
                !lists(&[], &[pattern]).takes(name),
                "ignore {pattern:?}, {name:?}"
            );
            assert!(
                lists(&[pattern], &[]).takes(name),
                "include {pattern:?}, {name:?}"
            );
        }
        for (pattern, name) in [
            ("\u{c9}?.md", "e\u{df}.md"),
            ("\u{c9}?.md", "\u{e9}.md"),
            ("\u{c9}[\u{df}].md", "\u{e9}s.md"),
            ("\u{c9}?.md", "x\u{df}.md"),
        ] {
            assert!(
                lists(&[], &[pattern]).takes(name),
                "ignore {pattern:?}, {name:?}"
            );
            assert!(
                !lists(&[pattern], &[]).takes(name),
                "include {pattern:?}, {name:?}"
            );
        }
        let dotted = lists(&[".\u{c9}?/**"], &[]);
        assert!(dotted.enters(".\u{e9}\u{df}"));
        assert!(dotted.takes(".\u{e9}\u{df}/note.md"));
    }

    #[test]
    fn a_wildcard_crosses_a_newline_in_a_name() {
        let bare = lists(&[], &[]);
        assert!(!bare.takes("keys\n/id_rsa"));
        assert!(!bare.takes("a\nb/server.pem"));
        assert!(!bare.takes("}\n/k~~"));
        assert!(lists(&["docs/**"], &[]).takes("docs/a\nb.md"));
        assert!(!lists(&[], &["drafts/**"]).takes("drafts/a\nb.md"));
        assert!(lists(&[".a*/"], &[]).enters(".a\nb"));
    }

    #[test]
    fn case_is_ignored_as_names_compare_and_no_further() {
        assert!(lists(&[], &["I"]).takes("\u{131}"));
        assert!(!lists(&[], &["k"]).takes("\u{212a}"));
        assert!(!lists(&[], &["S"]).takes("\u{17f}"));
        assert!(!lists(&[], &["[s]x"]).takes("\u{17f}x"));
        assert!(!lists(&[], &["*\u{3c3}.md"]).takes("\u{3bb}\u{3cc}\u{3b3}\u{3bf}\u{3c2}.md"));
        assert!(!lists(&[], &["stra\u{df}e.md"]).takes("STRASSE.md"));
        assert!(!lists(&[], &["CAF\u{c9}.md"]).takes("caf\u{e9}.md"));
        assert!(!lists(&[], &["[a-c]*.MD"]).takes("B.md"));
        assert!(!lists(&[], &["[!a-c]*.md"]).takes("D.md"));
        assert!(lists(&[], &["[!a-c]*.md"]).takes("C.md"));
        assert!(lists(&[], &["[!\u{c9}]*.md"]).takes("\u{e9}.md"));
        assert!(lists(&[], &["[!\u{c9}]*.md"]).takes("\u{c9}.md"));
        assert!(lists(&[], &["[!\u{e9}]*.md"]).takes("\u{c9}.md"));
        assert!(lists(&[], &["[!\u{c0}-\u{de}]x"]).takes("\u{e0}x"));
        assert!(!lists(&[], &["[!\u{c9}]*.md"]).takes("\u{e8}.md"));
        assert!(lists(&[], &["[!\u{df}]x"]).takes("\u{1e9e}x"));
        for name in ["\u{1c4}x", "\u{1c5}x", "\u{1c6}x"] {
            assert!(lists(&[], &["[!\u{1c5}]x"]).takes(name), "{name:?}");
            assert!(!lists(&[], &["[\u{1c5}]x"]).takes(name), "{name:?}");
        }
        assert!(lists(&[], &["[!\u{3b8}]x"]).takes("\u{3f4}x"));
        assert!(lists(&[], &["[!\u{1f80}]x"]).takes("\u{1f88}x"));
    }

    #[test]
    fn a_long_list_compiles_within_the_bound() {
        let long: Vec<String> = (0..200).map(|i| format!("*cache{i}*")).collect();
        let lists = Lists::new(&[], &long).unwrap();
        assert!(!lists.takes("a/xcache199y.md"));
        assert!(lists.takes("a/notes.md"));
        let too_long: Vec<String> = (0..4000).map(|i| format!("*cache{i}*")).collect();
        assert!(Lists::new(&[], &too_long).is_err());
    }

    #[test]
    fn a_line_naming_only_directories_never_names_the_folder_itself() {
        assert!(!lists(&["*/"], &[]).takes("top.md"));
        assert!(lists(&["*/"], &[]).takes("deep/top.md"));
        assert!(!lists(&["/"], &[]).takes("top.md"));
        assert!(lists(&[], &["**/"]).takes("top.md"));
    }

    #[test]
    fn wildcard_matching_keeps_the_original_name_alongside_its_folded_form() {
        assert!(lists(&["??.md"], &[]).takes("İ.md"));
        assert!(!lists(&[], &["??.md"]).takes("İ.md"));
        let dotted = lists(&[".??/**"], &[]);
        assert!(dotted.enters(".İ"));
        assert!(dotted.takes(".İ/note.md"));
    }

    #[test]
    fn line_order_is_shared_by_original_and_folded_matches() {
        assert!(!lists(&["??.md", "!i\u{307}.md"], &[]).takes("İ.md"));
        assert!(lists(&["!i\u{307}.md", "??.md"], &[]).takes("İ.md"));
        assert!(lists(&[], &["??.md", "!i\u{307}.md"]).takes("İ.md"));
        assert!(!lists(&[], &["!i\u{307}.md", "??.md"]).takes("İ.md"));

        let mut ignore = vec![""; 12];
        ignore[2] = "??.md";
        ignore[10] = "!i\u{307}.md";
        assert!(lists(&[], &ignore).takes("İ.md"));
        ignore.swap(2, 10);
        assert!(!lists(&[], &ignore).takes("İ.md"));
    }

    #[test]
    fn both_forms_match_the_path_before_considering_its_parents() {
        assert!(!lists(&["!i\u{307}/keep.md", "??/"], &[]).takes("İ/keep.md"));
        assert!(lists(&["i\u{307}/keep.md", "!??/"], &[]).takes("İ/keep.md"));
        assert!(!lists(&[], &["i\u{307}/keep.md", "!??/"]).takes("İ/keep.md"));
        assert!(lists(&[], &["!i\u{307}/keep.md", "??/"]).takes("İ/keep.md"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_directory_the_system_marks_is_a_package() {
        let dir = tempfile::tempdir().unwrap();
        let marked = dir.path().join("Thing.mystery");
        std::fs::create_dir(&marked).unwrap();
        assert!(
            !is_package(&marked),
            "an unmarked directory read as a package"
        );
        let mut info = [0u8; 32];
        info[8] = 0x20;
        let set = std::process::Command::new("xattr")
            .args(["-wx", "com.apple.FinderInfo"])
            .arg(
                info.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            )
            .arg(&marked)
            .status()
            .unwrap();
        assert!(set.success());
        assert!(
            is_package(&marked),
            "a directory the system marks was not read as a package"
        );
    }
}
