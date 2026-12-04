//! The version a write was made from, with the fingerprint its writer read beside it.

use marfa_rules::fingerprint::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Base {
    pub version: i64,
    pub fingerprint: Option<Digest>,
}

impl Base {
    pub fn at(version: i64) -> Base {
        Base {
            version,
            fingerprint: None,
        }
    }

    /// A held `None` is a version the fill has not reached, which proves no fingerprint named.
    pub fn proves(&self, held: Option<&Digest>) -> bool {
        proves(self.fingerprint.as_ref(), held)
    }

    pub fn holds(&self, version: i64, held: Option<&Digest>) -> bool {
        self.version == version && self.proves(held)
    }
}

pub fn proves(named: Option<&Digest>, held: Option<&Digest>) -> bool {
    named.is_none_or(|named| held == Some(named))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_fingerprint_is_proved_only_by_the_same_held_one() {
        let (one, two) = ([1u8; 32], [2u8; 32]);
        assert!(Base::at(3).holds(3, None));
        assert!(Base::at(3).holds(3, Some(&one)));
        assert!(!Base::at(3).holds(4, Some(&one)));
        let named = Base {
            version: 3,
            fingerprint: Some(one),
        };
        assert!(named.holds(3, Some(&one)));
        assert!(!named.holds(3, Some(&two)));
        assert!(!named.holds(3, None));
        assert!(!named.holds(2, Some(&one)));
    }
}
