use sha2::{Digest, Sha256};

use super::migrate::{MIGRATIONS, Migration};
use super::schema;

struct Pin {
    version: u32,
    file: &'static str,
    /// SHA-256 of what a database made through this version holds, as the start reads it.
    holds: &'static str,
}

const PINS: &[Pin] = &[
    Pin {
        version: 1,
        file: "ccb0fa48ba010eb983eb84c15b5912ddde4bb173640de4b5f9435408b7a0725d",
        holds: "003e4d5a82a7bdce4bc2f82fc044570bc3747f6cb0174e182be32cc55c73a269",
    },
    Pin {
        version: 2,
        file: "fc117262017aafca8526bd1086ce93d94b12d446b2cc20cb650a382380137190",
        holds: "a8a75a6dfde6f987e5eed80f2f78b3b5f1ae686c5dadd647c4dd5ea53d1ddcbf",
    },
    Pin {
        version: 3,
        file: "7ec5aa22ea05121ad818dbbbcc118382f255c6f3d3f4a16aa2d6eea3da1738e7",
        holds: "8853d1530579ab4f05049e436da2fd5dc4adec057b39f995830f18b45d6e4117",
    },
    Pin {
        version: 4,
        file: "2fe7f6ae043cb6472d2c8e23578252719cdabe9091e0c718b0d6dfd329a9eb72",
        holds: "707eb5de769b9af0dae84fb38470844f5776ebdda3fd78d537834015857cd334",
    },
    Pin {
        version: 5,
        file: "0388d422fd71468a9a0871233c9d9d9e2e276f61e3abf7b89b10512d970c3b28",
        holds: "1f2509b7a45e66505c567debc64a669acd7bc509e1f921e6c4655d98115ebfb7",
    },
    Pin {
        version: 6,
        file: "9902e53a7ccc0b6be1278b31799663d641ec746545555c7f8f427cb70445e2ee",
        holds: "87fd589e8b8d80e59250b7e4fad39185f813f2ae3e65e805db3d4646f410ab6c",
    },
    Pin {
        version: 7,
        file: "f5d8d29392595c61f80a1ea2a0aaa123f2b1695995d72f965a32e147d239f77a",
        holds: "ad1aa12b3bf82a2d43d13d438e1fea23587b22a8ff585381a626b39058413536",
    },
    Pin {
        version: 8,
        file: "c7865418c4d57e5d02dd9a3ad29c07bd172ed6e3dff367d822de47ed39a52ef0",
        holds: "6b1dd0db0eefea033dc2f184d48bc3ecd55aa350e61d68468cbb1cc8f87aab86",
    },
    Pin {
        version: 9,
        file: "ac82d37e1258dcb2823a437611dfd7a33fdf218636871246e6325478d1d8fc74",
        holds: "866fa9fd3357486572e208bcdb478c57fa01dc933dca6cff7ec81eb02db556d9",
    },
    Pin {
        version: 10,
        file: "14051798eae9045b1535795734dda591d9ff7114f82e6ee3a3f3913f84b1a944",
        holds: "91e581a491a85d864b2014ce6da76d864ab1294659fd18cfcc12193c1c63505f",
    },
    Pin {
        version: 11,
        file: "ea0f1ed8f2960af84d2c7d9f87a2025d0966df324f44092415e63eb434385dde",
        holds: "9eda77607465c60f91df59e9fdb085b77969f1e953a0e5c1084cc59913174483",
    },
    Pin {
        version: 12,
        file: "5879bcd2b22952149df1001acd92966d69651e00d4b0f5ee6bfc6b69f810a5bf",
        holds: "6c59f4ba3feb967f7f8b3eab96025d4dfa0f48a48da3c5826dbfb1d870237e3d",
    },
    Pin {
        version: 13,
        file: "a07f88fa0595c02b4c4a7c1722848d6b99afda7110aa32a92ed3594a5ede7e88",
        holds: "cc2ae5bf2ca43d48dd939e4cf5e9b9ff5364a023168d6d455188428418579ebe",
    },
    Pin {
        version: 14,
        file: "7c5237f346b42cdd3b8a2069419d25227a2b8d6b635cae9e888e3bb3c066c1c6",
        holds: "7cfeb760a8a9e06e2eaf9a306fdef5c4f8b40ca8840e3429d742cf4ae90d138d",
    },
    Pin {
        version: 15,
        file: "e385cea2c16e4d1b8547fb3da54be313dbed360ad43009945ddc63a69331188d",
        holds: "9891b38cf801f740862098bfb6422b9e231740b5a1126a9fea9f7d27baebd112",
    },
    Pin {
        version: 16,
        file: "d16b46032442eaadffeff04aeeb0bb11b9a9aa020cba5c8cf10aae3c054ce0b8",
        holds: "d4de87be91244dd55c75d596d267a42109b8c919cce04a8a74b1ce1dd3f77c65",
    },
    Pin {
        version: 17,
        file: "28eedfdcc557492617b854d30a991ff5a890ad27a46cbf021c2290d30cb16a61",
        holds: "325e0ea9510dabb71cfac0aaee25fa70ae1d7bc40c77f9c070cbe9f60c5fab1c",
    },
    Pin {
        version: 18,
        file: "44bef315ca36c075eb1b4ae0e8f43ad4a3be1c175019a4f0abe047470aba6bc2",
        holds: "6565e21ad0e615e0bfdd935880300ea8f087c45d98a4c889e22b765abc1d164a",
    },
    Pin {
        version: 19,
        file: "a78758c67b5012c40852e896cee2685d48e8b38aa4aadc7caf483071e898d724",
        holds: "d5c03ddaa7bff7fdb25806a9b500a16fb75edbd882d86a28223f577bd174d200",
    },
    Pin {
        version: 20,
        file: "f14f30d8bc9140ed58c5a359b33a69d30f5ccf56086f7185c295a5d14b908b18",
        holds: "62e2af07a4ce34008b5f4b6037c2d68a91ec6163f2a50fe835dc8bb70063d631",
    },
    Pin {
        version: 21,
        file: "4577df9c818205c7b7b3dd8f912e1595eec4c728c3a8c2ba3396f70328ba4f7c",
        holds: "9619f152a9be64ceb608b2d661ca103ca14dee9b4ba76ca3fd260616dda5a3f3",
    },
    Pin {
        version: 22,
        file: "9510b7bbd3b09a9bb2fa3c6f545dafe229536da8fa71b82bfa1c8aacdf28af9e",
        holds: "212d1a7f849e0339f3c108f9601cba90d192dda19e7b60da4b7348a005b63ea9",
    },
    Pin {
        version: 23,
        file: "7c970493bcbf1d6f2e8ba3ab31014735988d78566ad4cbf4fa9e40ca5c2d17e1",
        holds: "6e7c17993dad4625670fd21dd1a6a467c915748e2508c630f5a397e188134e4b",
    },
    Pin {
        version: 24,
        file: "24785825e8d49d382f636fef15cf6efeb7dc820b954e174855eac4c5abe530dd",
        holds: "c50a10ed1196cb174cc7674d325728f6b7a168acfc4eaea5709a2f249419a81e",
    },
    Pin {
        version: 25,
        file: "8ee37d6d2b82c862901c92b88cf262f809e22473bebb05132247b907b30b3591",
        holds: "3f9140436982f91273e416b0f7ca6b8cac085a7a1893e84093c416f013ec4e5a",
    },
    Pin {
        version: 26,
        file: "9e51ec8824ca811d51e9187b5a492edd01338bbd07602328b68a8d3217e485df",
        holds: "a9fa22635f00a1316c08453bddb37c4cdb392423b20ee01ae4c787caa28eed2e",
    },
    Pin {
        version: 27,
        file: "8c5119e5847eb0218e18d5c3ceab3e91801249af4614dddc1d03981d72b45a29",
        holds: "23cf03049251941db57cecc2345e658b5c916da7467f742dddef447fdcff8adc",
    },
    Pin {
        version: 28,
        file: "79cf344e8033cbb07219ad9a4def4285be2a030a7a105f85e7f215d9afff534f",
        holds: "f0fd173cf3731767722b3b2baecae84bba537ea1eaf3af0b202b46c4e215af71",
    },
    Pin {
        version: 29,
        file: "20f87da5126cbdd24f009f1943de181fd28ae48bdbdd886dab8b12802c93b77b",
        holds: "65740d017ae471f1a8d721e7a868cd8782f8103a73e409cc986d3328ef7ac406",
    },
    Pin {
        version: 30,
        file: "0f3a2e55ac9caaaef6d1c75635f2cee3eec436c51b446ae16b9e745bf6104d41",
        holds: "64269a55be03e4b52ab43cb8458d4b1a079e788cd0948a0b6f7ea701991068ea",
    },
    Pin {
        version: 31,
        file: "3bf5846f611e98729d27d69a8bd1987450c9962d1efbe53c3364cdbd317a9456",
        holds: "5356526baf22cc9aea7500da0c5d03b745d1d94e0d0956da5b82b7d5ce005dfb",
    },
    Pin {
        version: 32,
        file: "370ab5a47680bcfdce11f3d2002d48fc9fbc7c09c38c698f8387badc65e54975",
        holds: "3b71fa8cb1bc03f94893d376379cf5d39357561e4c0eb0f86401cf1e25b0d909",
    },
    Pin {
        version: 33,
        file: "189a87fc6a92555005c1f22f11527e45c442c211d0fedcd00000001fb252e126",
        holds: "0f69a53c87b6e6a857453d089c817a270f6a9b504859bbe7a4d7a6474e560f99",
    },
    Pin {
        version: 34,
        file: "2bdcfe0a66294c8587ad9231a456b4185d7b6cb58c357854c252b7aeecd5757d",
        holds: "7ea89ffcaf2fcab46d023891662d6840d8adfca7be09b62d38d6b1ce5ff19a6e",
    },
    Pin {
        version: 35,
        file: "68c946798e6a5f379b8f158e13735db843e653b14579cf5d58bd6c51c33c9108",
        holds: "e704ef533cae00daa5dd1248b298ca3ca9f2f8b1a4bff2148f7aac029c47baa9",
    },
    Pin {
        version: 36,
        file: "8b73cc1959eeb91280fdd30affb887326d95deaa3c15acfa6f80e90048bb02f0",
        holds: "97c460af42c64166a4b6b30444f2ae61904894d7896f201225cf5884f474ac5f",
    },
    Pin {
        version: 37,
        file: "917817938901b806a97f026ebd85ca4585af41bf4ce06c6ccd6c652e3f2d1999",
        holds: "8f953654d8717978abe1901b62a3c76ecc2032f9c331548dcdde145121a50b81",
    },
    Pin {
        version: 38,
        file: "666d7fbbd9996df8808ffdf6856e1e02fc5af27ee15c10c549c3ef008de57082",
        holds: "51c190e62dfbb868de3c1d4a50621cf419acfd38391c3679c25c5398353807b8",
    },
    Pin {
        version: 39,
        file: "50e6ed985b0d38993b5db41f7e25ac7bd71ee54385de39b1a69fac2e7ed19f33",
        holds: "d892588ce861bd5170d6b3acd8a3d7133378409ff3f310c03faa6147196728fc",
    },
    Pin {
        version: 40,
        file: "9486c6433cef601b8578d0a222be73e76e67d2c625d9dc49e9bb9e7b36dbd22f",
        holds: "0d6a89bb8bec70b0521e57f5e680afd5fc43ec9615722d93e7117e3fc4d83273",
    },
    Pin {
        version: 41,
        file: "4351375f71468839fa1899fb4f30b4cc2b21e50c58d079c0b30c1912c5c65b33",
        holds: "7fb87e63fb3f4ca004676debb384c96fc9b5793212ad7eb159c22cf4bc0b3e82",
    },
    Pin {
        version: 42,
        file: "18db9e35e3d6e6ddb2e74d7779ff3bb26aa116b89d83a1856e43a306d8bbc6d0",
        holds: "de81d18e4deca04d697fc516f6ecac03c632679daa9d26d2c372e2878fc7078d",
    },
    Pin {
        version: 43,
        file: "5615902fe8146e62db274c95070bc31e6381edaf9deaabf7c104dd69938b9b9b",
        holds: "fbc31f7ca528e82c1c00703f184599cc1f1ee77acbd57bdff1b18cd3d2001948",
    },
    Pin {
        version: 44,
        file: "6b9b8fb3eb2c2ea5ffa7a74a39767c47009387c84a7d2037c996ff4cd68d52fa",
        holds: "6e6835edd328bfecef027b5513ea481cccf8774a20e24718df44f2451c671ecd",
    },
    Pin {
        version: 45,
        file: "611be77844e688545c1dbda3a4170a65d975ddc1c5f7cd74c2a0029d8d74576c",
        holds: "93352a6bc6c9f09f185002eb366b2550fc6054209265c32e33cda72b52fec0ba",
    },
    Pin {
        version: 46,
        file: "d63c84b161beee6573bbbafe1c2a8b7b3d7366b82dd25c4e920027bb270b33c3",
        holds: "1830a28f57c8f70184b4b32864ebf9caffaa1e735679dcc30515e790d8d98cbc",
    },
    Pin {
        version: 47,
        file: "592680924b72cb1402cce1b3b7ff9c9a6b75017b8d05d46b3c5a71d96f27a71d",
        holds: "12cac7395cce7e2dcd00f8ec9602901815e60333729caf7b5158222869637938",
    },
    Pin {
        version: 48,
        file: "7ce56cc32853be101f9e73924a122b2e10a253ec9aefc1aaf2261a131a3f06fd",
        holds: "d2f5cb81fdfff87bbe3ffcb7e40b47c5c49914080cbdb31922a65693a7a0cb80",
    },
    Pin {
        version: 49,
        file: "b785f5ec8dc3bc4e7fabe71ab61c6e1ebcc28778ae4bda4bfcb3bc8b23f94806",
        holds: "9d4e80247d39e82c43d8a2d4a557d9e6e45206e2921ce3a1c961405934b430b9",
    },
    Pin {
        version: 50,
        file: "08a1a4b410ab1a4e2aa2ef943b30ad50e275302d088a72c2d9494fddab957550",
        holds: "516d9e9f91ae8b429f6b0d24a729f95fb612d13925a25d293b73f7549f6e5019",
    },
    Pin {
        version: 51,
        file: "43158e49d1a079856fcf535c0ab5e2e1ac8ef402776d81f41291fa657c35e6a6",
        holds: "2ac2b58d615a16a35419b07dd10565a5b642e75bd94c45d232befae16199fde5",
    },
    Pin {
        version: 52,
        file: "ca471b1487be24f13f29fe32fdbc300f6c6b17da99f494f6b12124ba50999df2",
        holds: "ef4a3607664df2085784d00042e70f3ec6f4907e47980e267ecb2eb4180e3f2b",
    },
    Pin {
        version: 53,
        file: "29b027a6acdc0f9f6e0b5a6aa8b1190cd174e039b94a1d2289e78d6e5bb0df65",
        holds: "72e7363dd37aca6de4ed051892d4bdadf50d66209381fef49a247295f1308fe7",
    },
    Pin {
        version: 54,
        file: "80812f32791b64ab9ebe8120ce508eef8df41d58a8a9449bf1d21761cbc5731a",
        holds: "b66b29c54c83df37ee2aefb5eb7b8386d4e5593783f93bec0eaef63c5b2f8997",
    },
    Pin {
        version: 55,
        file: "a6d5c589179dd616a2031555e2f1dd107a0a501db3e1214daf7dc8aae65e5e22",
        holds: "d2f7cefe7e0727cf78ae1a69c6f8a7eb600a6b6f2e336f14cf4565d6692da7d3",
    },
    Pin {
        version: 56,
        file: "08e5e2110e736507078be5355e96f89d3718c1d97404614829c48012c7545ee2",
        holds: "61d708f8b338393100116e20cd1481be6b6c7e05891f977cbd734035b43f42e4",
    },
    Pin {
        version: 57,
        file: "f950715bcec5394f8ab6276b7116547798e35527865fdc7f044196d7f576c0b4",
        holds: "0118ad3879871bf80cbd66112791f3ce685b9cf6bfb87ff2095760749086672a",
    },
    Pin {
        version: 58,
        file: "ffe492817e714ccd0a803dcba362d72046fb5f7ea219c9500faa9eb797a5376c",
        holds: "410a9061ba408d4d15c62a504f654bf2c5d4d77e1bc8c111b60281a757c1696c",
    },
];

const MIGRATION_CHANGED: &str = "A migration that a published release contains is never edited, \
    and CI refuses an edit to one by comparing it with the newest release tag \
    (`ci/released-migrations.test.ts`): put it back as it was, and make the change a new numbered \
    migration in MIGRATIONS with an entry of its own in PINS. A new digest is written only for a \
    migration that no release contains yet.";

const MADE_CHANGED: &str = "No migration's SQL changed, so no new migration can help: the start \
    compares a file with its own version, made by this build, before any later migration runs. \
    Keep what this build makes from the pinned SQL as it was. A new digest is written only while \
    no release has written a database at this version.";

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn every_schema_version_makes_the_database_pinned_for_it() {
    let versions: Vec<u32> = MIGRATIONS.iter().map(|m| m.version).collect();
    let counted: Vec<u32> = (1..=MIGRATIONS.len() as u32).collect();
    assert_eq!(versions, counted, "schema versions run 1, 2, 3 and so on");
    for (at, migration) in MIGRATIONS.iter().enumerate() {
        let version = migration.version;
        let file = sha256(migration.sql.as_bytes());
        let through = MIGRATIONS.get(..=at).unwrap_or_default();
        let made = schema::declared(through).unwrap();
        let holds =
            sha256(format!("version {version}\n{}", schema::held(&made).unwrap()).as_bytes());
        let pinned = format!("Pin {{ version: {version}, file: \"{file}\", holds: \"{holds}\" }}");
        let Some(pin) = PINS.iter().find(|pin| pin.version == version) else {
            panic!("schema version {version} has no entry in PINS: add {pinned}");
        };
        assert!(
            pin.file == file,
            "the migration for schema version {version} changed, and is now {pinned}. \
             {MIGRATION_CHANGED}"
        );
        assert!(
            pin.holds == holds,
            "a database made through schema version {version} no longer holds what is pinned, \
             though no migration's SQL changed: SQLite, or how this build makes a database from \
             its migrations, now makes the same SQL differently, and the start may refuse a \
             database made before. It is now {pinned}. {MADE_CHANGED}"
        );
    }
    assert_eq!(
        PINS.len(),
        MIGRATIONS.len(),
        "PINS holds a version MIGRATIONS lacks"
    );
}

fn plain(sql: &str) -> String {
    let mut out = String::new();
    let mut rest = sql;
    while let Some(at) = rest.find(['-', '/', '\'', '"']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(quote) = tail.chars().next().filter(|c| *c == '\'' || *c == '"') {
            let end = tail[1..].find(quote).map_or(tail.len(), |end| end + 2);
            out.push(quote);
            out.push(quote);
            rest = &tail[end..];
            continue;
        }
        if tail.starts_with("--") {
            rest = tail.find('\n').map_or("", |end| &tail[end..]);
        } else if tail.starts_with("/*") {
            rest = tail.find("*/").map_or("", |end| &tail[end + 2..]);
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
        out.push(' ');
    }
    out.push_str(rest);
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn cannot_run_twice(sql: &str) -> bool {
    let sql = plain(sql);
    let unguarded = |starts: &[&str], guard: &str| {
        starts.iter().any(|start| {
            sql.match_indices(start)
                .any(|(at, _)| !sql[at + start.len()..].starts_with(guard))
        })
    };
    ["ADD COLUMN", "DROP COLUMN", " RENAME "]
        .iter()
        .any(|part| sql.contains(part))
        || unguarded(
            &[
                "CREATE TABLE ",
                "CREATE INDEX ",
                "CREATE UNIQUE INDEX ",
                "CREATE TRIGGER ",
                "CREATE VIEW ",
            ],
            "IF NOT EXISTS",
        )
        || unguarded(
            &["DROP TABLE ", "DROP INDEX ", "DROP TRIGGER ", "DROP VIEW "],
            "IF EXISTS",
        )
}

fn missing_done(migrations: &[Migration]) -> Vec<u32> {
    migrations
        .iter()
        .filter(|m| cannot_run_twice(m.sql) && m.done.is_none())
        .map(|m| m.version)
        .collect()
}

#[test]
fn a_migration_that_cannot_run_twice_says_when_it_is_done() {
    let missing = missing_done(MIGRATIONS);
    assert!(
        missing.is_empty(),
        "migrations {missing:?} hold a statement that fails on a file that already has its \
         changes, so `done` must name a query that finds those changes in an unfinished file"
    );
}

#[test]
fn a_migration_without_done_is_caught_when_it_cannot_run_twice() {
    let added = Migration {
        version: 99,
        sql: "ALTER TABLE a ADD COLUMN b TEXT;",
        done: None,
        fill: None,
        vacuum: false,
    };
    let made = Migration {
        version: 98,
        sql: "-- note\nCREATE INDEX a_b ON a (b); /* x */",
        done: None,
        fill: None,
        vacuum: false,
    };
    let safe = Migration {
        version: 97,
        sql: "CREATE TABLE IF NOT EXISTS a (b TEXT);\n-- ADD COLUMN in a comment\n\
              /* RENAME\n   DROP COLUMN */\nCREATE  INDEX\n  IF NOT EXISTS c ON a (b);\n\
              DROP INDEX IF EXISTS c;",
        done: None,
        fill: None,
        vacuum: false,
    };
    let renamed = Migration {
        version: 96,
        sql: "ALTER TABLE a RENAME TO b;",
        done: None,
        fill: None,
        vacuum: false,
    };
    let dropped = Migration {
        version: 95,
        sql: "DROP TRIGGER t;",
        done: None,
        fill: None,
        vacuum: false,
    };
    let quoted = Migration {
        version: 94,
        sql: "UPDATE a SET b = 'https://*.example -- x', renamed_at = 1;\nCREATE TABLE c (d TEXT);",
        done: None,
        fill: None,
        vacuum: false,
    };
    let named = Migration {
        version: 93,
        sql: "UPDATE a SET renamed_at = '/* ADD COLUMN */';",
        done: None,
        fill: None,
        vacuum: false,
    };
    assert_eq!(
        missing_done(&[added, made, safe, renamed, dropped, quoted, named]),
        [99, 98, 96, 95, 94]
    );
}
